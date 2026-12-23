//! Independently scheduled Pi session I/O. Terminal input never waits for this loop.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use e_agent_kernel::timing::{startup_budget, startup_stage, Budget, StartupStage};
use e_runtime::{
    agent::{CatalogEvent, InteractionEvent, SessionEvent, TimelineEvent},
    side::{SessionEnvelope, SessionId, SideCreation, SidePreparationResult, SideSessionSeed},
    spawn_runtime_with_main_stop, AgentEvent, AgentRequest, BackendId, Binding, Capabilities,
    CommandEnvelope, ExecutionBoundary, NativeContinuation, RuntimeCommand, RuntimeError,
    RuntimeErrorKind, RuntimeEventKind, RuntimeEventSender, RuntimeHandle, Support,
};
use tokio::sync::{mpsc, watch};

use super::{
    adapter::AdapterOutput,
    companion::Assets,
    process::{PiLaunchOptions, PiProcessEvent},
    protocol::RpcCommand,
    session_runtime::PiSessionRuntime,
    shared_steering::Steering,
    side::PreparedSideFile,
    Availability,
};

type EventObserver = dyn FnMut(&mut AgentEvent) -> Option<String> + Send;

pub enum SessionWorkerEvent {
    Agent(Box<AgentEvent>),
    Availability(Availability),
    Ready,
    SidePrepared {
        creation: SideCreation,
        result: SidePreparationResult,
        artifact: Option<PreparedSideFile>,
    },
    Fatal(String),
}

pub struct SessionWorker {
    id: SessionId,
    runtime: RuntimeHandle,
    preparations: mpsc::Sender<SideCreation>,
    retry_config: watch::Sender<bool>,
    cancellation: watch::Sender<Option<SideCreation>>,
    events: mpsc::Receiver<SessionEnvelope<SessionWorkerEvent>>,
    switch_idle: watch::Receiver<bool>,
}

impl SessionWorker {
    pub fn start_seeded(
        binding: Binding,
        launch: PiLaunchOptions,
        compaction_path: Option<std::path::PathBuf>,
        observe: impl FnMut(&mut AgentEvent) -> Option<String> + Send + 'static,
        error_auto_retry: bool,
        seed: Option<SideSessionSeed>,
    ) -> Self {
        let (preparations, preparation_rx) = mpsc::channel(1);
        let (retry_config, retry_rx) = watch::channel(error_auto_retry);
        let (cancellation, cancel_rx) = watch::channel(None);
        let (event_tx, events) = mpsc::channel(16);
        let (idle_tx, switch_idle) = watch::channel(false);
        let id = SessionId(binding.instance);
        let runtime = start_runtime(
            binding,
            launch,
            compaction_path,
            Box::new(observe),
            seed,
            SidePorts {
                preparations: preparation_rx,
                retry_config: retry_rx,
                cancellation: cancel_rx,
                events: event_tx,
                switch_idle: idle_tx,
            },
        );
        Self {
            id,
            runtime,
            preparations,
            retry_config,
            cancellation,
            events,
            switch_idle,
        }
    }

    pub fn switch_idle(&self) -> bool {
        *self.switch_idle.borrow()
    }

    pub fn requests(&self) -> e_runtime::CommandSender {
        self.runtime.command_sender()
    }

    pub fn prepare_side(&self, creation: SideCreation) -> Result<(), String> {
        if creation.source() != self.id {
            return Err("The side source no longer belongs to this worker".into());
        }
        self.preparations
            .try_send(creation)
            .map_err(|_| "Side preparation is unavailable or already queued".into())
    }

    pub fn cancel_side(&self, creation: SideCreation) {
        self.cancellation.send_replace(Some(creation));
    }

    pub fn set_error_auto_retry(&self, value: bool) {
        self.retry_config.send_if_modified(|current| {
            if *current == value {
                false
            } else {
                *current = value;
                true
            }
        });
    }

    pub async fn recv(&mut self) -> Option<SessionEnvelope<SessionWorkerEvent>> {
        loop {
            tokio::select! {
                local = self.events.recv(), if !(self.events.is_closed() && self.events.is_empty()) => {
                    if local.is_some() { return local; }
                }
                event = self.runtime.recv() => {
                    let event = event?;
                    if event.binding != self.runtime.binding() { continue; }
                    let payload = match event.kind {
                        RuntimeEventKind::Agent(value) => SessionWorkerEvent::Agent(Box::new(value)),
                        RuntimeEventKind::Ready(_) => SessionWorkerEvent::Ready,
                        RuntimeEventKind::Error(error) if event.operation.is_none() => SessionWorkerEvent::Fatal(error.to_string()),
                        RuntimeEventKind::Error(error) => SessionWorkerEvent::Agent(Box::new(error_event("pi-request", error.to_string()))),
                        _ => continue,
                    };
                    return Some(SessionEnvelope { session: self.id, payload });
                }
            }
        }
    }

    pub fn request_shutdown(&self) {
        self.runtime.request_shutdown();
    }

    pub async fn shutdown(&mut self) -> Result<(), RuntimeError> {
        self.runtime.shutdown().await
    }
}

struct SidePorts {
    preparations: mpsc::Receiver<SideCreation>,
    retry_config: watch::Receiver<bool>,
    cancellation: watch::Receiver<Option<SideCreation>>,
    events: mpsc::Sender<SessionEnvelope<SessionWorkerEvent>>,
    switch_idle: watch::Sender<bool>,
}

fn start_runtime(
    binding: Binding,
    launch: PiLaunchOptions,
    compaction_path: Option<std::path::PathBuf>,
    observe: Box<EventObserver>,
    seed: Option<SideSessionSeed>,
    side: SidePorts,
) -> RuntimeHandle {
    spawn_runtime_with_main_stop(binding, |endpoint, main_stop| async move {
        launch.validate_execution()?;
        let execution = launch.execution;
        if execution != ExecutionBoundary::Native && seed.is_some() {
            return Err(RuntimeError::new(
                RuntimeErrorKind::Rejected,
                "Read-only Pi requires a fresh session",
            ));
        }
        let mut stop_rx = endpoint.shutdown;
        let budget = startup_budget(BackendId::Pi, Instant::now());
        let prepared = tokio::select! {
            biased;
            _ = stop_rx.wait_for(|stop| *stop) => return Ok(()),
            prepared = tokio::time::timeout(startup_stage(BackendId::Pi, StartupStage::Initialize, budget, Instant::now()), prepare(launch, compaction_path)) => prepared.unwrap_or_else(|_| Err("Pi process startup timed out".into())),
        };
        let result = match prepared {
            Ok((mut runtime, assets)) => {
                if let Some(assets) = assets
                    .as_ref()
                    .filter(|_| runtime.adapter.shared_extension_ui)
                {
                    runtime.adapter.permission_hook = Some((binding, assets.1.clone()));
                }
                let mut io = WorkerIo {
                    id: SessionId(binding.instance),
                    events: &side.events,
                    runtime_events: endpoint.events,
                    observe,
                    reported_history_error: None,
                    pending: VecDeque::new(),
                };
                let result = tokio::select! {
                    biased;
                    _ = stop_rx.wait_for(|stop| *stop) => Ok(()),
                    result = async {
                        if let Some(seed) = seed {
                            tokio::time::timeout(startup_stage(BackendId::Pi, StartupStage::Session, budget, Instant::now()), initialize_seed(&mut runtime, seed)).await
                                .map_err(|_| "Side session initialization timed out".to_owned())??;
                        }
                        run(&mut runtime, assets.as_ref(), execution, &mut io, WorkerInbox {
                            requests: endpoint.commands, main_stop, preparations: side.preparations, retry_config: side.retry_config, cancellation: side.cancellation, switch_idle: side.switch_idle,
                        }, budget).await
                    } => result,
                };
                if !runtime.process.shutdown_confirmed().await {
                    return Err(RuntimeError::new(
                        RuntimeErrorKind::CleanupUnconfirmed,
                        "Could not confirm Pi process cleanup",
                    ));
                }
                result
            }
            Err(error) => Err(error),
        };
        result.map_err(|message| RuntimeError::new(RuntimeErrorKind::Transport, message))
    })
}

/// Default Pi launch without the application's optional second-pane controls.
#[derive(Default)]
pub struct PiFactory {
    pub executable: Option<String>,
    pub compaction_path: Option<std::path::PathBuf>,
}

impl PiFactory {
    /// Staged worker for typed submissions and ordered operation-batch consumers only.
    /// Do not connect this to `open_with_idle` callers or the legacy runner.
    pub fn open_dispatch(
        binding: Binding,
        options: PiLaunchOptions,
    ) -> Result<RuntimeHandle, RuntimeError> {
        Self::open_dispatch_with_compaction(binding, options, None)
    }

    pub fn open_dispatch_with_compaction(
        binding: Binding,
        options: PiLaunchOptions,
        compaction_path: Option<std::path::PathBuf>,
    ) -> Result<RuntimeHandle, RuntimeError> {
        super::dispatch_worker::open(binding, options, compaction_path, None)
    }

    /// Open an isolated side candidate; its selection and adoption remain runner-owned.
    pub fn open_dispatch_seeded(
        binding: Binding,
        options: PiLaunchOptions,
        compaction_path: Option<std::path::PathBuf>,
        seed: SideSessionSeed,
    ) -> Result<RuntimeHandle, RuntimeError> {
        super::dispatch_worker::open(binding, options, compaction_path, Some(seed))
    }

    pub fn open_session(
        binding: Binding,
        options: PiLaunchOptions,
        compaction_path: Option<std::path::PathBuf>,
        error_auto_retry: bool,
    ) -> RuntimeHandle {
        Self::open_with_idle(binding, options, compaction_path, error_auto_retry).0
    }

    pub fn open_with_idle(
        binding: Binding,
        options: PiLaunchOptions,
        compaction_path: Option<std::path::PathBuf>,
        error_auto_retry: bool,
    ) -> (RuntimeHandle, watch::Receiver<bool>) {
        let (switch_idle, idle) = watch::channel(false);
        let (_preparations, preparations) = mpsc::channel(1);
        let (_retry_config, retry_config) = watch::channel(error_auto_retry);
        let (_cancellation, cancellation) = watch::channel(None);
        let (events, _event_rx) = mpsc::channel(1);
        let runtime = start_runtime(
            binding,
            options,
            compaction_path,
            Box::new(|_| None),
            None,
            SidePorts {
                preparations,
                retry_config,
                cancellation,
                events,
                switch_idle,
            },
        );
        (runtime, idle)
    }
}

impl e_runtime::RuntimeFactory for PiFactory {
    fn backend(&self) -> e_runtime::BackendId {
        e_runtime::BackendId::Pi
    }

    fn open(&self, launch: e_runtime::LaunchRequest) -> Result<RuntimeHandle, RuntimeError> {
        let mut options = PiLaunchOptions::for_cwd(&launch.cwd);
        if let Some(executable) = &self.executable {
            options.executable = executable.clone();
        }
        options.execution = launch.execution;
        options.system_guidance = launch.system_guidance;
        options.session = match launch.continuation {
            Some(value) if value.backend == self.backend() && !value.resume_ref.is_empty() => {
                Some(value.resume_ref)
            }
            None => None,
            _ => {
                return Err(RuntimeError::new(
                    RuntimeErrorKind::Rejected,
                    "invalid Pi continuation",
                ))
            }
        };
        if !launch.host_tools.is_empty() || launch.host_mcp.is_some() {
            return Err(RuntimeError::new(
                RuntimeErrorKind::Unsupported,
                "Pi does not expose application host tools through this factory",
            ));
        }
        options.initial_route = launch.initial_route;
        options.validate_execution()?;
        Ok(Self::open_session(
            launch.binding,
            options,
            self.compaction_path.clone(),
            true,
        ))
    }
}

async fn prepare(
    mut launch: PiLaunchOptions,
    compaction_path: Option<std::path::PathBuf>,
) -> Result<(PiSessionRuntime, Option<Assets>), String> {
    if launch.execution == ExecutionBoundary::ReadOnly {
        launch.shared_extension_ui = true;
        let runtime = PiSessionRuntime::spawn(&launch, None)
            .await
            .map_err(|error| error.to_string())?;
        return Ok((runtime, None));
    }
    let assets = tokio::task::spawn_blocking(Assets::materialize)
        .await
        .map_err(|error| format!("Pi companion preparation failed: {error}"))?
        .map_err(|error| format!("Pi companion preparation failed: {error}"))?;
    if launch.shared_extension_ui {
        launch
            .extension_paths
            .push(assets.directory().join("pie-permission.mjs"));
    }
    if !launch.delegated_child {
        launch
            .extension_paths
            .push(assets.directory().join("pie-companion.mjs"));
    }
    let runtime = PiSessionRuntime::spawn(&launch, compaction_path)
        .await
        .map_err(|error| error.to_string())?;
    Ok((runtime, Some(assets)))
}

async fn initialize_seed(
    runtime: &mut PiSessionRuntime,
    seed: SideSessionSeed,
) -> Result<(), String> {
    let mut commands = Vec::new();
    if seed.session_id.is_none() {
        commands.push((
            "side-init-new",
            RpcCommand::NewChildSession {
                id: "side-init-new".into(),
                parent_session: seed.parent_session_id,
            },
        ));
    }
    if let Some(model) = seed.model {
        commands.push((
            "side-init-model",
            RpcCommand::SetModel {
                id: Some("side-init-model".into()),
                provider: model.provider,
                model_id: model.model,
            },
        ));
        if let Some(level) = model.reasoning_effort {
            commands.push((
                "side-init-effort",
                RpcCommand::SetThinkingLevel {
                    id: Some("side-init-effort".into()),
                    level,
                },
            ));
        }
    }
    for (id, command) in commands {
        runtime
            .process
            .sender()
            .send((command, None))
            .await
            .map_err(|_| "Pi stdin closed during side initialization")?;
        loop {
            let record = match runtime.process.recv().await {
                Some(PiProcessEvent::Record(record)) => record,
                _ => return Err("Pi exited during side initialization".into()),
            };
            if record.kind == "response" && record.string("id") == Some(id) {
                let response =
                    super::protocol::response(&record).map_err(|error| error.to_string())?;
                if !response.success
                    || response
                        .data
                        .as_ref()
                        .and_then(|data| data.get("cancelled"))
                        .and_then(serde_json::Value::as_bool)
                        == Some(true)
                {
                    return Err(response
                        .error
                        .unwrap_or_else(|| "Side initialization was cancelled".into()));
                }
                break;
            }
        }
    }
    Ok(())
}

struct WorkerIo<'a> {
    id: SessionId,
    events: &'a mpsc::Sender<SessionEnvelope<SessionWorkerEvent>>,
    runtime_events: RuntimeEventSender,
    observe: Box<EventObserver>,
    reported_history_error: Option<String>,
    pending: VecDeque<AgentEvent>,
}

impl WorkerIo<'_> {
    async fn publish(&mut self, payload: SessionWorkerEvent) -> Result<(), String> {
        self.events
            .send(SessionEnvelope {
                session: self.id,
                payload,
            })
            .await
            .map_err(|_| "Pi frontend event channel closed".into())
    }

    async fn output(
        &mut self,
        output: AdapterOutput,
        rpc: &mpsc::Sender<super::process::Outbound>,
    ) -> Result<(), String> {
        for command in output.commands {
            rpc.send((command, None))
                .await
                .map_err(|_| "Pi RPC stdin channel closed".to_owned())?;
        }
        for mut event in output.events {
            let attached = matches!(&event, AgentEvent::Session(SessionEvent::Attached(_)));
            let error = (self.observe)(&mut event);
            self.pending.push_back(event);
            if attached {
                self.reported_history_error = None;
            }
            if let Some(error) =
                error.filter(|error| self.reported_history_error.as_ref() != Some(error))
            {
                self.reported_history_error = Some(error.clone());
                self.pending
                    .push_back(error_event("history-recording", error));
            }
        }
        Ok(())
    }
}

fn error_event(code: &str, message: String) -> AgentEvent {
    AgentEvent::Interaction(InteractionEvent::Error {
        code: code.into(),
        message,
    })
}

async fn shared_branch_result(
    result: SidePreparationResult,
    directory: std::path::PathBuf,
    assets: &Assets,
) -> RuntimeEventKind {
    let attach = async {
        let mut seed = match result {
            SidePreparationResult::Ready(seed) => seed,
            SidePreparationResult::Unavailable => return Ok(None),
            SidePreparationResult::Cancelled => return Err("Native Pi branch was cancelled".into()),
            SidePreparationResult::Failed(message) => return Err(message),
        };
        let artifact = tokio::time::timeout(
            Duration::from_secs(15),
            PreparedSideFile::materialize(&mut seed, Some(directory.clone()), assets.directory()),
        )
        .await
        .map_err(|_| "Native Pi branch materialization timed out".to_owned())??;
        let Some(artifact) = artifact else {
            return Ok(None);
        };
        let session = seed
            .session_id
            .as_deref()
            .and_then(|path| {
                super::session_index::verify_local_session(
                    &directory,
                    std::path::Path::new(&seed.workspace),
                    path,
                )
            })
            .ok_or("Native Pi branch did not verify its new session file")?;
        artifact.commit();
        Ok(Some(NativeContinuation {
            backend: BackendId::Pi,
            resume_ref: seed.session_id.unwrap(),
            source_id: session.id,
        }))
    }
    .await;
    match attach {
        Ok(native) => RuntimeEventKind::PreparedBranch(native),
        Err(error) => RuntimeEventKind::Error(RuntimeError::new(RuntimeErrorKind::Rejected, error)),
    }
}

struct WorkerInbox {
    switch_idle: watch::Sender<bool>,
    requests: mpsc::Receiver<CommandEnvelope>,
    main_stop: e_runtime::MainStopReceiver,
    preparations: mpsc::Receiver<SideCreation>,
    retry_config: watch::Receiver<bool>,
    cancellation: watch::Receiver<Option<SideCreation>>,
}

fn read_only_request(command: &RuntimeCommand) -> bool {
    match command {
        RuntimeCommand::Agent(AgentRequest::Input { prompt }) => {
            prompt.plain_text().is_some_and(|text| {
                !text.trim().is_empty() && !text.trim_start().starts_with(['/', '!'])
            })
        }
        RuntimeCommand::Agent(
            AgentRequest::Interrupt | AgentRequest::Ping | AgentRequest::ModelGet,
        ) => true,
        _ => false,
    }
}

async fn run(
    runtime: &mut PiSessionRuntime,
    assets: Option<&Assets>,
    execution: ExecutionBoundary,
    io: &mut WorkerIo<'_>,
    inbox: WorkerInbox,
    budget: Budget,
) -> Result<(), String> {
    let WorkerInbox {
        switch_idle,
        mut requests,
        mut main_stop,
        mut preparations,
        mut retry_config,
        mut cancellation,
    } = inbox;
    let rpc = runtime.process.sender();
    io.output(
        AdapterOutput {
            commands: runtime.adapter.startup_commands(),
            events: Vec::new(),
        },
        &rpc,
    )
    .await?;
    let mut last_availability = None;
    let (mut attached, mut history, mut commands, mut models, mut initialized) =
        (false, false, false, false, false);
    let mut creation = None;
    let mut shared_branch = None;
    let mut input_anchor = None;
    let mut steering = Steering::default();
    let mut after_agent_events = None;
    let mut last_compaction = None;
    let mut tool_payload = None;
    let mut materializing = None;
    let mut materializations = tokio::task::JoinSet::new();
    let now = Instant::now();
    let initialization_deadline =
        now + startup_stage(BackendId::Pi, StartupStage::Control, budget, now);
    loop {
        let retry = *retry_config.borrow_and_update();
        io.output(runtime.adapter.set_error_auto_retry(retry), &rpc)
            .await?;
        let idle = attached
            && runtime.adapter.switch_idle()
            && requests.is_empty()
            && creation.is_none()
            && shared_branch.is_none()
            && materializing.is_none();
        switch_idle.send_if_modified(|previous| {
            let changed = *previous != idle;
            *previous = idle;
            changed
        });
        while let Some(event) = io.pending.pop_front() {
            attached |= matches!(&event, AgentEvent::Session(SessionEvent::Attached(_)));
            history |= matches!(&event, AgentEvent::Timeline(TimelineEvent::Snapshot { .. }));
            commands |= matches!(&event, AgentEvent::Catalog(CatalogEvent::Commands(_)));
            models |= matches!(&event, AgentEvent::Catalog(CatalogEvent::Models { .. }));
            let kind = match event {
                AgentEvent::Timeline(TimelineEvent::Append(record))
                    if tool_payload.is_some()
                        && matches!(
                            record.fact,
                            e_runtime::agent::TimelineFact::ToolCall(_)
                                | e_runtime::agent::TimelineFact::ToolResult { .. }
                        ) =>
                {
                    RuntimeEventKind::CapturedTool {
                        record,
                        payload: tool_payload.take().expect("owned capture"),
                    }
                }
                event => RuntimeEventKind::Agent(event),
            };
            io.runtime_events
                .send(None, kind)
                .await
                .map_err(|error| error.to_string())?;
        }
        tool_payload = None;
        if let Some((operation, event)) = after_agent_events.take() {
            io.runtime_events
                .send(operation, event)
                .await
                .map_err(|error| error.to_string())?;
        }
        let availability = runtime.adapter.tip_availability();
        if last_availability.as_ref() != Some(&availability) {
            if !io.events.is_closed() {
                io.publish(SessionWorkerEvent::Availability(availability.clone()))
                    .await?;
            }
            last_availability = Some(availability);
        }
        if !initialized && attached && history && commands && models {
            initialized = true;
            switch_idle.send_replace(runtime.adapter.switch_idle() && requests.is_empty());
            let available = || {
                if execution == ExecutionBoundary::Native {
                    Support::Available {
                        constraints: Vec::new(),
                    }
                } else {
                    Support::Unsupported
                }
            };
            io.runtime_events
                .send(
                    None,
                    RuntimeEventKind::Ready(Capabilities {
                        execution,
                        resume: available(),
                        steering: available(),
                        questions: available(),
                        approvals: available(),
                        ..Capabilities::default()
                    }),
                )
                .await
                .map_err(|error| error.to_string())?;
        }
        let deadline = [
            runtime.adapter.retry_deadline(),
            runtime.adapter.mcp_deadline(),
            runtime.adapter.extension_deadline(),
            runtime.adapter.interrupt_deadline(),
            runtime.side.deadline(),
            steering.deadline(),
            (!initialized).then_some(initialization_deadline),
        ]
        .into_iter()
        .flatten()
        .min();
        tokio::select! {
            staged = steering.advance() => {
                if let Some((operation, event)) = staged? {
                    io.runtime_events.send(operation, event).await.map_err(|error| error.to_string())?;
                }
            }
            record = runtime.process.recv() => {
                let mut record = match record {
                    Some(PiProcessEvent::Record(record)) => record,
                    Some(PiProcessEvent::Fatal(error)) => return Err(error),
                    Some(PiProcessEvent::Eof) | None => {
                        return Err(runtime.process.exit_error().await);
                    }
                };
                if let Some(expired) = runtime.adapter.expire_extension() { io.pending.push_back(expired); }
                if execution == ExecutionBoundary::ReadOnly && record.string("command") == Some("get_state") && record.bool("success") == Some(true) {
                    let state = record.field("data").ok_or("Pi did not report session state")?;
                    if !state["sessionFile"].is_null() || (!initialized && (state["isStreaming"] != false || state.get("isCompacting").is_some_and(|v| v != false) || state["sessionId"].as_str().is_none_or(str::is_empty))) {
                        return Err("Pi did not confirm a fresh unsaved session".into());
                    }
                }
                if runtime.adapter.shared_extension_ui && super::side::is_chooser(&record) {
                    return Err("Pi side-session chooser is unsupported on this binding".into());
                }
                if let Some(cancel) = runtime.side.route_chooser(&mut record) {
                    rpc.send((cancel, None)).await.map_err(|_| "Pi RPC stdin channel closed".to_owned())?;
                    continue;
                }
                if !matches!(record.string("command"), Some("get_session_stats")) {
                    switch_idle.send_replace(false);
                }
                if runtime.adapter.shared_extension_ui {
                    if record.kind == "agent_settled" && record.bool("aborted") == Some(true) {
                        io.runtime_events.send(None, RuntimeEventKind::PiRunAborted)
                            .await.map_err(|error| error.to_string())?;
                    }
                    if record.kind == "message_start" {
                        if let Some((task, receipt)) = record.field("message").and_then(|msg| {
                            (msg["role"] == "custom" && msg["customType"] == "pie-app-task-result").then_some(())?;
                            let task = msg["details"]["task_id"].as_str()?;
                            let receipt = msg["details"]["receipt"].as_str()?;
                            [task, receipt].iter().all(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
                                .then_some((task, receipt))
                        }) {
                            io.runtime_events.send(None, RuntimeEventKind::CallbackInput {
                                task: task.into(), receipt: receipt.into(),
                            }).await.map_err(|error| error.to_string())?;
                            continue;
                        }
                    }
                    let (private, evidence) = steering.record(&record);
                    if private {
                        if let Some((operation, event)) = evidence {
                            io.runtime_events.send(operation, event).await.map_err(|error| error.to_string())?;
                        }
                        continue;
                    }
                    after_agent_events = evidence;
                }
                if let Some(result) = runtime.side.record(&record, runtime.adapter.native_session_id(), Instant::now()) {
                    let assets = assets.ok_or("Pi side sessions require native execution")?;
                    if let Some((operation, directory)) = shared_branch.take() {
                        let event = shared_branch_result(result, directory, assets).await;
                        io.runtime_events.send(Some(operation), event).await.map_err(|error| error.to_string())?;
                    } else if let Some(creation) = creation.take() {
                        if let SidePreparationResult::Ready(mut seed) = result {
                            let directory = runtime.side.take_destination();
                            let staging_root = assets.directory().to_owned();
                            materializing = Some(creation);
                            materializations.spawn(async move {
                                let (result, artifact) = match tokio::time::timeout(Duration::from_secs(15), PreparedSideFile::materialize(&mut seed, directory, &staging_root)).await {
                                    Ok(Ok(artifact)) => (SidePreparationResult::Ready(seed), artifact),
                                    Ok(Err(error)) => (SidePreparationResult::Failed(error), None),
                                    Err(_) => (SidePreparationResult::Failed("Side materialization timed out".into()), None),
                                };
                                SessionWorkerEvent::SidePrepared { creation, result, artifact }
                            });
                        } else {
                            io.publish(SessionWorkerEvent::SidePrepared { creation, result, artifact: None }).await?;
                        }
                    }
                }
                if let Some(operation) = input_anchor {
                    if record.kind == "message_end" {
                        if let Some(message) = record.fields.get("message").filter(|message| message["role"] == "user") {
                            if let Some(timestamp) = message["timestamp"].as_u64() {
                                io.runtime_events.send(Some(operation), RuntimeEventKind::NativeInputAnchor(format!("pi:{timestamp}"))).await.map_err(|error| error.to_string())?;
                            }
                        }
                    } else if record.kind == "agent_end" {
                        input_anchor = None;
                    }
                }
                let source = runtime.adapter.native_session_id().to_owned();
                if runtime.adapter.shared_extension_ui && record.kind == "compaction_end" {
                    use super::checkpoint::Completion;
                    match super::checkpoint::completed(&record, runtime.adapter.compaction_location()).await {
                        Some(Completion::Superseded) => continue,
                        Some(Completion::Current(evidence)) => {
                            if evidence.identity.is_some() && evidence.identity == last_compaction { continue; }
                            last_compaction = evidence.identity;
                            io.runtime_events.send(None, RuntimeEventKind::NativeCompaction(evidence)).await.map_err(|error| error.to_string())?;
                        }
                        None => {}
                    }
                }
                if !super::side::is_control_record(&record) {
                    if runtime.adapter.shared_extension_ui {
                        tool_payload = match record.kind.as_str() {
                            "tool_execution_start" => record.field("args"),
                            "tool_execution_end" => record.field("result"),
                            _ => None,
                        }.filter(|value| !value.is_null()).cloned();
                    }
                    io.output(runtime.adapter.record(record), &rpc).await?;
                }
                if runtime.adapter.native_session_id() != source {
                    io.output(runtime.cancel_side(), &rpc).await?;
                    if let Some(creation) = creation.take() { io.publish(SessionWorkerEvent::SidePrepared { creation, result: SidePreparationResult::Cancelled, artifact: None }).await?; }
                }
            }
            request = main_stop.recv(&mut requests, input_anchor), if initialized => {
                let request = match request {
                    Ok(Some(request)) => request,
                    Ok(None) => return Ok(()),
                    Err(operation) => {
                        io.runtime_events.send(Some(operation), RuntimeEventKind::Error(RuntimeError::new(RuntimeErrorKind::Rejected, "The targeted Pi turn has ended"))).await.map_err(|error| error.to_string())?;
                        continue;
                    }
                };
                switch_idle.send_replace(false);
                if execution == ExecutionBoundary::ReadOnly && !read_only_request(&request.command) {
                    io.runtime_events.send(Some(request.operation), RuntimeEventKind::Error(RuntimeError::new(RuntimeErrorKind::Unsupported, "Read-only Pi accepts ordinary text prompts, not commands or session controls"))).await.map_err(|error| error.to_string())?;
                    continue;
                }
                if let Some(expired) = runtime.adapter.expire_extension() { io.pending.push_back(expired); }
                if let RuntimeCommand::CancelSteer { target } = request.command {
                    let evidence = if runtime.adapter.shared_extension_ui {
                        steering.cancel(request.operation, target, &rpc).await?
                    } else {
                        Some((Some(request.operation), RuntimeEventKind::SteerWithdrawalUnconfirmed { target }))
                    };
                    if let Some((operation, event)) = evidence {
                        io.runtime_events.send(operation, event).await.map_err(|error| error.to_string())?;
                    }
                    continue;
                }
                if let RuntimeCommand::PrepareBranch { directory, before_user } = request.command {
                    let before = before_user.as_deref().and_then(|anchor| anchor.strip_prefix("pi:")).and_then(|time| time.parse::<u64>().ok());
                    if !runtime.adapter.side_sessions_available() || (before_user.is_some() && before.is_none()) {
                        io.runtime_events.send(Some(request.operation), RuntimeEventKind::PreparedBranch(None)).await.map_err(|error| error.to_string())?;
                    } else {
                        let command = runtime.side.begin_shared(runtime.adapter.native_session_id(), before, Instant::now())?;
                        shared_branch = Some((request.operation, directory));
                        rpc.send((command, None)).await.map_err(|_| "Pi RPC stdin channel closed".to_owned())?;
                    }
                    continue;
                }
                let RuntimeCommand::Agent(request_body) = request.command else {
                    io.runtime_events.send(Some(request.operation), RuntimeEventKind::Error(RuntimeError::new(RuntimeErrorKind::Unsupported, "Pi does not expose application host tools"))).await.map_err(|error| error.to_string())?;
                    continue;
                };
                let operation = request.operation;
                let request = request_body;
                if runtime.adapter.shared_extension_ui {
                    if matches!(request, AgentRequest::Interrupt) {
                        if let Some((operation, event)) = steering.interrupt(&rpc) {
                            io.runtime_events.send(operation, event).await.map_err(|error| error.to_string())?;
                        }
                    }
                    if let AgentRequest::Steer { prompt } = request {
                        if let Some(event) = steering.start(operation, prompt, &rpc) {
                            io.runtime_events.send(Some(operation), event).await.map_err(|error| error.to_string())?;
                        }
                        continue;
                    }
                }
                if runtime.adapter.shared_extension_ui
                    && matches!(request.unwrapped(), AgentRequest::Input { .. } | AgentRequest::Command { .. })
                    && !runtime.adapter.switch_idle()
                {
                    io.runtime_events.send(Some(operation), RuntimeEventKind::Error(RuntimeError::new(RuntimeErrorKind::Rejected, "Pi is not verifiably idle"))).await.map_err(|error| error.to_string())?;
                    continue;
                }
                if runtime.adapter.shared_extension_ui && matches!(request.unwrapped(), AgentRequest::Input { .. }) {
                    input_anchor = Some(operation);
                }
                io.output(runtime.adapter.request(request), &rpc).await?;
            }
            completed = materializations.join_next(), if !materializations.is_empty() => {
                if let Some(creation) = materializing.take() {
                    let event = match completed {
                        Some(Ok(event)) => event,
                        _ => SessionWorkerEvent::SidePrepared { creation, result: SidePreparationResult::Failed("Side materialization stopped".into()), artifact: None },
                    };
                    io.publish(event).await?;
                }
            }
            requested = preparations.recv(), if initialized && !preparations.is_closed() && materializations.is_empty() => {
                let Some(requested) = requested else { continue; };
                if *cancellation.borrow() == Some(requested) { continue; }
                if execution != ExecutionBoundary::Native {
                    io.publish(SessionWorkerEvent::SidePrepared { creation: requested, result: SidePreparationResult::Unavailable, artifact: None }).await?;
                    continue;
                }
                match runtime.prepare_side(requested.kind(), Instant::now()) {
                    Ok(command) => {
                        creation = Some(requested);
                        rpc.send((command, None)).await.map_err(|_| "Pi RPC stdin channel closed".to_owned())?;
                    }
                    Err(message) => io.publish(SessionWorkerEvent::SidePrepared { creation: requested, result: SidePreparationResult::Failed(message), artifact: None }).await?,
                }
            }
            changed = cancellation.changed(), if cancellation.has_changed().is_ok() => {
                if changed.is_err() { continue; }
                let cancelled = *cancellation.borrow_and_update();
                if creation.is_some() && cancelled == creation {
                    io.output(runtime.cancel_side(), &rpc).await?;
                    if let Some(creation) = creation.take() { io.publish(SessionWorkerEvent::SidePrepared { creation, result: SidePreparationResult::Cancelled, artifact: None }).await?; }
                }
            }
            _ = retry_config.changed(), if retry_config.has_changed().is_ok() => {}
            _ = e_runtime::wait_for_deadline(deadline) => {
                if runtime.adapter.interrupt_deadline().is_some_and(|due| Instant::now() >= due) {
                    return Err("Pi did not confirm cancellation and the subsequent session state; the input was not replayed".into());
                }
                if !initialized && Instant::now() >= initialization_deadline {
                    return Err("Pi session initialization timed out before state, history, commands and models were ready".into());
                }
                if let Some((operation, event)) = steering.expire(Instant::now()) {
                    io.runtime_events.send(operation, event).await.map_err(|error| error.to_string())?;
                }
                if let Some(expired) = runtime.adapter.expire_extension() { io.pending.push_back(expired); }
                io.output(runtime.adapter.tick_retry(Instant::now()), &rpc).await?;
                io.output(runtime.adapter.tick_mcp(Instant::now()), &rpc).await?;
                if runtime.side.deadline().is_some_and(|deadline| deadline <= Instant::now()) {
                    io.output(runtime.cancel_side(), &rpc).await?;
                    if let Some((operation, _)) = shared_branch.take() {
                        io.runtime_events.send(Some(operation), RuntimeEventKind::Error(RuntimeError::new(RuntimeErrorKind::Uncertain, "Native Pi branch timed out"))).await.map_err(|error| error.to_string())?;
                    }
                    if let Some(creation) = creation.take() { io.publish(SessionWorkerEvent::SidePrepared { creation, result: SidePreparationResult::Failed("Side preparation timed out".into()), artifact: None }).await?; }
                }
            }
        }
    }
}
