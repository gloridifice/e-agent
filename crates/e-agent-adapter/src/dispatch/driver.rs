use super::ledger::{Ledger, Queued, Shared};
use super::link::{Exit, Link, Signal};
use super::*;
use e_runtime::{BackendId, DispatchEndpoint, Lane, ObservationGap, ObservationLink, Submission};
use std::time::Duration;
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    task::{Id, JoinSet},
    time::{sleep_until, timeout},
};

pub type Cleanup = Pin<Box<dyn Future<Output = Result<()>> + Send + 'static>>;
const DRAIN_LIMIT: Duration = Duration::from_secs(5);
fn transport() -> RuntimeError {
    failure(RuntimeErrorKind::Transport, "Native stream failed")
}
fn cleanup_error() -> RuntimeError {
    failure(
        RuntimeErrorKind::CleanupUnconfirmed,
        "Native process cleanup unconfirmed",
    )
}
struct Writer {
    ordinary: mpsc::Receiver<Queued>,
    control: mpsc::Receiver<Queued>,
    stop: mpsc::Receiver<Queued>,
}
pub struct Driver<P: Protocol> {
    ctx: Context<P>,
    writer: Writer,
    endpoint: DispatchEndpoint,
    link: Link,
}
impl<P: Protocol> Driver<P> {
    pub fn new(
        backend: BackendId,
        endpoint: DispatchEndpoint,
        table: Arc<Features<P>>,
        state: P::State,
    ) -> Self {
        let binding = endpoint.events.binding();
        let (ordinary, a) = mpsc::channel(e_runtime::COMMAND_CAPACITY);
        let (control, b) = mpsc::channel(e_runtime::CONTROL_CAPACITY);
        let (stop, c) = mpsc::channel(1);
        let ctx = Context(Arc::new(Shared {
            ledger: Mutex::new(Ledger::new(
                binding,
                state,
                endpoint.events.dispatch_diagnostics(),
            )),
            table,
            binding,
            backend,
            ordinary,
            control,
            stop,
            changed: Notify::new(),
            events: endpoint.events.clone(),
            writer: Notify::new(),
            evidence: Notify::new(),
        }));
        Self {
            ctx,
            endpoint,
            link: Link::new(binding),
            writer: Writer {
                ordinary: a,
                control: b,
                stop: c,
            },
        }
    }

    /// Install a non-reaping exit witness for the same child held by `cleanup`.
    pub fn with_exit(
        mut self,
        exit: impl Future<Output = std::io::Result<()>> + Send + 'static,
    ) -> Self {
        self.link.exit = Box::pin(exit);
        self
    }
    /// Optional transport capability. Plain stdio has no live reattachment.
    pub fn transport_link(&mut self) -> TransportLink {
        self.link.transport()
    }

    /// The supervisor owns the sole reader, writer and cleanup guard. Replacing
    /// the runtime observer never cancels this future or recreates a pipe.
    /// Reader completion means physical EOF. Reserve `Transport` for confirmed
    /// read loss; a bad record must yield a gap and continue on the same reader.
    pub async fn run<W, F, R>(
        self,
        output: W,
        reader: F,
        cleanup: Cleanup,
        budget: fn(Slot) -> Duration,
    ) -> Result<()>
    where
        W: AsyncWrite + Unpin + Send + 'static,
        F: FnOnce(mpsc::Sender<Incoming<P>>) -> R + Send + 'static,
        R: Future<Output = Result<()>> + Send + 'static,
    {
        let Self {
            ctx,
            writer,
            endpoint,
            mut link,
        } = self;
        let DispatchEndpoint {
            ports,
            events,
            mut shutdown,
        } = endpoint;
        let (tx, rx) = mpsc::channel(8);
        let mut readers = JoinSet::new();
        let (done, reader_result) = tokio::sync::oneshot::channel();
        readers.spawn(async move {
            let result = reader(tx.clone()).await;
            let _ = done.send(result);
            drop(tx);
        });
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        let (failed, writer_failed) = tokio::sync::oneshot::channel();
        let writer_ctx = ctx.clone();
        let mut writers = JoinSet::new();
        writers.spawn(async move {
            let mut output = output;
            let ok = tokio::select! {
                biased;
                _ = cancelled => true,
                _ = write(writer_ctx, writer, &mut output) => {
                    let _ = failed.send(());
                    false
                }
            };
            (ok, output)
        });
        events.report_idle(true);
        let mut jobs = JoinSet::new();
        let mut result = drive(
            &ctx,
            ports,
            rx,
            reader_result,
            &mut shutdown,
            writer_failed,
            &mut link,
            &mut jobs,
            budget,
        )
        .await;
        let exited = link.exited.is_some();
        link.retire();
        events.report_idle(false);
        {
            let mut l = ctx.0.ledger.lock().unwrap_or_else(|e| e.into_inner());
            l.gate.fence();
        }
        let _ = cancel.send(());
        readers.abort_all();
        jobs.abort_all();
        if matches!(readers.join_next().await, Some(Err(e)) if e.is_panic()) {
            ctx.diagnose("reader_panic", None);
            result = Err(uncertain());
        }
        let output = writers.join_next().await;
        let pipe_preserved = !cfg!(windows) || matches!(output, Some(Ok(_)));
        if !matches!(output, Some(Ok((true, _)))) {
            ctx.diagnose("writer_exit", None);
            result = Err(uncertain());
        }
        // The Windows cleanup owner must enumerate job members before stdin closes.
        #[cfg(not(windows))]
        drop(output);
        while let Some(join) = jobs.join_next().await {
            if join.is_err_and(|e| e.is_panic()) {
                result = Err(uncertain());
            }
        }
        let mut cleanup = tokio::spawn(cleanup);
        let verified = match timeout(DRAIN_LIMIT + Duration::from_secs(1), &mut cleanup).await {
            Ok(Ok(Ok(()))) => true,
            Err(_) => {
                cleanup.abort();
                let _ = cleanup.await;
                false
            }
            _ => false,
        };
        #[cfg(windows)]
        drop(output);
        let verified =
            verified && pipe_preserved && ctx.inspect(Ledger::group_sufficient).unwrap_or(false);
        if verified && result.is_ok() && !*shutdown.borrow() {
            result = ctx.change(|l| l.finalize(&ctx.0.table));
        }
        if !ctx
            .change(|l| {
                l.flush_retiring_prompt()?;
                Ok(l.verified_end())
            })
            .unwrap_or(false)
        {
            ctx.diagnose("unverified_end", None);
            result = Err(uncertain());
        }
        if !verified {
            ctx.diagnose("cleanup_unconfirmed", None);
            events.report_link(ObservationLink::CleanupUnconfirmed);
            return Err(cleanup_error());
        }
        events.report_link(if exited {
            ObservationLink::Exited
        } else {
            ObservationLink::Stopped
        });
        result
    }
}
async fn until(deadline: Option<Instant>) {
    if let Some(d) = deadline {
        sleep_until(d).await
    } else {
        std::future::pending::<()>().await
    }
}

#[allow(clippy::too_many_arguments)]
async fn drive<P: Protocol>(
    ctx: &Context<P>,
    mut ports: e_runtime::Ports,
    mut rx: mpsc::Receiver<Incoming<P>>,
    mut reader_result: tokio::sync::oneshot::Receiver<Result<()>>,
    shutdown: &mut tokio::sync::watch::Receiver<bool>,
    mut writer_failed: tokio::sync::oneshot::Receiver<()>,
    link: &mut Link,
    jobs: &mut JoinSet<Finish>,
    budget: fn(Slot) -> Duration,
) -> Result<()> {
    let mut waiting = VecDeque::<Submission>::new();
    let mut owners = HashMap::<Id, (Owner, tokio::task::AbortHandle)>::new();
    let mut exit: Exit = std::mem::replace(&mut link.exit, Box::pin(std::future::pending()));
    let mut signals = link.signals.take();
    let mut writer_closed = false;
    let events = &ctx.0.events;
    loop {
        let (retiring, deadline, ordinary, control, quarantined, stop) = ctx.inspect(|l| {
            let load = events.observation_load();
            (
                l.retiring && !l.quarantined,
                l.deadline(),
                l.out.room::<P>(Lane::Ordinary, load),
                l.out.room::<P>(Lane::Control, load),
                l.quarantined,
                l.stop_deadline(),
            )
        })?;
        if retiring {
            return Ok(());
        }
        if stop.is_some()
            && link.exited.is_none()
            && (writer_closed || quarantined || link.eof || ctx.inspect(|l| l.lost)?)
        {
            return Err(uncertain());
        }
        if link.eof && link.exited.is_some() {
            return Err(transport());
        }
        let can_control = !quarantined
            && control
            && waiting.len() < e_runtime::CONTROL_CAPACITY
            && jobs.len() < e_runtime::COMMAND_CAPACITY + e_runtime::CONTROL_CAPACITY;
        let can_start = !quarantined && ordinary && jobs.len() < e_runtime::COMMAND_CAPACITY;
        let retry_due = link.deadline();
        let exhausted = link.exhausted();
        let submission = tokio::select! {
            biased;
            _ = shutdown.wait_for(|b| *b) => {
                if waiting.is_empty() && ports.stop.is_empty() && ports.ordinary.is_empty() && ports.control.is_empty() { return Ok(()); }
                ctx.diagnose("shutdown_with_queued_input", None);
                return Err(uncertain());
            },
            Some(s) = ports.stop.recv() => s,
            result = &mut exit => {
                exit = Box::pin(std::future::pending());
                if result.is_ok() {
                    link.retire();
                    link.exited = Some(Instant::now() + DRAIN_LIMIT);
                    let mut l = ctx.0.ledger.lock().unwrap_or_else(|e| e.into_inner());
                    l.lost = true;
                } else { ctx.diagnose("exit_observer", None); }
                continue;
            },
            _ = until(link.exited) => {
                rx.close();
                while let Ok(msg) = rx.try_recv() { let _ = ctx.reduce(msg); }
                return Err(transport());
            },
            _ = until(deadline), if link.exited.is_none() => {
                let now = Instant::now();
                if stop.is_some_and(|d| d <= now) { ctx.diagnose("stop_timeout", None); return Err(uncertain()); }
                for owner in ctx.inspect(|l| l.expired(now))? {
                    let _ = ctx.lifecycle(owner, Cause::Timeout(owner.key));
                    if let Some((_, task)) = owners.values().find(|(o,_)| *o == owner) { task.abort(); }
                }
                continue;
            },
            _ = &mut writer_failed, if !writer_closed => {
                writer_closed = true;
                ctx.diagnose("writer_exit", None);
                let _ = ctx.change(|l| { l.writer_closed = true; Ok(()) });
                events.report_observation_gap(ObservationGap::Writer);
                continue;
            },
            signal = Link::signal(&mut signals) => { link.receive(ctx, signal); continue; },
            _ = until(retry_due) => { link.tick(ctx, budget(Slot::Ping)); continue; },
            _ = std::future::ready(()), if exhausted => {
                // Serialize a final check behind already accepted native evidence.
                for _ in 0..rx.len() {
                    if let Ok(msg) = rx.try_recv() { link.ingress(ctx, msg); }
                }
                if link.claim(ctx) { return Err(transport()); }
                continue;
            },
            item = async {
                tokio::select! {
                    msg = rx.recv(), if !link.eof => {
                        if let Some(msg) = msg { link.ingress(ctx, msg); }
                        else {
                            let (stage, hard_loss) = match reader_result.try_recv() {
                                Ok(Ok(())) => ("reader_eof", true),
                                Ok(Err(e)) => ("reader_error", e.kind == RuntimeErrorKind::Transport),
                                Err(_) => ("reader_aborted", false),
                            };
                            ctx.diagnose(stage, None);
                            link.eof = true;
                            if hard_loss {
                                link.receive(ctx, Signal::Lost);
                            } else {
                                let _ = ctx.change(|l| { l.lost = true; Ok(()) });
                                events.report_observation_gap(ObservationGap::Evidence);
                            }
                        }
                        None
                    },
                    Some(job) = jobs.join_next_with_id(), if !jobs.is_empty() => {
                        let (id, token, panic) = match job {
                            Ok((id, finish)) => (id, Some(finish.0), false),
                            Err(e) => (e.id(), None, e.is_panic()),
                        };
                        if let Some((owner, _)) = owners.remove(&id) {
                            if panic || token.is_some_and(|t| t != owner) {
                                ctx.diagnose(if panic { "workflow_panic" } else { "workflow_owner_mismatch" }, Some(owner.key));
                                events.report_observation_gap(ObservationGap::Operation);
                            }
                            if ctx.inspect(|l| l.gate.owner(owner.key) == Some(owner)).unwrap_or(false) {
                                let _ = ctx.lifecycle(owner, Cause::Lost(owner.key));
                            }
                        }
                        None
                    },
                    Some(s) = ports.control.recv(), if can_control => Some(s),
                    Some(s) = ports.ordinary.recv(), if can_start => Some(s),
                    _ = ctx.0.changed.notified() => None,
                    _ = events.observation_space(), if !ordinary || !control => None,
                }
            } => match item { Some(s) => s, None => continue },
        };
        if Lane::of(&submission.envelope.command) == Lane::Stop
            && (quarantined || writer_closed || link.eof || ctx.inspect(|l| l.lost)?)
        {
            if ctx.inspect(|l| l.claim_unavailable_stop(&submission))? {
                link.retire();
                return Err(uncertain());
            }
            if quarantined {
                submission.ticket.retire();
                continue;
            }
        }
        if matches!(
            submission.envelope.command,
            e_runtime::RuntimeCommand::CancelSteer { .. }
        ) && submission.linked.as_ref().is_some_and(|t| t.pending())
        {
            waiting.push_back(submission);
            continue;
        }
        let mut next = Some(submission);
        while let Some(s) = next.take() {
            if let Ok(Some(start)) = ctx.begin(s, budget) {
                let owner = start.owner;
                let handle = ctx.clone();
                let plan = start.plan;
                let task =
                    jobs.spawn(async move { (plan.start)(handle, owner, plan.record).await });
                owners.insert(task.id(), (owner, task));
            }
            if let Some(index) = waiting
                .iter()
                .position(|s| s.linked.as_ref().is_some_and(|t| !t.pending()))
            {
                next = waiting.remove(index);
            }
        }
    }
}

async fn write<P: Protocol, W: AsyncWrite + Unpin>(
    ctx: Context<P>,
    mut w: Writer,
    mut output: W,
) -> Result<()> {
    loop {
        let frame = tokio::select! {
            biased;
            Some(f) = w.stop.recv() => f,
            Some(f) = w.control.recv() => f,
            Some(f) = w.ordinary.recv() => f,
            else => return Err(transport()),
        };
        let Some((step, bytes)) = ctx.change(|l| l.prepare(frame.write, frame.deadline))? else {
            continue;
        };
        let write = async {
            output.write_all(&bytes).await?;
            output.flush().await
        };
        tokio::pin!(write);
        loop {
            let deadline = ctx.inspect(|l| {
                l.stop_deadline()
                    .map_or(frame.deadline, |d| d.min(frame.deadline))
            })?;
            tokio::select! {
                biased;
                _ = sleep_until(deadline) => {
                    ctx.diagnose("write_timeout", step.map(|s| s.key));
                    return Err(transport())
                },
                result = &mut write => {
                    result.map_err(|_| { ctx.diagnose("write_error", step.map(|s| s.key)); transport() })?;
                    break
                },
                _ = ctx.0.writer.notified() => {},
            }
        }
        if let Some(step) = step {
            if let Some(waiter) = ctx.change(|l| l.flushed(step))? {
                let _ = waiter.send(());
            }
        }
        if let Some(local) = frame.local {
            let _ = local.send(());
        }
    }
}
