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
            ledger: Mutex::new(Ledger::new(binding, state)),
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
        let mut pumps = JoinSet::new();
        let mut publisher = JoinSet::new();
        pumps.spawn(async move { reader(tx).await });
        pumps.spawn(write(ctx.clone(), writer, output));
        publisher.spawn(publish(ctx.clone(), events));
        let mut jobs = JoinSet::new();
        let mut owners = HashMap::new();
        let mut result = drive(
            &ctx,
            ports,
            rx,
            &mut shutdown,
            &mut pumps,
            &mut publisher,
            &mut jobs,
            &mut owners,
            budget,
        )
        .await;
        let _ = ctx.change(|l| {
            l.gate.fence();
            Ok(())
        });
        pumps.abort_all();
        jobs.abort_all();
        while let Some(join) = pumps.join_next().await {
            if !matches!(join,Err(ref e) if e.is_cancelled()) {
                result = Err(uncertain())
            }
        }
        while let Some(join) = jobs.join_next().await {
            if join.is_err_and(|e| e.is_panic()) {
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
        let finalizers = if verified && result.is_ok() && !*shutdown.borrow() {
            ctx.inspect(Ledger::teardown_keys).unwrap_or_default()
        } else {
            vec![]
        };
        for key in finalizers {
            if let Ok(Some(owner)) = ctx.inspect(|l| l.gate.owner(key)) {
                if ctx.lifecycle(owner, Cause::Cleanup(key, verified)).is_err() {
                    result = Err(uncertain())
                }
            }
        }
        if !ctx
            .change(|l| {
                l.out.sealed = true;
                Ok(l.verified_end())
            })
            .unwrap_or(false)
        {
            result = Err(uncertain())
        }
        if !matches!(
            timeout(DRAIN_LIMIT, publisher.join_next()).await,
            Ok(Some(Ok(Ok(()))))
        ) {
            publisher.shutdown().await;
            result = Err(uncertain())
        }
        if !verified {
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
    mut rx: mpsc::Receiver<Incoming<P>>,
    shutdown: &mut tokio::sync::watch::Receiver<bool>,
    pumps: &mut JoinSet<Result<()>>,
    publisher: &mut JoinSet<Result<()>>,
    jobs: &mut JoinSet<Finish>,
    owners: &mut HashMap<Id, (Owner, tokio::task::AbortHandle)>,
    budget: fn(Slot) -> Duration,
) -> Result<()> {
    let mut waiting = VecDeque::<Submission>::new();
    loop {
        let (failed, retiring, deadline, stop, ordinary, control) = ctx.inspect(|l| {
            (
                l.gate.fenced(),
                l.retiring,
                l.deadline(),
                l.stop_deadline(),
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
                return Err(uncertain());
            },
            Some(s) = ports.stop.recv() => s,
            _ = until(deadline) => {
                let now = Instant::now();
                if stop.is_some_and(|d| d <= now) { return Err(uncertain()) }
                for owner in ctx.inspect(|l| l.expired(now))? {
                    ctx.lifecycle(owner, Cause::Timeout(owner.key))?;
                    if let Some((_, task)) = owners.values().find(|(o,_)| *o == owner) {
                        task.abort();
                    }
                }
                if ctx.inspect(|l| !l.expired(now).is_empty())? { return Err(uncertain()) }
                continue;
            },
            _ = pumps.join_next() => return Err(transport()),
            _ = publisher.join_next() => return Err(uncertain()),
            item = async {
                tokio::select! {
                    msg = rx.recv() => {
                        ctx.reduce(msg.ok_or_else(transport)?)?;
                        Ok(None)
                    },
                    Some(job) = jobs.join_next_with_id(), if !jobs.is_empty() => {
                        let (id, token, panic) = match job {
                            Ok((id, finish)) => (id, Some(finish.0), false),
                            Err(e) => (e.id(), None, e.is_panic()),
                        };
                        let (owner, _) = owners.remove(&id).ok_or_else(uncertain)?;
                        if token.is_some_and(|t| t != owner) { return Err(uncertain()) }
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
        let (batch, sealed) = {
            let mut l = ctx.0.ledger.lock().map_err(|_| uncertain())?;
            (l.out.pop(), l.out.sealed)
        };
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
        if !ctx.change(|l| l.commit(frame.step, Instant::now()))? {
            continue;
        }
        let write = async {
            output.write_all(&frame.bytes).await?;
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
                _ = sleep_until(deadline) => return Err(transport()),
                result = &mut write => { result.map_err(|_| transport())?; break },
                _ = ctx.0.writer.notified() => {},
            }
        }
    }
}
