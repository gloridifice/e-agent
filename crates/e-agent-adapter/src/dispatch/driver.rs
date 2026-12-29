use super::ledger::{Ledger, Queued, Shared};
use super::*;
use e_runtime::{BackendId, DispatchEndpoint, Lane, RuntimeEventSender, Submission};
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
            publish: Notify::new(),
            writer: Notify::new(),
            evidence: Notify::new(),
        }));
        Self {
            ctx,
            endpoint,
            writer: Writer {
                ordinary: a,
                control: b,
                stop: c,
            },
        }
    }
    /// The cleanup future owns the process tree, independently of reader and writer.
    /// The reader owns startup leftovers and yields one classified native fact at a time.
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
        } = self;
        let DispatchEndpoint {
            ports,
            events,
            mut shutdown,
        } = endpoint;
        let (tx, rx) = mpsc::channel(8);
        let mut publisher = JoinSet::new();
        // Channel EOF follows every accepted frame. A task exit must not overtake it.
        let mut readers = JoinSet::new();
        let (done, mut reader_result) = tokio::sync::oneshot::channel();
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
        publisher.spawn(publish(ctx.clone(), events));
        let mut jobs = JoinSet::new();
        let mut owners = HashMap::new();
        let mut result = drive(
            &ctx,
            ports,
            (rx, &mut reader_result),
            &mut shutdown,
            writer_failed,
            &mut publisher,
            &mut jobs,
            &mut owners,
            budget,
        )
        .await;
        if result.is_err() {
            ctx.diagnose("dispatch_loop", None);
        }
        let _ = ctx.change(|l| {
            l.gate.fence();
            Ok(())
        });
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
                ctx.diagnose("workflow_panic", None);
                result = Err(uncertain())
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
        let verified = verified
            && pipe_preserved
            && ctx
                .inspect(Ledger::group_sufficient)
                .unwrap_or(!cfg!(unix) || !P::REQUIRE_SETTLED_GROUP);
        if verified && result.is_ok() && !*shutdown.borrow() {
            // Publish all linked cleanup receipts together or none of them.
            result = ctx.change(|l| l.finalize(&ctx.0.table));
        }
        if !ctx
            .change(|l| {
                let flushed = l.flush_retiring_prompt();
                l.out.sealed = true;
                flushed.map(|()| l.verified_end())
            })
            .unwrap_or(false)
        {
            ctx.diagnose("unverified_end", None);
            result = Err(match result {
                Err(error) => RuntimeError::new(RuntimeErrorKind::Uncertain, error.message),
                Ok(()) => uncertain(),
            })
        }
        if !matches!(
            timeout(DRAIN_LIMIT, publisher.join_next()).await,
            Ok(Some(Ok(Ok(()))))
        ) {
            ctx.diagnose("publisher_drain", None);
            publisher.shutdown().await;
            result = Err(uncertain())
        }
        if !verified {
            ctx.diagnose("cleanup_unconfirmed", None);
            return Err(cleanup_error());
        }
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
    (mut rx, reader_result): (
        mpsc::Receiver<Incoming<P>>,
        &mut tokio::sync::oneshot::Receiver<Result<()>>,
    ),
    shutdown: &mut tokio::sync::watch::Receiver<bool>,
    mut writer_failed: tokio::sync::oneshot::Receiver<()>,
    publisher: &mut JoinSet<Result<()>>,
    jobs: &mut JoinSet<Finish>,
    owners: &mut HashMap<Id, (Owner, tokio::task::AbortHandle)>,
    budget: fn(Slot) -> Duration,
) -> Result<()> {
    let mut waiting = VecDeque::<Submission>::new();
    loop {
        let (failed, retiring, deadline, ordinary, control) = ctx.inspect(|l| {
            (
                l.gate.fenced(),
                l.retiring,
                l.deadline(),
                l.out.room::<P>(Lane::Ordinary),
                l.out.room::<P>(Lane::Control),
            )
        })?;
        if failed {
            return Err(uncertain());
        }
        if retiring {
            return Ok(());
        }
        let can_control = control
            && waiting.len() < e_runtime::CONTROL_CAPACITY
            && jobs.len() < e_runtime::COMMAND_CAPACITY + e_runtime::CONTROL_CAPACITY;
        let ordinary = ordinary && jobs.len() < e_runtime::COMMAND_CAPACITY;
        let submission = tokio::select! {
            biased;
            _ = shutdown.wait_for(|b| *b) => {
                if waiting.is_empty() && ports.stop.is_empty() && ports.ordinary.is_empty() && ports.control.is_empty() {
                    return Ok(());
                }
                ctx.diagnose("shutdown_with_queued_input", None);
                return Err(uncertain());
            },
            Some(s) = ports.stop.recv() => s,
            _ = until(deadline) => {
                let now = Instant::now();
                let (stop, expired) = ctx.inspect(|l| (l.stop_deadline(), l.expired(now)))?;
                if stop.is_some_and(|d| d <= now) {
                    ctx.diagnose("stop_timeout", None);
                    return Err(uncertain())
                }
                for owner in expired {
                    ctx.lifecycle(owner, Cause::Timeout(owner.key))?;
                    if let Some((_, task)) = owners.values().find(|(o,_)| *o == owner) {
                        task.abort();
                    }
                }
                if let Some(owner) = ctx.inspect(|l| l.expired(now).into_iter().next())? {
                    ctx.diagnose("expired_after_timeout", Some(owner.key));
                    return Err(uncertain())
                }
                continue;
            },
            _ = &mut writer_failed => {
                ctx.diagnose("writer_exit", None);
                return Err(transport())
            },
            _ = publisher.join_next() => {
                ctx.diagnose("publisher_exit", None);
                return Err(uncertain())
            },
            item = async {
                tokio::select! {
                    msg = rx.recv() => {
                        ctx.reduce(msg.ok_or_else(|| {
                            let (stage, error) = match reader_result.try_recv() {
                                Ok(Ok(())) => ("reader_eof", transport()),
                                Ok(Err(error)) => ("reader_error", error),
                                Err(_) => ("reader_aborted", transport()),
                            };
                            ctx.diagnose(stage, None);
                            error
                        })?)?;
                        Ok(None)
                    },
                    Some(job) = jobs.join_next_with_id(), if !jobs.is_empty() => {
                        let (id, token, panic) = match job {
                            Ok((id, finish)) => (id, Some(finish.0), false),
                            Err(e) => (e.id(), None, e.is_panic()),
                        };
                        let (owner, _) = owners.remove(&id).ok_or_else(|| {
                            ctx.diagnose("workflow_owner_missing", None);
                            uncertain()
                        })?;
                        if token.is_some_and(|t| t != owner) {
                            ctx.diagnose("workflow_owner_mismatch", Some(owner.key));
                            return Err(uncertain())
                        }
                        if panic { ctx.diagnose("workflow_panic", Some(owner.key)); }
                        if ctx.inspect(|l| l.gate.owner(owner.key) == Some(owner))? {
                            ctx.lifecycle(owner, Cause::Lost(owner.key))?;
                        }
                        if panic { return Err(uncertain()) }
                        Ok(None)
                    },
                    Some(s) = ports.control.recv(), if can_control => Ok(Some(s)),
                    Some(s) = ports.ordinary.recv(), if ordinary => Ok(Some(s)),
                    _ = ctx.0.changed.notified() => Ok::<_,RuntimeError>(None),
                }
            } => match item? { Some(s) => s, None => continue },
        };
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
            if let Some(start) = ctx.begin(s, budget)? {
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
async fn publish<P: Protocol>(ctx: Context<P>, events: RuntimeEventSender) -> Result<()> {
    loop {
        let (batch, sealed, idle) = {
            let mut l = ctx.0.ledger.lock().map_err(|_| uncertain())?;
            (l.out.pop(), l.out.sealed, l.idle())
        };
        events.report_idle(idle && batch.is_none() && !sealed);
        if let Some(batch) = batch {
            ctx.0.changed.notify_one();
            events.publish_batch(batch).await?;
        } else if sealed {
            return Ok(());
        } else {
            tokio::select! {
                _ = ctx.0.publish.notified() => {},
                _ = events.closed() => return Err(uncertain()),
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
                    result.map_err(|_| {
                        ctx.diagnose("write_error", step.map(|s| s.key));
                        transport()
                    })?;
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
