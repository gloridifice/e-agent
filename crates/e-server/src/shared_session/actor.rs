use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Weak},
    time::Duration,
};

use anyhow::{ensure, Context};
use e_runtime::{
    agent::{
        AgentStatus, AttachedSession, CatalogEvent, InteractionEvent, ModelSelection, SessionEvent,
        TimelineEvent,
    },
    prompt_queue::PromptDelivery,
    shared_session::{
        Action, AttachMode, ClientMessage, Control, Cursor, HistoryEntry, HistoryFact, Route,
        ServerMessage, Submission, SubmissionPhase, SubmissionProgress, Update,
    },
    AgentEvent, AgentRequest, ApprovalKey, BackendId, Binding, CommandEnvelope, NativeContinuation,
    OperationId, PromptInput, RuntimeCommand, RuntimeErrorKind, RuntimeEvent, RuntimeEventKind,
    RuntimeHandle, Support,
};
use tokio::{
    sync::{mpsc, watch},
    time::Instant,
};

use crate::{
    live_transcript::LiveTranscript,
    storage::{
        Conversation, ConversationId, GitCheckout, LocalRecord, RecordContent, Store, TaskId,
        UsedModel, Watermark, DEFAULT_CONVERSATION_TITLE, MAX_TEXT_BYTES,
    },
    worktrees,
};

use super::{
    activation, dsh, lifecycle, measure, pi, presence, BranchLaunch, Command, Registry, Wire,
};

mod branches;
mod controls;
mod mcp;
mod records;
mod routes;
mod snapshot;
mod submissions;
mod tasks;
mod text;
mod tool_preview;
use snapshot::LiveState;
use tasks::Tasks;

const REPLAY_EVENTS: usize = 2048;
const REPLAY_BYTES: usize = 8 * 1024 * 1024;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const DETACHED_IDLE: Duration = Duration::from_secs(30);
const MAX_QUEUED_PROMPTS: usize = 4;

struct Peer {
    charts: bool,
    out: mpsc::Sender<Wire>,
    last_id: u64,
    before: Option<Watermark>,
}

enum Replay {
    Shared(Wire),
    Control,
}

struct Starting {
    plan: activation::Plan,
    route: Route,
    deadline: Instant,
    attached: Option<AttachedSession>,
    catalog: Option<CatalogEvent>,
    commands: Option<CatalogEvent>,
    skills: Option<CatalogEvent>,
    mcp_available: bool,
    continuation: Option<NativeContinuation>,
    snapshot: bool,
}

struct Actor {
    store: Store,
    registry: Weak<Registry>,
    id: ConversationId,
    instance: u64,
    epoch: u64,
    operation: u64,
    lease: Option<Conversation>,
    backend: BackendId,
    cwd: PathBuf,
    owned_scratch: Option<PathBuf>,
    temporary: bool,
    pi_approval: Option<(PathBuf, bool)>,
    checkout: Option<GitCheckout>,
    previous_workspace: Option<PathBuf>,
    executable: Option<(BackendId, PathBuf)>,
    send_model: Option<ModelSelection>,
    using_backend_default: bool,
    dsh: Option<dsh::Options>,
    dsh_admission: bool,
    dsh_settlement: bool,
    dsh_reply: Option<(u64, u64)>,
    dsh_cancellation: Option<DshCancellation>,
    antigravity_cleanup_unconfirmed: bool,
    title: String,
    text: text::Jobs,
    seed_draft: Option<String>,
    initial_history: Wire,
    initial_before: Option<Watermark>,
    worktree_discovery_us: Option<u64>,
    worker: Option<RuntimeHandle>,
    switching: Option<routes::Switching>,
    native_children_unverified: bool,
    starting: Option<Starting>,
    prompt: Option<OperationId>,
    steer: Option<OperationId>,
    deferred_steer: Option<u64>,
    submission_echo: Option<(OperationId, u64, String)>,
    steering_available: bool,
    queue: Vec<Submission>,
    submission_id: u64,
    restart: Restart,
    recovery_request: Option<submissions::RecoveryRequest>,
    handoff_interrupt: Option<submissions::HandoffInterrupt>,
    route_control: Option<submissions::RouteControl>,
    native_control: Option<controls::PendingControl>,
    mcp: Option<mcp::Operation>,
    pi_mcp_available: bool,
    native_record: Option<records::Execution>,
    pi_idle: Option<watch::Receiver<bool>>,
    log: Option<LiveTranscript>,
    status: AgentStatus,
    live_model: Option<ModelSelection>,
    models: Vec<e_runtime::agent::ModelProvider>,
    can_review: bool,
    approval: Option<ApprovalKey>,
    question: Option<(String, Vec<e_runtime::agent::Question>)>,
    pi_decision_ids: HashSet<String>,
    controller: Option<u64>,
    generation: u64,
    local_shell: Option<(u64, u64, u64)>, // connection, generation, acquisition request ID
    peers: HashMap<u64, Peer>,
    stream: String,
    sequence: u64,
    replay: VecDeque<(Replay, usize)>,
    replay_bytes: usize,
    live: LiveState,
    tasks: Tasks,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Restart {
    Normal,
    AwaitingSend,
    Fresh,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DshCancellation {
    Requested,
    Matched,
}

enum Event {
    Deadline,
    SwitchDeadline,
    RouteControlDeadline,
    NativeControlDeadline,
    McpDeadline,
    TextDeadline,
    RecordDeadline,
    HandoffDeadline,
    Candidate(Option<RuntimeEvent>),
    Command(Option<Command>),
    Bridge(Binding, crate::delegation::Request),
    Task(crate::delegation::Progress),
    PiIdle,
    Native(Option<RuntimeEvent>),
    Published(Option<RuntimeEvent>),
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run(
    store: Store,
    id: ConversationId,
    instance: u64,
    new: Option<activation::New>,
    branch: BranchLaunch,
    registry: Weak<Registry>,
    mut commands: mpsc::Receiver<Command>,
    presence: presence::Publisher,
    activity: lifecycle::Activity,
) {
    let mut stop = activity.stop_signal();
    let mut actor = match Actor::open(store, id, instance, new, branch, registry).await {
        Ok(actor) => actor,
        Err(error) => {
            commands.close();
            while let Some(command) = commands.recv().await {
                match command {
                    Command::Join { reply, .. } => {
                        let _ = reply.send(Err(error.to_string()));
                    }
                    Command::Start { reply, .. } => {
                        reply.send_replace(Some(Err(error.to_string())));
                    }
                    _ => {}
                }
            }
            return;
        }
    };
    let mut detached_deadline = None;
    let mut pending: tool_preview::Pending = None;
    loop {
        use e_runtime::shared_session::FrontendPresence;
        presence.publish(actor.lease.is_some().then(|| {
            if actor
                .controller
                .is_some_and(|client| actor.peers.contains_key(&client))
            {
                FrontendPresence::Controller
            } else if actor.peers.is_empty() {
                FrontendPresence::Unattached
            } else {
                FrontendPresence::ObserversOnly
            }
        }));
        if actor.temporary && actor.peers.is_empty() && pending.is_none() && actor.shutdown_idle() {
            detached_deadline
                .get_or_insert_with(|| Instant::now() + std::time::Duration::from_millis(250));
        } else if !actor.temporary
            && actor.peers.is_empty()
            && actor.worker.is_none()
            && actor.queue.is_empty()
            && !actor.tasks.coordinator.has_live_children()
        {
            detached_deadline.get_or_insert_with(|| Instant::now() + DETACHED_IDLE);
        } else {
            detached_deadline = None;
        }
        let deadline =
            detached_deadline.or_else(|| actor.starting.as_ref().map(|startup| startup.deadline));
        let switch_deadline = actor.switching.as_ref().map(|candidate| candidate.deadline);
        let route_control_deadline = actor.route_control.as_ref().map(|control| control.deadline);
        let record_deadline = actor
            .native_record
            .as_ref()
            .and_then(|owner| owner.deadline);
        let mcp_deadline = actor.mcp.as_ref().map(|owner| owner.deadline);
        let native_control_deadline = actor
            .native_control
            .as_ref()
            .and_then(|control| control.deadline);
        let handoff_deadline = actor
            .handoff_interrupt
            .as_ref()
            .and_then(|handoff| handoff.deadline);
        let delivery_deadline = actor
            .tasks
            .delivery
            .as_ref()
            .map(|delivery| delivery.deadline);
        // Sample the Pi watch version before evaluating the actor's idle fence.
        let pi_fence = actor.pi_idle.clone().map(|mut fence| {
            fence.borrow_and_update();
            fence
        });
        let idle = pending.is_none() && actor.shutdown_idle();
        activity.report(idle, pi_fence.filter(|_| idle));
        let event = tokio::select! {
            _ = async { let _ = stop.wait_for(|stop| *stop).await; } => break,
            _ = until(deadline) => Event::Deadline,
            _ = until(switch_deadline) => Event::SwitchDeadline,
            _ = until(route_control_deadline) => Event::RouteControlDeadline,
            _ = until(native_control_deadline) => Event::NativeControlDeadline,
            _ = until(actor.text.deadline()) => Event::TextDeadline,
            _ = until(mcp_deadline) => Event::McpDeadline,
            _ = until(record_deadline) => Event::RecordDeadline,
            _ = until(handoff_deadline) => Event::HandoffDeadline,
            event = routes::receive(&mut actor.switching) => Event::Candidate(event),
            command = commands.recv() => Event::Command(command),
            (binding, request) = tasks::receive(&mut actor.tasks.bridge) => Event::Bridge(binding, request),
            progress = actor.tasks.coordinator.next(delivery_deadline) => Event::Task(progress),
            _ = idle_changed(&mut actor.pi_idle) => Event::PiIdle,
            event = receive(&mut actor.worker), if pending.is_none() && !actor.antigravity_cleanup_unconfirmed => Event::Native(event),
            event = tool_preview::receive(&mut pending), if pending.is_some() => Event::Published(event),
        };
        if !activity.begin() {
            break;
        }
        match event {
            Event::Deadline if detached_deadline.is_some() => break,
            Event::Deadline => {
                actor
                    .retire("Timed out waiting for native readiness; nothing was sent")
                    .await
            }
            Event::SwitchDeadline => actor.fail_candidate("Native route confirmation timed out"),
            Event::RouteControlDeadline => {
                actor.fail_route_control("Native route confirmation timed out", true)
            }
            Event::RecordDeadline => {
                if let Err(error) = actor.record_timeout() {
                    actor.retire(&error.to_string()).await;
                }
            }
            Event::TextDeadline => actor.expire_text(),
            Event::McpDeadline => {
                actor
                    .retire("Native MCP settlement timed out; the operation was not replayed")
                    .await
            }
            Event::NativeControlDeadline => {
                if let Err(error) = actor.control_unconfirmed("Native control settlement timed out")
                {
                    actor.retire(&error.to_string()).await;
                }
            }
            Event::HandoffDeadline => actor.fail_handoff(
                "Source interrupt settlement timed out; target was not started",
                true,
            ),
            Event::Candidate(event) => actor.candidate_event(event).await,
            Event::Command(Some(Command::SessionCreated(id))) => {
                let _ = actor.broadcast(Update::SessionCreated(id));
            }
            Event::Command(Some(Command::Start {
                prompt,
                title,
                route,
                reply,
            })) => {
                let result = async {
                    ensure!(
                        actor.lease.is_none() && actor.queue.is_empty(),
                        "Session already started"
                    );
                    if title.is_some() {
                        actor.rename(title).await?;
                    }
                    actor
                        .submit_ordinary(0, prompt, route, PromptDelivery::AfterTurn)
                        .await?;
                    Ok::<_, anyhow::Error>(())
                }
                .await;
                match result {
                    Ok(()) => actor.tasks.start_reply = Some(reply),
                    Err(error) => {
                        reply.send_replace(Some(Err(error.to_string())));
                        break;
                    }
                }
            }
            Event::Command(Some(Command::Join {
                client,
                charts,
                cursor,
                out,
                reply,
            })) => {
                let joined = actor
                    .join(client, charts, cursor, out)
                    .await
                    .map_err(|err| err.to_string());
                let failed = joined.is_err();
                if reply.send(joined).is_err() || failed {
                    actor.leave(client);
                }
            }
            Event::Command(Some(Command::Leave { client, attachment })) => {
                actor.leave(client);
                drop(attachment);
            }
            Event::Command(Some(Command::Message { client, message })) => {
                actor.message(client, message).await
            }
            Event::Command(None) => break,
            Event::Bridge(binding, request) => actor.bridge_request(binding, request).await,
            Event::Task(progress) => {
                if let Err(error) = actor.task_progress(progress).await {
                    actor.retire(&error.to_string()).await;
                }
            }
            Event::PiIdle => (),
            Event::Native(Some(event))
                if tool_preview::needs_write(&event)
                    && actor.binding() == Some(event.binding)
                    && actor.log.is_some() =>
            {
                let root = actor.store.root.clone();
                let conversation = actor.id.as_str().to_owned();
                pending = Some(tokio::task::spawn_blocking(move || {
                    tool_preview::publish(root, conversation, event)
                }));
                continue;
            }
            Event::Native(Some(event)) | Event::Published(Some(event)) => {
                if let Err(error) = actor.native(event).await {
                    actor.retire(&error.to_string()).await;
                }
            }
            Event::Native(None) | Event::Published(None) => {
                actor
                    .retire("Native worker disconnected; unsettled input will not be replayed")
                    .await
            }
        }
        if actor
            .switching
            .as_ref()
            .is_some_and(|candidate| !actor.owns_switch(candidate))
        {
            actor.fail_candidate("Source binding changed while preparing the route");
        }
        if actor.switching.is_some() {
            continue;
        }
        if let Err(error) = async {
            actor.settle_control()?;
            actor.maybe_summarize();
            actor.advance_mcp().await?;
            actor.advance_record().await?;
            actor.offer_task_result().await?;
            actor.dispatch_queued().await
        }
        .await
        {
            actor.retire(&error.to_string()).await;
        }
    }
    drop(presence);
    if let Some(write) = pending {
        let _ = write.await;
    }
    actor.switching = None;
    actor.stop_worker().await;
    if let Err(error) = actor.stop_tasks().await {
        eprintln!("Could not reconcile shared tasks: {error}");
    }
    if let Some(lease) = actor.lease {
        let _ = lease.discard_if_empty().await;
    }
    if let Some(path) = actor.owned_scratch {
        if let Err(error) = actor.store.clean_scratch_workspace(path).await {
            eprintln!("Could not clean shared scratch workspace: {error}");
        }
    }
}

async fn until(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline).await;
    } else {
        std::future::pending::<()>().await;
    }
}

async fn receive(worker: &mut Option<RuntimeHandle>) -> Option<RuntimeEvent> {
    match worker {
        Some(worker) => worker.recv().await,
        None => std::future::pending().await,
    }
}

async fn idle_changed(idle: &mut Option<watch::Receiver<bool>>) {
    if let Some(idle) = idle {
        if idle.changed().await.is_ok() {
            return;
        }
    }
    std::future::pending().await
}

async fn discover_worktree(
    cwd: &std::path::Path,
    timing: &mut Option<u64>,
) -> anyhow::Result<Option<GitCheckout>> {
    let start = Instant::now();
    let checkout = worktrees::discover(cwd).await?;
    *timing = Some(start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64);
    Ok(checkout)
}

fn validate_prompt(text: &str) -> anyhow::Result<()> {
    ensure!(
        !text.trim().is_empty()
            && !text.trim_start().starts_with(['/', '!'])
            && text.len() <= MAX_TEXT_BYTES,
        "Send a bounded ordinary text prompt"
    );
    Ok(())
}

impl Actor {
    async fn open(
        store: Store,
        id: ConversationId,
        instance: u64,
        new: Option<activation::New>,
        branch: BranchLaunch,
        registry: Weak<Registry>,
    ) -> anyhow::Result<Self> {
        let mut owned_scratch = None;
        let mut temporary = false;
        let mut pi_approval = branch.pi_approval;
        let mut worktree_discovery_us = None;
        let (
            lease,
            backend,
            cwd,
            checkout,
            previous_workspace,
            executable,
            route,
            dsh,
            title,
            seed_draft,
        ) = if let Some(new) = new {
            let cwd = match new.cwd {
                Some(path) => path,
                None => {
                    let path = store.create_scratch_workspace().await?;
                    owned_scratch = Some(path.clone());
                    path
                }
            };
            ensure!(
                cwd.is_absolute() && cwd.is_dir(),
                "The workspace must be an existing absolute directory"
            );
            store.check_ordinary_workspace(cwd.clone()).await?;
            if let Some(approve) = new.project_approval {
                pi_approval = Some((cwd.canonicalize()?, approve));
            }
            let checkout =
                if owned_scratch.is_some() || store.is_scratch_workspace(cwd.clone()).await? {
                    None
                } else {
                    discover_worktree(&cwd, &mut worktree_discovery_us).await?
                };
            (
                None,
                new.backend,
                cwd,
                checkout,
                None,
                new.executable.map(|path| (new.backend, path)),
                new.route,
                new.dsh,
                DEFAULT_CONVERSATION_TITLE.to_owned(),
                None,
            )
        } else {
            let lease = store.acquire(id.clone()).await?;
            temporary = lease.temporary().await?;
            let mut info = lease.info().await?;
            let draft = lease.draft().await?;
            let decoded: Option<SavedDraft> =
                draft.as_deref().map(serde_json::from_str).transpose()?;
            let selected: Option<Route> = lease
                .shared_route()
                .await?
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?;
            let bindings = lease.bindings().await?;
            let legacy_backend = decoded
                .as_ref()
                .map(|draft| draft.agent.as_str())
                .or_else(|| {
                    bindings
                        .iter()
                        .find(|binding| Some(&binding.id) == info.active_binding.as_ref())
                        .map(|binding| binding.agent_instance.as_str())
                });
            let backend = selected
                .as_ref()
                .map(|route| route.backend)
                .or_else(|| legacy_backend.and_then(BackendId::from_name))
                .context("The saved conversation has no recognized backend")?;
            let route = match selected {
                Some(route) => route.model,
                None => decoded.and_then(|draft| {
                    draft.route.map(|route| ModelSelection {
                        provider: route.provider,
                        model: route.model,
                        reasoning_effort: route.effort,
                    })
                }),
            };
            let dsh = if temporary && backend == BackendId::Dsh && bindings.is_empty() {
                let mode = lease
                    .temporary_dsh_mode()
                    .await?
                    .unwrap_or_else(|| "standard".into());
                Some(dsh::Options::new(
                    "ws://127.0.0.1:3080/dsh-tui".into(),
                    mode,
                )?)
            } else {
                branch.dsh
            };
            lease.recover_tasks().await?;
            if !temporary
                && info.checkout.is_none()
                && !store.is_scratch_workspace(info.workspace.clone()).await?
            {
                if let Some(checkout) =
                    discover_worktree(&info.workspace, &mut worktree_discovery_us).await?
                {
                    lease.remember_project(&checkout).await?;
                    info.checkout = Some(checkout);
                }
            }
            (
                Some(lease),
                backend,
                info.workspace,
                info.checkout,
                info.previous_workspace,
                branch.executable,
                route,
                dsh,
                info.title,
                draft,
            )
        };
        let restart = match &lease {
            Some(lease)
                if backend != BackendId::Dsh && !lease.unsettled(None).await?.is_empty() =>
            {
                Restart::AwaitingSend
            }
            Some(lease) if lease.requires_fresh_binding().await? => Restart::Fresh,
            _ => Restart::Normal,
        };
        let (initial_history, initial_before) = page(lease.as_ref(), None).await?;
        Ok(Self {
            store,
            registry,
            id,
            instance,
            epoch: 0,
            owned_scratch,
            temporary,
            pi_approval,
            operation: 0,
            text: text::Jobs::load(lease.as_ref()).await?,
            lease,
            backend,
            cwd,
            checkout,
            previous_workspace,
            executable,
            using_backend_default: route.is_none(),
            send_model: route,
            dsh,
            dsh_admission: false,
            dsh_settlement: false,
            dsh_reply: None,
            dsh_cancellation: None,
            antigravity_cleanup_unconfirmed: false,
            title,
            seed_draft,
            initial_history,
            initial_before,
            worktree_discovery_us,
            worker: None,
            switching: None,
            native_children_unverified: false,
            starting: None,
            prompt: None,
            steer: None,
            deferred_steer: None,
            submission_echo: None,
            steering_available: false,
            queue: Vec::new(),
            submission_id: 0,
            restart,
            recovery_request: None,
            handoff_interrupt: None,
            route_control: None,
            native_control: None,
            mcp: None,
            pi_mcp_available: false,
            native_record: None,
            pi_idle: None,
            log: None,
            status: AgentStatus::Idle,
            live_model: None,
            models: Vec::new(),
            can_review: false,
            approval: None,
            question: None,
            pi_decision_ids: HashSet::new(),
            controller: None,
            generation: 0,
            local_shell: None,
            peers: HashMap::new(),
            stream: ConversationId::random()?.as_str().to_owned(),
            sequence: 0,
            replay: VecDeque::new(),
            replay_bytes: 0,
            live: LiveState::default(),
            tasks: Tasks::default(),
        })
    }

    fn control(&self, client: u64) -> Control {
        Control {
            generation: self.generation,
            controller: self.controller == Some(client),
        }
    }

    fn chart_guidance(&self) -> Option<&'static str> {
        self.peers.get(&self.controller?)?.charts.then_some(
            "When a chart helps, use a fenced `echart` block with Vega-Lite subset JSON, not Apache ECharts. \
             Use inline data.values and mark bar/line/area with encoding.x.field (unique categories in row order) \
             and y.field (numbers), or arc with color.field and theta.field. Use nonnegative values for area and pie. \
             Provide final single-series data without transforms, aggregation, scales or URLs.",
        )
    }

    async fn join(
        &mut self,
        client: u64,
        charts: bool,
        cursor: Option<Cursor>,
        out: mpsc::Sender<Wire>,
    ) -> anyhow::Result<Vec<Wire>> {
        self.peers.retain(|_, peer| !peer.out.is_closed());
        self.clear_abandoned_control();
        if self.peers.is_empty() && self.controller.is_none() {
            self.advance_control(Some(client))?;
        }
        let control = self.control(client);
        let replay_base = self.sequence - self.replay.len() as u64;
        let sequence = cursor
            .as_ref()
            .filter(|c| {
                c.stream == self.stream && (replay_base..=self.sequence).contains(&c.sequence)
            })
            .map(|c| c.sequence);
        let (sequence, before, mode, binding, mut initial) = if let Some(sequence) = sequence {
            let before = match (cursor.as_ref().and_then(|c| c.before), &self.lease) {
                (Some(sequence), Some(lease)) => {
                    let before =
                        Watermark::from_sequence(sequence).context("Invalid history cursor")?;
                    ensure!(
                        before <= lease.watermark().await?,
                        "History cursor exceeds durable records"
                    );
                    Some(before)
                }
                (Some(_), None) => anyhow::bail!("Invalid history cursor"),
                (None, _) => None,
            };
            (sequence, before, AttachMode::Resume, None, Vec::new())
        } else if cursor.is_none() && replay_base == 0 {
            (
                0,
                self.initial_before,
                AttachMode::Initial,
                None,
                vec![self.initial_history.clone()],
            )
        } else {
            let durable = match &self.lease {
                Some(lease) => lease.watermark().await?,
                None => Watermark::default(),
            };
            let (mut history, before) = page(self.lease.as_ref(), None).await?;
            if let Some(notice) = self
                .queue
                .first()
                .and_then(|head| head.display.as_ref()?.notice.as_ref())
            {
                if let Some(ServerMessage::History { entries, .. }) = Arc::get_mut(&mut history) {
                    entries.retain(|entry| entry.sequence != notice.sequence);
                }
            }
            let mut state = self
                .live
                .events(self.approval.is_some(), self.question.is_some());
            if !self.tasks.decisions.is_empty() {
                let children = ServerMessage::SnapshotChildDecisions {
                    decisions: self.tasks.decisions.clone(),
                };
                measure(&children)?;
                state.push(Arc::new(children));
            }
            if !self.tasks.live.is_empty() {
                let tasks = ServerMessage::SnapshotChildTasks {
                    tasks: self.tasks.live.clone(),
                };
                measure(&tasks)?;
                state.push(Arc::new(tasks));
            }
            if !self.queue.is_empty() {
                let queue = ServerMessage::SnapshotSubmissions {
                    entries: self.submission_projection(),
                };
                measure(&queue)?;
                state.push(Arc::new(queue));
            }
            ensure!(
                state.len() <= e_runtime::shared_session::MAX_SNAPSHOT_FRAMES,
                "snapshot exceeds session frame count"
            );
            let mode = AttachMode::Snapshot {
                durable_through: durable.sequence(),
                state_events: state.len(),
            };
            let mut initial = vec![history];
            initial.extend(state);
            (self.sequence, before, mode, self.binding(), initial)
        };
        let attached = ServerMessage::Attached {
            conversation: self.id.as_str().into(),
            backend: self.backend,
            route: self.send_model.clone(),
            cwd: self.cwd.clone(),
            title: self.title.clone(),
            seed_draft: cursor.is_none().then(|| self.seed_draft.clone()).flatten(),
            stream: self.stream.clone(),
            mode,
            sequence,
            control,
            binding,
            before: before.map(Watermark::sequence),
            worktree_discovery_us: self.worktree_discovery_us.take(),
        };
        measure(&attached)?;
        initial.insert(0, Arc::new(attached));
        initial.extend(
            self.replay
                .iter()
                .enumerate()
                .skip((sequence - replay_base) as usize)
                .map(|(index, (item, _))| match item {
                    Replay::Shared(wire) => wire.clone(),
                    Replay::Control => Arc::new(ServerMessage::Update {
                        sequence: replay_base + index as u64 + 1,
                        update: Update::Control(control),
                    }),
                }),
        );
        self.peers.insert(
            client,
            Peer {
                charts,
                out,
                last_id: 0,
                before,
            },
        );
        Ok(initial)
    }

    fn leave(&mut self, client: u64) {
        self.peers.remove(&client);
        self.clear_abandoned_control();
    }

    fn clear_abandoned_control(&mut self) {
        while self
            .controller
            .is_some_and(|client| !self.peers.contains_key(&client))
        {
            self.local_shell = None;
            if self.advance_control(None).is_err() {
                self.controller = None;
            }
        }
    }

    fn advance_control(&mut self, controller: Option<u64>) -> anyhow::Result<()> {
        self.generation = self
            .generation
            .checked_add(1)
            .context("Control generations exhausted")?;
        let sequence = self.advance_sequence()?;
        self.controller = controller;
        self.recovery_request = None;
        self.remember(Replay::Control, 128);
        let generation = self.generation;
        self.peers.retain(|id, peer| {
            peer.out
                .try_send(Arc::new(ServerMessage::Update {
                    sequence,
                    update: Update::Control(Control {
                        generation,
                        controller: Some(*id) == controller,
                    }),
                }))
                .is_ok()
        });
        Ok(())
    }

    fn advance_sequence(&mut self) -> anyhow::Result<u64> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .context("Session event sequence exhausted")?;
        Ok(self.sequence)
    }

    fn remember(&mut self, replay: Replay, size: usize) {
        self.replay_bytes += size;
        self.replay.push_back((replay, size));
        while self.replay_bytes > REPLAY_BYTES || self.replay.len() > REPLAY_EVENTS {
            self.replay_bytes -= self.replay.pop_front().expect("nonempty replay window").1;
        }
    }

    fn broadcast(&mut self, update: Update) -> anyhow::Result<()> {
        let sequence = self
            .sequence
            .checked_add(1)
            .context("Session event sequence exhausted")?;
        let wire = Arc::new(ServerMessage::Update { sequence, update });
        let size = measure(&wire)?;
        if let ServerMessage::Update { update, .. } = wire.as_ref() {
            self.live.observe(self.backend, update, size);
        }
        self.advance_sequence()?;
        self.remember(Replay::Shared(wire.clone()), size);
        self.peers
            .retain(|_, peer| peer.out.try_send(wire.clone()).is_ok());
        self.clear_abandoned_control();
        Ok(())
    }

    fn direct(&mut self, client: u64, message: Wire) {
        if self
            .peers
            .get(&client)
            .is_some_and(|peer| peer.out.try_send(message).is_err())
        {
            self.leave(client);
        }
    }

    fn fence(&mut self, client: u64, id: u64, generation: u64) -> anyhow::Result<()> {
        let peer = self.peers.get_mut(&client).context("Not subscribed")?;
        ensure!(id > peer.last_id, "Stale or duplicate request ID");
        peer.last_id = id;
        ensure!(generation == self.generation, "Stale control generation");
        Ok(())
    }

    async fn message(&mut self, client: u64, message: ClientMessage) {
        match message {
            ClientMessage::Act {
                generation,
                id,
                binding,
                action,
            } => {
                let mut private_reply = None;
                let result = async {
                    self.fence(client, id, generation)?;
                    ensure!(
                        self.controller == Some(client),
                        "Observer cannot modify this conversation"
                    );
                    ensure!(binding == self.binding(), "Stale native binding");
                    if !matches!(action, Action::ConfirmRecovery { .. }) {
                        self.recovery_request = None;
                    }
                    if !matches!(
                        action,
                        Action::Submit { .. }
                            | Action::SubmitRecord { .. }
                            | Action::EditQueuedPrompt { .. }
                            | Action::CancelQueuedPrompt { .. }
                    ) {
                        ensure!(
                            self.switching.is_none() && self.route_control.is_none(),
                            "Wait for native route preparation"
                        );
                    }
                    match action {
                        Action::Rename { title } => self.rename(title).await,
                        Action::Refine { request, text } => {
                            self.refine(client, request, text);
                            Ok(())
                        }
                        Action::Submit {
                            text,
                            route,
                            delivery,
                        } => {
                            private_reply = self.submit_ordinary(id, text, route, delivery).await?;
                            if self.backend == BackendId::Dsh {
                                self.dsh_reply = Some((client, id));
                            }
                            Ok(())
                        }
                        Action::ConfirmRecovery { request, proceed } => {
                            self.confirm_recovery(request, proceed).await
                        }
                        Action::SubmitRecord {
                            text,
                            state,
                            restore_route,
                            delivery,
                        } => self.submit_record(text, state, restore_route, delivery),
                        Action::EditQueuedPrompt {
                            submission,
                            expected,
                            text,
                        } => self.edit_submission(submission, expected, text),
                        Action::CancelQueuedPrompt { submission } => {
                            self.cancel_submission(submission)
                        }
                        Action::Mcp { request } => self.mcp_request(client, request).await,
                        Action::AcquireLocalShell => {
                            ensure!(self.mcp.is_none(), "Wait for native MCP settlement");
                            ensure!(
                                self.native_record.is_none(),
                                "Wait for Record restoration before starting local shell work"
                            );
                            self.require_no_local_shell()?;
                            ensure!(self.starting.is_none(), "Wait for native startup to settle");
                            self.local_shell = Some((client, generation, id));
                            Ok(())
                        }
                        Action::BranchChoices => {
                            private_reply = Some(self.branch_choices(id).await?);
                            Ok(())
                        }
                        Action::Branch { point } => {
                            private_reply = Some(self.branch(id, point).await?);
                            Ok(())
                        }
                        Action::SwitchWorkspace { selector } => {
                            self.require_no_local_shell()?;
                            self.switch_workspace(&selector).await
                        }
                        action => self.act(action).await.map(|_| ()),
                    }
                }
                .await;
                if let Some(reply) = private_reply {
                    self.direct(client, Arc::new(reply));
                } else if result.is_err() || self.dsh_reply != Some((client, id)) {
                    self.reply(client, id, result.err().map(|error| error.to_string()));
                }
            }
            ClientMessage::TakeControl { generation, id } => {
                let result = self
                    .fence(client, id, generation)
                    .and_then(|()| self.require_no_local_shell())
                    .and_then(|()| self.advance_control(Some(client)));
                self.direct(
                    client,
                    Arc::new(ServerMessage::Reply {
                        id,
                        error: result.err().map(|error| error.to_string()),
                    }),
                );
                self.clear_abandoned_control();
            }
            ClientMessage::ReleaseLocalShell { generation, hold } => {
                if self.local_shell == Some((client, generation, hold)) {
                    self.local_shell = None;
                }
            }
            ClientMessage::Older { before } => {
                let Some(cursor) = self
                    .peers
                    .get(&client)
                    .and_then(|peer| peer.before)
                    .filter(|cursor| cursor.sequence() == before)
                else {
                    return;
                };
                match page(self.lease.as_ref(), Some(cursor)).await {
                    Ok((message, next)) => {
                        if let Some(peer) = self.peers.get_mut(&client) {
                            peer.before = next;
                        }
                        self.direct(client, message);
                    }
                    Err(error) => self.direct(
                        client,
                        Arc::new(ServerMessage::Error {
                            message: error.to_string(),
                        }),
                    ),
                }
            }
            _ => (),
        }
    }

    fn require_no_local_shell(&self) -> anyhow::Result<()> {
        ensure!(
            self.local_shell.is_none(),
            "Wait for the controller's local shell to finish"
        );
        Ok(())
    }

    fn binding(&self) -> Option<Binding> {
        self.log
            .as_ref()
            .and_then(|_| self.worker.as_ref().map(RuntimeHandle::binding))
    }

    fn reply(&mut self, client: u64, id: u64, error: Option<String>) {
        self.direct(client, Arc::new(ServerMessage::Reply { id, error }));
    }

    fn owns_prompt(&self, operation: Option<OperationId>) -> bool {
        operation.is_some() && self.prompt == operation
    }

    fn verified_idle(&self) -> bool {
        self.dsh_cancellation.is_none()
            && !self.antigravity_work_unconfirmed()
            && self.status == AgentStatus::Idle
            && self.native_control.is_none()
            && self.mcp.is_none()
            && self.native_record.is_none()
            && self.steer.is_none()
            && !self.live.compacting()
            && self.prompt.is_none()
            && self.approval.is_none()
            && self.question.is_none()
            && self.log.as_ref().is_some_and(LiveTranscript::switch_ready)
            && (self.backend != BackendId::Pi
                || self
                    .pi_idle
                    .as_ref()
                    .is_some_and(|idle| idle.has_changed().is_ok() && *idle.borrow()))
    }

    fn shutdown_idle(&self) -> bool {
        self.starting.is_none()
            && self.switching.is_none()
            && self.route_control.is_none()
            && self.queue.is_empty()
            && self.local_shell.is_none()
            && !self.tasks.coordinator.has_live_children()
            && if self.worker.is_some() {
                self.settled_binding().is_ok()
            } else {
                self.queue.is_empty()
            }
    }

    fn executable_for(&self, backend: BackendId) -> Option<PathBuf> {
        self.executable
            .as_ref()
            .filter(|(owner, _)| *owner == backend)
            .map(|(_, path)| path.clone())
    }

    async fn switch_workspace(&mut self, selector: &str) -> anyhow::Result<()> {
        ensure!(selector.len() <= 4096, "Worktree selector is too long");
        let project = &self
            .checkout
            .as_ref()
            .context("This conversation has no saved Git project")?
            .project;
        let target = worktrees::resolve(project, selector).await?;
        if worktrees::same_path(&self.cwd, &target) {
            return Ok(());
        }
        ensure!(
            self.starting.is_none() && self.prompt.is_none() && self.queue.is_empty(),
            "Wait for input and queues to settle before switching worktrees"
        );
        if let Some(lease) = &self.lease {
            ensure!(
                lease.unsettled(None).await?.is_empty() && !lease.has_unsettled_tasks().await?,
                "Unsettled delivery or application tasks block switching worktrees"
            );
        }
        if self.worker.is_some() {
            self.switch_idle()?;
        }
        if let Some(lease) = &self.lease {
            lease.switch_workspace(&self.cwd, &target).await?;
        }
        self.stop_worker().await;
        self.tasks.coordinator.retire_parent();
        self.pi_approval = None;
        self.log = None;
        self.live_model = None;
        self.status = AgentStatus::Idle;
        self.can_review = false;
        self.pi_decision_ids.clear();
        self.previous_workspace = Some(std::mem::replace(&mut self.cwd, target.clone()));
        self.checkout.as_mut().expect("validated checkout").root = target.clone();
        self.broadcast(Update::Binding(None))?;
        self.broadcast(Update::Workspace(target))?;
        self.broadcast(Update::Route(Route {
            backend: self.backend,
            model: self.send_model.clone(),
        }))
    }

    fn uses_dsh_acp(&self) -> bool {
        self.dsh.as_ref().is_some_and(dsh::Options::is_acp)
    }

    fn antigravity_work_unconfirmed(&self) -> bool {
        self.backend == BackendId::Antigravity && self.live.settlement_unconfirmed()
    }

    async fn act(&mut self, action: Action) -> anyhow::Result<Option<OperationId>> {
        let supported = if self.backend == BackendId::Dsh {
            matches!(&action, Action::DismissTask { .. })
                || (self.uses_dsh_acp()
                    && matches!(
                        &action,
                        Action::Interrupt
                            | Action::DecideApproval { .. }
                            | Action::CancelChild { .. }
                            | Action::RespondToChild { .. }
                    ))
        } else {
            match &action {
                Action::DelegateCodex { .. } => self.backend == BackendId::Codex,
                Action::Delegate { .. } => matches!(self.backend, BackendId::Pi | BackendId::Codex),
                Action::DecideApproval { .. } => self.backend != BackendId::Pi,
                Action::CancelChild { .. } | Action::RespondToChild { .. } => true,
                Action::AnswerQuestions { .. } | Action::CancelQuestions { .. } => {
                    self.backend != BackendId::Antigravity
                }
                Action::AnswerConfirmation { .. } | Action::NativeControl { .. } => {
                    self.backend == BackendId::Pi
                }
                Action::Interrupt | Action::DismissTask { .. } => true,
                Action::Rename { .. }
                | Action::Refine { .. }
                | Action::AcquireLocalShell
                | Action::Branch { .. }
                | Action::BranchChoices
                | Action::Mcp { .. }
                | Action::Submit { .. }
                | Action::SubmitRecord { .. }
                | Action::ConfirmRecovery { .. }
                | Action::EditQueuedPrompt { .. }
                | Action::CancelQueuedPrompt { .. }
                | Action::SwitchWorkspace { .. } => {
                    unreachable!("handled by the session owner")
                }
            }
        };
        ensure!(
            supported,
            "This action is unsupported in shared {} sessions",
            self.backend.name()
        );
        let request = match action {
            Action::Rename { .. }
            | Action::Refine { .. }
            | Action::AcquireLocalShell
            | Action::Branch { .. }
            | Action::BranchChoices
            | Action::Mcp { .. }
            | Action::Submit { .. }
            | Action::SubmitRecord { .. }
            | Action::ConfirmRecovery { .. }
            | Action::EditQueuedPrompt { .. }
            | Action::CancelQueuedPrompt { .. }
            | Action::SwitchWorkspace { .. } => {
                unreachable!("handled by the session owner")
            }
            Action::NativeControl { control } => {
                self.native_control(control).await?;
                return Ok(None);
            }
            Action::DelegateCodex { brief } => {
                self.start_child("codex", brief).await?;
                return Ok(None);
            }
            Action::Delegate { agent, brief } => {
                self.start_child(&agent, brief).await?;
                return Ok(None);
            }
            Action::CancelChild { task } => {
                self.cancel_child(&task).await?;
                return Ok(None);
            }
            Action::DismissTask { task } => {
                self.lease
                    .as_ref()
                    .context("No saved application tasks")?
                    .dismiss_task(TaskId::parse(&task)?)
                    .await?;
                return Ok(None);
            }
            Action::RespondToChild { task, response } => {
                self.answer_child(&task, response)?;
                return Ok(None);
            }
            Action::Interrupt => {
                ensure!(
                    self.mcp.is_none(),
                    "Close or cancel the MCP operation before interrupting"
                );
                if self.native_record.is_some() {
                    self.cancel_record().await?;
                    return Ok(None);
                }
                if self.native_control.is_some() {
                    self.reconcile_control().await?;
                    return Ok(None);
                }
                ensure!(
                    self.steer.is_none() && self.handoff_interrupt.is_none(),
                    "Wait for outstanding native input or interruption"
                );
                if self.uses_dsh_acp() {
                    ensure!(
                        self.dsh_cancellation.is_none(),
                        "DSH ACP cancellation is already pending"
                    );
                    ensure!(
                        self.status != AgentStatus::Idle,
                        "No active native work to interrupt"
                    );
                    let operation = self.dispatch(AgentRequest::Interrupt).await?;
                    self.dsh_cancellation = Some(DshCancellation::Requested);
                    return Ok(Some(operation));
                }
                ensure!(
                    self.queue.is_empty(),
                    "Cancel queued prompts before interrupting"
                );
                if self.antigravity_work_unconfirmed() {
                    self.stop_unsettled_antigravity().await?;
                    return Ok(None);
                }
                ensure!(
                    self.status != AgentStatus::Idle,
                    "No active native work to interrupt"
                );
                AgentRequest::Interrupt
            }
            Action::DecideApproval { key, decision } => {
                ensure!(
                    self.dsh_cancellation.is_none()
                        && self.can_review
                        && self.approval.as_ref() == Some(&key)
                        && self.binding() == Some(key.binding),
                    "Approval is no longer pending on this binding"
                );
                self.dispatch(AgentRequest::DecideApproval { key, decision })
                    .await?;
                self.approval = None;
                return Ok(None);
            }
            Action::AnswerConfirmation {
                session_id,
                request_id,
                allow,
            } => {
                ensure!(
                    self.backend == BackendId::Pi
                        && self.matches_session(&session_id)
                        && self
                            .approval
                            .as_ref()
                            .is_some_and(|key| key.request_id == request_id
                                && self.binding() == Some(key.binding)),
                    "Confirmation is no longer pending on this binding and session"
                );
                self.dispatch(AgentRequest::ApprovalAnswer {
                    id: request_id,
                    allow,
                })
                .await?;
                self.withdraw_approval()?;
                return Ok(None);
            }
            Action::AnswerQuestions {
                session_id,
                request_id,
                answers,
            } => {
                let questions = self.pending_questions(&session_id, &request_id)?;
                if self.backend == BackendId::Pi {
                    ensure!(
                        matches!((questions, answers.as_slice()), ([question], [answer])
                        if answer.id == question.id && answer.custom.is_none()
                            && matches!(answer.selected.as_slice(), [selected]
                                if question.options.iter().flatten().any(|option| &option.label == selected))),
                        "Choose one of the options from the pending Pi question"
                    );
                }
                self.dispatch(AgentRequest::AnswerQuestions {
                    request_id,
                    answers,
                })
                .await?;
                self.withdraw_question("answered")?;
                return Ok(None);
            }
            Action::CancelQuestions {
                session_id,
                request_id,
            } => {
                self.pending_questions(&session_id, &request_id)?;
                self.dispatch(AgentRequest::CancelQuestions { request_id })
                    .await?;
                self.withdraw_question("cancelled")?;
                return Ok(None);
            }
        };
        self.dispatch(request).await.map(Some)
    }

    fn matches_session(&self, session_id: &str) -> bool {
        self.log
            .as_ref()
            .is_some_and(|log| log.session() == session_id)
    }

    fn pending_questions(
        &self,
        session_id: &str,
        request_id: &str,
    ) -> anyhow::Result<&[e_runtime::agent::Question]> {
        self.question
            .as_ref()
            .filter(|(id, _)| id == request_id && self.matches_session(session_id))
            .map(|(_, questions)| questions.as_slice())
            .context("Question is no longer pending on this binding and session")
    }

    fn register_pi_decision(&mut self, id: &str) -> anyhow::Result<()> {
        ensure!(
            self.approval.is_none()
                && self.question.is_none()
                && self.pi_decision_ids.len() < 4096
                && self.pi_decision_ids.insert(id.into()),
            "Pi sent an overlapping, repeated, or excessive extension decision"
        );
        Ok(())
    }

    fn withdraw_approval(&mut self) -> anyhow::Result<()> {
        if let Some(key) = self.approval.take() {
            self.broadcast(Update::Agent(AgentEvent::Interaction(
                InteractionEvent::ApprovalWithdrawn { key },
            )))?;
        }
        Ok(())
    }

    fn withdraw_question(&mut self, outcome: &str) -> anyhow::Result<()> {
        if let Some((request_id, _)) = self.question.take() {
            self.broadcast(Update::Agent(AgentEvent::Interaction(
                InteractionEvent::QuestionResolved {
                    request_id,
                    outcome: outcome.into(),
                },
            )))?;
        }
        Ok(())
    }

    fn allocate_binding(&mut self) -> anyhow::Result<Binding> {
        self.epoch = self
            .epoch
            .checked_add(1)
            .filter(|epoch| *epoch < 1 << 31)
            .context("Binding epochs exhausted")?;
        Ok(Binding {
            instance: self.instance,
            epoch: self.epoch,
        })
    }

    async fn activate(&mut self, route: Route) -> anyhow::Result<()> {
        self.require_no_local_shell()?;
        if self.lease.is_none() {
            let lease = self
                .store
                .create_provisional(
                    self.id.clone(),
                    self.cwd.clone(),
                    self.checkout.clone(),
                    self.previous_workspace.as_deref(),
                )
                .await?;
            if self.text.manual || self.title != DEFAULT_CONVERSATION_TITLE {
                lease
                    .save_title(self.title.clone(), self.text.manual)
                    .await?;
            }
            self.lease = Some(lease);
        }
        let binding = self.allocate_binding()?;
        let lease = self.lease.as_ref().expect("lease reserved");
        ensure!(
            lease.unsettled(None).await?.is_empty(),
            "Unsettled input; inspect history pending and do not replay uncertain work"
        );
        if route.backend == BackendId::Dsh {
            ensure!(
                !lease.has_unsettled_tasks().await?,
                "Unsettled application tasks or results; inspect history tasks"
            );
        }
        let (plan, worker) = activation::Plan::open(
            route.backend,
            lease,
            &self.cwd,
            self.executable_for(route.backend),
            route.model.clone(),
            binding,
            self.previous_workspace.is_some(),
            self.pi_approval.as_ref().and_then(|(owner, approve)| {
                (self.cwd.canonicalize().as_ref().ok() == Some(owner)).then_some(*approve)
            }),
            self.dsh.clone(),
            self.restart == Restart::Fresh,
            self.chart_guidance(),
        )
        .await?;
        self.pi_idle = plan.pi_idle();
        self.worker = Some(worker);
        self.starting = Some(Starting {
            plan,
            route,
            deadline: Instant::now() + STARTUP_TIMEOUT,
            attached: None,
            catalog: None,
            commands: None,
            skills: None,
            mcp_available: false,
            continuation: None,
            snapshot: false,
        });
        Ok(())
    }

    async fn dispatch(&mut self, mut request: AgentRequest) -> anyhow::Result<OperationId> {
        let log = self
            .log
            .as_mut()
            .context("Wait for a confirmed application binding")?;
        let sender = self
            .worker
            .as_ref()
            .context("No active worker")?
            .command_sender();
        self.operation = self
            .operation
            .checked_add(1)
            .context("Native operation IDs exhausted")?;
        let operation = OperationId(self.operation);
        let is_input = matches!(request, AgentRequest::Input { .. });
        if is_input {
            ensure!(log.switch_ready(), "Previous native input is not settled");
        }
        drop(
            sender
                .try_reserve()
                .map_err(|_| anyhow::anyhow!("Native request queue is unavailable"))?,
        );
        if self.backend == BackendId::Dsh && is_input {
            log.prepare_shared_dsh(operation, &mut request, !self.dsh_admission)
                .await?;
        } else if let AgentRequest::Steer { prompt } = &request {
            log.prepare_steer(operation, prompt).await?;
        } else {
            log.before_send(operation, &mut request, Vec::new()).await?;
        }
        if sender
            .try_send(CommandEnvelope {
                operation,
                command: RuntimeCommand::Agent(request),
            })
            .is_err()
        {
            log.rejection(Some(operation), RuntimeErrorKind::Rejected)
                .await?;
            anyhow::bail!("Native request queue is unavailable");
        }
        Ok(operation)
    }

    async fn native(&mut self, event: RuntimeEvent) -> anyhow::Result<()> {
        if self
            .worker
            .as_ref()
            .is_none_or(|worker| worker.binding() != event.binding)
        {
            return Ok(());
        }
        match &event.kind {
            RuntimeEventKind::Agent(AgentEvent::GeneratedText { id, text }) => {
                self.finish_text(*id, text.clone()).await;
                return Ok(());
            }
            RuntimeEventKind::Agent(AgentEvent::Compacted { summary }) => {
                self.text.compacted(summary);
                return Ok(());
            }
            RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Title(_))) => return Ok(()),
            _ => {}
        }
        if self.backend == BackendId::Codex {
            self.native_children_unverified |= routes::observed_collaboration(&event.kind);
        }
        if let Some(starting) = &mut self.starting {
            ensure!(
                event.operation.is_none(),
                "Unsolicited operation during native preparation"
            );
            match event.kind {
                RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Attached(attached))) => {
                    ensure!(
                        starting.attached.replace(attached).is_none(),
                        "Ambiguous native startup attachment"
                    );
                }
                RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Snapshot {
                    records,
                    truncated,
                })) => {
                    ensure!(!starting.snapshot, "Ambiguous native startup snapshot");
                    starting.plan.validate_snapshot(&records, truncated)?;
                    starting.snapshot = true;
                }
                RuntimeEventKind::Agent(AgentEvent::Catalog(
                    catalog @ CatalogEvent::Models { .. },
                )) => starting.catalog = Some(catalog),
                RuntimeEventKind::Continuation(continuation) => {
                    ensure!(
                        starting.continuation.replace(continuation).is_none(),
                        "Ambiguous native continuation"
                    );
                }
                RuntimeEventKind::Agent(AgentEvent::Catalog(
                    catalog @ CatalogEvent::Commands(_),
                )) if starting.route.backend == BackendId::Pi => starting.commands = Some(catalog),
                RuntimeEventKind::Agent(AgentEvent::Catalog(catalog @ CatalogEvent::Skills(_)))
                    if starting.route.backend == BackendId::Pi =>
                {
                    starting.skills = Some(catalog)
                }
                RuntimeEventKind::Agent(AgentEvent::Mcp(e_runtime::mcp::McpEvent::Available(
                    available,
                ))) if starting.route.backend == BackendId::Pi => {
                    starting.mcp_available = available
                }
                RuntimeEventKind::Agent(
                    AgentEvent::Session(
                        SessionEvent::Cost { .. }
                        | SessionEvent::Delegation { .. }
                        | SessionEvent::FastMode(_)
                        | SessionEvent::Status(AgentStatus::Idle)
                        | SessionEvent::Title(_),
                    )
                    | AgentEvent::Mcp(_),
                ) if starting.route.backend == BackendId::Pi => {}
                RuntimeEventKind::Agent(
                    AgentEvent::Catalog(
                        CatalogEvent::Commands(_)
                        | CatalogEvent::Skills(_)
                        | CatalogEvent::Presets(_),
                    )
                    | AgentEvent::Session(
                        SessionEvent::Title(_) | SessionEvent::Status(AgentStatus::Idle),
                    ),
                ) if starting.route.backend == BackendId::Dsh => {}
                RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::AsapQueue {
                    prompts,
                    operation: None,
                    error: None,
                    ..
                })) if starting.route.backend == BackendId::Dsh && prompts.is_empty() => {}
                RuntimeEventKind::Ready(capabilities) => {
                    let starting = self.starting.take().expect("startup active");
                    let attached = starting
                        .attached
                        .context("Native readiness omitted attachment")?;
                    ensure!(
                        starting.snapshot || !starting.plan.requires_snapshot(),
                        "Native readiness omitted its startup snapshot"
                    );
                    let model = match &starting.catalog {
                        Some(CatalogEvent::Models { current, .. }) => current.as_ref(),
                        _ => None,
                    };
                    let route = Route {
                        backend: starting.route.backend,
                        model: model.cloned(),
                    };
                    let (log, notice, bridge, aliases) = starting
                        .plan
                        .commit(
                            self.lease.as_ref().expect("startup lease"),
                            &attached,
                            model,
                            starting.continuation,
                            Some(serde_json::to_string(&route)?),
                        )
                        .await?;
                    self.restart = Restart::Normal;
                    self.log = Some(log);
                    self.tasks.bridge = bridge.map(|bridge| (event.binding, bridge));
                    self.tasks.aliases = aliases;
                    if route.backend == BackendId::Dsh {
                        self.dsh_admission =
                            matches!(capabilities.prompt_admission, Support::Available { .. });
                        self.dsh_settlement =
                            matches!(capabilities.prompt_settlement, Support::Available { .. });
                    }
                    self.can_review = (route.backend != BackendId::Dsh || self.uses_dsh_acp())
                        && matches!(capabilities.approvals, Support::Available { .. });
                    self.models = match &starting.catalog {
                        Some(CatalogEvent::Models { providers, .. }) => providers.clone(),
                        _ => Vec::new(),
                    };
                    self.publish_confirmed_route(route, starting.route.model.is_none())?;
                    self.broadcast(Update::Binding(Some(event.binding)))?;
                    self.broadcast(Update::Agent(AgentEvent::Session(SessionEvent::Attached(
                        attached,
                    ))))?;
                    self.set_pi_mcp_available(starting.mcp_available)?;
                    self.submission_ready(notice).await?;
                    for catalog in [starting.catalog, starting.commands, starting.skills]
                        .into_iter()
                        .flatten()
                    {
                        self.broadcast(Update::Agent(AgentEvent::Catalog(catalog)))?;
                    }
                }
                RuntimeEventKind::Error(error) => return Err(error.into()),
                _ => anyhow::bail!("Native worker emitted unexpected work before readiness"),
            }
            return Ok(());
        }
        let operation = event.operation;
        match event.kind {
            RuntimeEventKind::NativeInputAnchor(anchor) => {
                if let Some(log) = &mut self.log {
                    log.anchor_input(operation, anchor);
                }
            }
            RuntimeEventKind::SteeringAvailable => {
                ensure!(
                    (self.backend == BackendId::Pi && operation.is_none())
                        || self.log.as_ref().is_some_and(|log| log.owns(operation)),
                    "Unexpected native steering capability"
                );
                self.steering_available = true;
            }
            RuntimeEventKind::SteerDeferred => {
                let steer = self
                    .steer
                    .filter(|steer| Some(*steer) == operation)
                    .context("Unexpected deferred steering operation")?;
                ensure!(
                    self.backend == BackendId::Pi,
                    "Unexpected native steering deferral"
                );
                ensure!(
                    self.log
                        .as_mut()
                        .context("No steering transcript")?
                        .rejection(Some(steer), RuntimeErrorKind::Rejected)
                        .await?
                        .is_some(),
                    "No matching deferred steering delivery"
                );
                self.steer = None;
                self.defer_steering()?;
            }
            RuntimeEventKind::SteerSending => {
                ensure!(
                    self.backend == BackendId::Pi && operation.is_some() && self.steer == operation,
                    "Unexpected steering handoff"
                );
                let cancelling = self
                    .queue
                    .first()
                    .is_some_and(|head| head.phase == SubmissionPhase::CancellingSteer);
                self.phase(SubmissionPhase::Dispatched)?;
                if cancelling {
                    self.broadcast(Update::Notice(
                        "The ASAP submission reached Pi before it could be withdrawn.".into(),
                    ))?;
                }
            }
            RuntimeEventKind::SteerConsumed(record) => {
                let steer = self
                    .steer
                    .filter(|steer| Some(*steer) == operation)
                    .context("Unexpected native steering consumption")?;
                self.log
                    .as_mut()
                    .context("No steering transcript")?
                    .consume_steer(steer)
                    .await?;
                let submission = self
                    .queue
                    .first()
                    .context("Missing steering submission")?
                    .id;
                self.begin_submission(SubmissionPhase::Dispatched, SubmissionProgress::Sending)?;
                self.broadcast(Update::SubmissionEcho { submission, record })?;
                self.steer = None;
                self.consumed_submission()?;
            }
            RuntimeEventKind::Agent(AgentEvent::Mcp(mcp)) => {
                self.observe_mcp(event.binding, mcp)?
            }
            RuntimeEventKind::Agent(mut event) => {
                let is_pi = self.backend == BackendId::Pi;
                self.observe_record(&event).await?;
                self.observe_control(&event)?;
                self.confirm_live_model(operation, &event).await?;
                if matches!(
                    event,
                    AgentEvent::Interaction(InteractionEvent::PromptStateCaptured { .. })
                ) {
                    return Ok(());
                }
                if self.backend == BackendId::Dsh && !self.uses_dsh_acp() {
                    if let AgentEvent::Timeline(TimelineEvent::Append(record)) = &event {
                        self.text.observe_compaction(&record.fact);
                    }
                    match &event {
                        AgentEvent::Interaction(
                            InteractionEvent::Approval { .. } | InteractionEvent::Question { .. },
                        ) => {
                            return self.broadcast(Update::Failure(
                                "The native DSH session requested input that this shared route cannot answer".into(),
                            ));
                        }
                        AgentEvent::Catalog(
                            CatalogEvent::Commands(_)
                            | CatalogEvent::Presets(_)
                            | CatalogEvent::Skills(_),
                        )
                        | AgentEvent::Interaction(
                            InteractionEvent::AsapQueue { .. }
                            | InteractionEvent::QuestionResolved { .. },
                        ) => return Ok(()),
                        _ => {}
                    }
                }
                match &event {
                    AgentEvent::Interaction(InteractionEvent::Error { code, message })
                        if is_pi
                            && code
                                == crate::backends::pi::adapter::UNSUPPORTED_SHARED_DECISION =>
                    {
                        anyhow::bail!("{message}")
                    }
                    AgentEvent::Interaction(InteractionEvent::Approval {
                        id,
                        review: None,
                        ..
                    }) if is_pi => {
                        self.register_pi_decision(id)?;
                        self.approval = Some(ApprovalKey {
                            binding: self.binding().context("Missing Pi decision binding")?,
                            request_id: id.clone(),
                        });
                    }
                    AgentEvent::Session(SessionEvent::Attached(_) | SessionEvent::List { .. })
                    | AgentEvent::Timeline(
                        TimelineEvent::Snapshot { .. } | TimelineEvent::History { .. },
                    ) => anyhow::bail!("Unexpected native attachment or history replacement"),
                    AgentEvent::Session(SessionEvent::Status(status)) => {
                        self.status = status.clone();
                        if *status == AgentStatus::Idle {
                            self.steering_available = false;
                        }
                    }
                    AgentEvent::Catalog(CatalogEvent::Models { current, providers }) => {
                        self.live_model.clone_from(current);
                        self.models.clone_from(providers);
                    }
                    AgentEvent::Interaction(InteractionEvent::Approval {
                        review: Some(review),
                        label,
                        ..
                    }) => {
                        ensure!(
                            Some(review.key.binding) == self.binding()
                                && self.can_review
                                && review.is_reviewable(label),
                            "Native approval review did not match the active binding"
                        );
                        self.approval = Some(review.key.clone());
                    }
                    AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key })
                        if self.approval.as_ref() == Some(key) =>
                    {
                        self.approval = None
                    }
                    AgentEvent::Interaction(InteractionEvent::Question {
                        request_id,
                        session_id,
                        questions,
                    }) if self.matches_session(session_id) => {
                        if is_pi {
                            self.register_pi_decision(request_id)?;
                        }
                        self.question = Some((request_id.clone(), questions.clone()));
                    }
                    AgentEvent::Interaction(InteractionEvent::Question { .. }) if is_pi => {
                        anyhow::bail!("Pi sent an extension decision for another native session");
                    }
                    AgentEvent::Interaction(InteractionEvent::QuestionResolved {
                        request_id,
                        ..
                    }) if self
                        .question
                        .as_ref()
                        .is_some_and(|(id, _)| id == request_id) =>
                    {
                        self.question = None;
                    }
                    // Unowned decisions and local/private controls are not shared.
                    AgentEvent::Interaction(
                        InteractionEvent::Approval { .. }
                        | InteractionEvent::Question { .. }
                        | InteractionEvent::SetEditorText { .. },
                    ) => return Ok(()),
                    _ => (),
                }
                let mut cancelled_without_admission = false;
                if self.uses_dsh_acp() {
                    match &event {
                        AgentEvent::Timeline(TimelineEvent::Append(record)) if matches!(&record.fact, e_runtime::agent::TimelineFact::TurnEnd { reason: Some(reason), .. } if reason == "cancelled") =>
                        {
                            ensure!(
                                self.log.as_ref().is_some_and(|log| log.owns(operation)),
                                "Unowned DSH ACP cancellation"
                            );
                            self.dsh_cancellation = Some(DshCancellation::Matched);
                        }
                        AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                            request_id,
                            session_id,
                            confirmed: true,
                        }) if self.dsh_cancellation.is_some() => {
                            ensure!(
                                self.dsh_cancellation == Some(DshCancellation::Matched),
                                "DSH ACP prompt ended without confirming cancellation"
                            );
                            cancelled_without_admission = self
                                .log
                                .as_mut()
                                .context("Missing DSH ACP transcript")?
                                .settle_unobserved_dsh_cancellation(
                                    operation, request_id, session_id,
                                )
                                .await?;
                        }
                        AgentEvent::Timeline(TimelineEvent::Append(record))
                            if self.dsh_cancellation.is_some()
                                && !matches!(
                                    record.fact,
                                    e_runtime::agent::TimelineFact::UserMessage { .. }
                                ) =>
                        {
                            return Ok(())
                        }
                        _ => (),
                    }
                }
                let awaiting_admission =
                    self.owns_prompt(operation) || (is_pi && self.prompt.is_some());
                let pi_finished = is_pi
                    && matches!(&event, AgentEvent::Timeline(TimelineEvent::Append(record))
                    if matches!(record.fact, e_runtime::agent::TimelineFact::RunFinished));
                if pi_finished {
                    self.withdraw_approval()?;
                    self.withdraw_question("retired")?;
                }
                let mut admitted = false;
                let mut handled_locally = false;
                let mut record_echo = false;
                let mut dsh_echo = false;
                if let Some(log) = &mut self.log {
                    dsh_echo = self.backend == BackendId::Dsh && log.owns_dsh_user_echo(&event);
                    if is_pi
                        && log.pi_rejection(&event).await?.is_some()
                        && self.native_record.is_none()
                    {
                        self.prompt = None;
                        self.fail_submission("Pi rejected the prompt", false);
                        return Ok(());
                    }
                    if is_pi {
                        handled_locally =
                            log.pi_handled_input(self.prompt, operation, &event).await?;
                    } else {
                        log.original_echo(&mut event);
                    }
                    let model = self
                        .live_model
                        .as_ref()
                        .filter(|model| {
                            [&model.provider, &model.model].iter().all(|id| {
                                !id.trim().is_empty()
                                    && id.len() <= 256
                                    && !id.chars().any(char::is_control)
                            })
                        })
                        .map(|model| UsedModel {
                            backend: self.backend,
                            provider: model.provider.clone(),
                            model: model.model.clone(),
                        });
                    log.link_tool_preview(&mut event);
                    log.observe(operation, &event, model).await?;
                    admitted = awaiting_admission && log.admitted();
                    if is_pi {
                        log.original_echo(&mut event);
                        record_echo = self.native_record.is_some()
                            && self
                                .submission_echo
                                .as_ref()
                                .is_some_and(|(operation, _, _)| log.owns(Some(*operation)));
                        if pi_finished {
                            ensure!(
                                !awaiting_admission || self.native_record.is_some(),
                                "Pi settled without confirming prompt admission"
                            );
                            if log.switch_ready() {
                                pi::save_native(
                                    self.lease.as_ref().expect("active lease"),
                                    &self.cwd,
                                    log,
                                )
                                .await?;
                            }
                        }
                    }
                }
                if pi_finished {
                    self.settle_pi_followup().await;
                } else if is_pi
                    && matches!(&event, AgentEvent::Timeline(TimelineEvent::Append(record))
                    if matches!(record.fact, e_runtime::agent::TimelineFact::RunStarted))
                {
                    self.tasks.coordinator.start_pi_followup();
                }
                self.observe_task_result(operation, &event).await?;
                let dsh_settled = self.backend == BackendId::Dsh
                    && matches!(
                        &event,
                        AgentEvent::Interaction(InteractionEvent::PromptSettlement { .. })
                    );
                self.broadcast_submission_event(
                    operation,
                    if is_pi {
                        admitted || record_echo
                    } else {
                        dsh_echo
                    },
                    event,
                )?;
                if self.backend == BackendId::Dsh {
                    if admitted {
                        self.dsh_delivery_status(Some(if self.dsh_settlement {
                            dsh::SETTLING
                        } else {
                            dsh::ADMITTED
                        }))?;
                    } else if dsh_settled
                        && self.log.as_ref().is_some_and(LiveTranscript::switch_ready)
                    {
                        self.dsh_delivery_status(None)?;
                        if self.dsh_cancellation == Some(DshCancellation::Matched) {
                            if cancelled_without_admission {
                                self.fail_submission("DSH ACP confirmed cancellation without confirming input admission; it was not replayed", false);
                            }
                            self.retire_cancelled_acp().await?;
                        }
                    }
                }
                if handled_locally {
                    self.prompt = None;
                    self.submission_echo = None;
                    self.consumed_submission()?;
                } else if admitted {
                    self.prompt = None;
                    self.record_consumed();
                    if self.native_record.is_none() {
                        self.consumed_submission()?;
                    }
                }
            }
            RuntimeEventKind::Error(error) => {
                if self.record_rejected(operation, &error).await? {
                    return Ok(());
                }
                if self.owns_route_control(operation) {
                    self.fail_route_control(
                        &error.to_string(),
                        matches!(
                            error.kind,
                            RuntimeErrorKind::Uncertain | RuntimeErrorKind::Transport
                        ),
                    );
                    return Ok(());
                }
                if self
                    .handoff_interrupt
                    .as_ref()
                    .is_some_and(|handoff| Some(handoff.operation) == operation)
                {
                    self.fail_handoff(&error.to_string(), error.kind != RuntimeErrorKind::Rejected);
                    return Ok(());
                }
                if operation.is_some() && self.steer == operation {
                    if self
                        .log
                        .as_mut()
                        .context("No steering transcript")?
                        .rejection(operation, error.kind)
                        .await?
                        .is_some()
                    {
                        self.steering_available = false;
                        self.steer = None;
                        self.fail_submission(
                            &format!("Native backend rejected steering: {error}"),
                            false,
                        );
                        return Ok(());
                    }
                    return Err(error.into());
                }
                if self.backend == BackendId::Dsh
                    && error.kind == RuntimeErrorKind::Uncertain
                    && self.owns_prompt(operation)
                {
                    self.dsh_delivery_status(Some(dsh::UNCONFIRMED))?;
                    self.prompt = None;
                    self.fail_submission(dsh::UNCONFIRMED, true);
                    return Ok(());
                }
                if let Some(log) = &mut self.log {
                    if log.rejection(operation, error.kind).await?.is_some()
                        && self.owns_prompt(operation)
                    {
                        self.prompt = None;
                        self.fail_submission(
                            &format!("Native backend rejected the prompt: {error}"),
                            false,
                        );
                        return Ok(());
                    }
                }
                if self
                    .tasks
                    .delivery
                    .as_ref()
                    .is_some_and(|delivery| delivery.owns(operation))
                {
                    self.finish_task_delivery(false).await?;
                }
                if operation.is_none()
                    || error.kind == RuntimeErrorKind::Transport
                    || (error.kind == RuntimeErrorKind::Uncertain && self.owns_prompt(operation))
                {
                    return Err(error.into());
                }
                self.broadcast(Update::Failure(error.to_string()))?;
            }
            _ => (),
        }
        Ok(())
    }

    fn dsh_delivery_status(&mut self, text: Option<&str>) -> anyhow::Result<()> {
        self.broadcast(Update::Agent(AgentEvent::Session(
            SessionEvent::ExtensionStatus {
                key: dsh::STATUS_KEY.into(),
                text: text.map(str::to_owned),
            },
        )))
    }

    async fn stop_worker(&mut self) {
        self.text.reset_binding();
        self.tasks.bridge = None;
        self.steering_available = false;
        self.pi_mcp_available = false;
        self.submission_echo = None;
        self.starting = None;
        self.pi_idle = None;
        if let Some(mut worker) = self.worker.take() {
            let _ = worker.shutdown().await;
        }
        self.tasks.aliases = None;
    }

    async fn stop_unsettled_antigravity(&mut self) -> anyhow::Result<()> {
        ensure!(
            !self.antigravity_cleanup_unconfirmed,
            "Local Antigravity worker cleanup could not be verified; this binding remains held"
        );
        let worker = self
            .worker
            .as_mut()
            .context("No active Antigravity worker")?;
        if let Err(error) = worker.shutdown().await {
            self.antigravity_cleanup_unconfirmed = true;
            return Err(error).context(
                "Local Antigravity worker cleanup could not be verified; this binding remains held",
            );
        }
        self.finish_task_delivery(false).await?;
        self.retire_cancelled_acp().await?;
        self.broadcast(Update::Notice(
            "Stopped the local Antigravity worker. Native completion was not confirmed; the input was not replayed. If input is still held, use /new to continue in a separate conversation.".into(),
        ))
    }

    async fn retire_cancelled_acp(&mut self) -> anyhow::Result<()> {
        self.prompt = None;
        self.withdraw_approval()?;
        self.retire_pending_task_results().await?;
        self.stop_worker().await;
        self.log = None;
        self.live_model = None;
        self.status = AgentStatus::Idle;
        self.can_review = false;
        self.dsh_cancellation = None;
        self.tasks.coordinator.retire_parent();
        self.broadcast(Update::Binding(None))?;
        self.broadcast(Update::Agent(AgentEvent::Session(SessionEvent::Status(
            AgentStatus::Idle,
        ))))
    }

    async fn retire(&mut self, error: &str) {
        self.finish_start(Some(error));
        self.recovery_request = None;
        if self.backend != BackendId::Dsh {
            self.restart = Restart::AwaitingSend;
            if let (Some(lease), Some(log)) = (&self.lease, &self.log) {
                if let Err(error) = lease
                    .retire_failed_binding(log.task_parent().0, false)
                    .await
                {
                    let _ = self.broadcast(Update::Failure(format!(
                        "Could not retire failed native binding: {error}"
                    )));
                }
            }
        }
        let _ = self.clear_mcp(Some(error));
        if let Some(record) = self.native_record.take() {
            self.fail_submission(
                "Native Record retired; its body was not replayed",
                record.may_have_run(),
            );
            let _ = self.broadcast(Update::Agent(AgentEvent::Session(
                SessionEvent::ControlPending(false),
            )));
        }
        if self.native_control.take().is_some() {
            let _ = self.broadcast(Update::Agent(AgentEvent::Session(
                SessionEvent::ControlPending(false),
            )));
        }
        self.fail_candidate("Source native binding retired before route confirmation");
        self.fail_route_control(error, true);
        let pending_prompt = self.prompt.take().is_some();
        let pending_steer = self.steer.take().is_some();
        if pending_prompt || pending_steer {
            self.fail_submission(
                &format!("Native consumption is unknown; input was not retried: {error}"),
                true,
            );
        } else if self.handoff_interrupt.is_some() {
            self.fail_handoff(
                "Source interrupt settlement is unknown; target was not started",
                true,
            );
        } else if self
            .queue
            .first()
            .is_some_and(|head| head.phase == SubmissionPhase::Preparing)
        {
            self.fail_submission(&format!("Prompt was not sent: {error}"), false);
        }
        self.handoff_interrupt = None;
        let message = if self.backend == BackendId::Dsh
            && self.log.as_ref().is_some_and(|log| !log.switch_ready())
        {
            format!(
                "Native DSH settlement was not confirmed; the prompt will not be retried: {error}"
            )
        } else {
            error.into()
        };
        let _ = self.broadcast(Update::Failure(message));
        let _ = self.withdraw_approval();
        let _ = self.withdraw_question("retired");
        self.pi_decision_ids.clear();
        if self.backend == BackendId::Dsh && (self.log.is_some() || self.uses_dsh_acp()) {
            self.dsh = None;
            self.dsh_cancellation = None;
        }
        self.log = None;
        self.live_model = None;
        self.status = AgentStatus::Idle;
        self.can_review = false;
        self.stop_worker().await;
        if let Err(error) = self.stop_tasks().await {
            let _ = self.broadcast(Update::Failure(format!(
                "Could not reconcile shared tasks: {error}"
            )));
        }
        let _ = self.broadcast(Update::Binding(None));
        let _ = self.broadcast(Update::Route(Route {
            backend: self.backend,
            model: self.send_model.clone(),
        }));
        let _ = self.publish_queue();
        if self.restart == Restart::AwaitingSend
            && !self.native_children_unverified
            && !self.antigravity_cleanup_unconfirmed
        {
            let _ = self.broadcast(Update::Notice("Send a new message to continue with this history in a fresh native session. Queued work is paused.".into()));
        }
    }
}

#[derive(serde::Deserialize)]
struct SavedDraft {
    agent: String,
    route: Option<SavedRoute>,
}
#[derive(serde::Deserialize)]
struct SavedRoute {
    provider: String,
    model: String,
    effort: Option<String>,
}

async fn page(
    lease: Option<&Conversation>,
    before: Option<Watermark>,
) -> anyhow::Result<(Wire, Option<Watermark>)> {
    let mut next = None;
    let mut entries = Vec::new();
    if let Some(lease) = lease {
        let page = lease.recent_records(before).await?;
        // Worst-case JSON escaping of four bounded text records fits a single frame.
        let start = page.entries.len().saturating_sub(4);
        next = if start > 0 {
            Some(page.entries[start].0)
        } else {
            page.next_after
        };
        for (sequence, entry) in page.entries.into_iter().skip(start) {
            let fact = match entry {
                LocalRecord::CenteredNotice(text) => HistoryFact::Notice(text),
                LocalRecord::Captured(record) => match record.content {
                    RecordContent::User { text } => HistoryFact::User(text),
                    RecordContent::Assistant { text } => HistoryFact::Assistant(text),
                    RecordContent::ToolSummary {
                        tool,
                        summary,
                        facts,
                        preview,
                    } => match preview {
                        Some((tool, snapshot)) => HistoryFact::ToolSnapshot {
                            tool,
                            summary,
                            facts,
                            snapshot: *snapshot,
                        },
                        None => HistoryFact::Tool {
                            tool,
                            summary,
                            facts,
                        },
                    },
                    _ => continue,
                },
            };
            entries.push(HistoryEntry {
                sequence: sequence.sequence(),
                fact,
            });
        }
    }
    let mut message = ServerMessage::History {
        before: next.map(Watermark::sequence),
        entries,
    };
    while serde_json::to_vec(&message)?.len() > e_runtime::local_ipc::MAX_FRAME_BYTES {
        let ServerMessage::History { before, entries } = &mut message else {
            unreachable!()
        };
        ensure!(
            entries.len() > 1,
            "History record exceeds local IPC frame limit"
        );
        entries.remove(0);
        let first = entries[0].sequence;
        *before = Some(first);
        next = Some(Watermark::from_sequence(first).context("Invalid history record sequence")?);
    }
    Ok((Arc::new(message), next))
}

#[cfg(test)]
mod history_tests;
