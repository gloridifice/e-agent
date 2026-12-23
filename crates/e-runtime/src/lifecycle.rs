use std::{fmt, path::PathBuf};

#[cfg(feature = "local")]
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};

use crate::{agent::ModelSelection, AgentEvent, AgentRequest};

/// No periodic wakeup when the worker has no pending deadline.
pub async fn wait_for_deadline(deadline: Option<std::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
        None => std::future::pending::<()>().await,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendId {
    Pi,
    Dsh,
    Codex,
    Antigravity,
    Claude,
    Cursor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompactionKind {
    NativeWithOptions,
    NativeBare,
    LocalHandoff,
}

impl BackendId {
    pub const fn compaction(self) -> CompactionKind {
        match self {
            Self::Pi => CompactionKind::NativeWithOptions,
            Self::Codex => CompactionKind::NativeBare,
            Self::Claude | Self::Cursor | Self::Antigravity | Self::Dsh => {
                CompactionKind::LocalHandoff
            }
        }
    }

    pub const ALL: [Self; 6] = [
        Self::Pi,
        Self::Dsh,
        Self::Codex,
        Self::Antigravity,
        Self::Claude,
        Self::Cursor,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::Dsh => "dsh",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::Claude => "claude",
            Self::Cursor => "cursor",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Cursor => "Cursor",
            _ => self.name(),
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|backend| backend.name() == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Binding {
    pub instance: u64,
    pub epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OperationId(pub u64);

#[derive(Debug, Clone)]
pub struct LaunchRequest {
    pub binding: Binding,
    pub cwd: PathBuf,
    /// Adapter-owned token, meaningful only with the named backend.
    pub continuation: Option<NativeContinuation>,
    pub initial_route: Option<ModelSelection>,
    /// Native settings remain authoritative; never lower the approval boundary.
    pub policy: LaunchPolicy,
    pub execution: ExecutionBoundary,
    pub host_tools: Vec<HostTool>,
    pub host_mcp: Option<HostMcpServer>,
    pub system_guidance: Vec<String>,
}

#[derive(Clone)]
pub struct HostMcpServer {
    pub name: String,
    pub url: String,
    pub bearer_token: String,
}

impl fmt::Debug for HostMcpServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostMcpServer")
            .field("name", &self.name)
            .field("url", &self.url)
            .field("bearer_token", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct NativeContinuation {
    pub backend: BackendId,
    pub resume_ref: String,
    pub source_id: String,
}

impl fmt::Debug for NativeContinuation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeContinuation")
            .field("backend", &self.backend)
            .field("source_id", &self.source_id)
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub struct LivePermissions(std::sync::Arc<dyn Fn() -> crate::PermissionLevel + Send + Sync>);

impl LivePermissions {
    pub fn new(resolve: impl Fn() -> crate::PermissionLevel + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(resolve))
    }
    pub fn level(&self) -> crate::PermissionLevel {
        (self.0)()
    }
}
impl std::fmt::Debug for LivePermissions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LivePermissions")
    }
}
impl PartialEq for LivePermissions {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for LivePermissions {}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LaunchPolicy {
    #[default]
    NativeDefault,
    FullAccess,
    Managed(LivePermissions),
}

/// A binding-wide cap on execution, independent of approval decisions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExecutionBoundary {
    #[default]
    Native,
    ReadOnly,
    WorkspaceWrite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enforcement {
    Native,
    NativeSandbox,
    RestrictedTools,
}

impl ExecutionBoundary {
    /// Supported mechanism, not confirmation of a particular launch.
    pub fn enforcement(self, backend: BackendId) -> Option<Enforcement> {
        match (self, backend) {
            (Self::Native, _) => Some(Enforcement::Native),
            (Self::ReadOnly | Self::WorkspaceWrite, BackendId::Codex) => {
                Some(Enforcement::NativeSandbox)
            }
            (Self::ReadOnly, BackendId::Pi | BackendId::Claude) => {
                Some(Enforcement::RestrictedTools)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostTool {
    pub name: String,
    pub description: String,
    /// JSON Schema for the application-owned arguments.
    pub input_schema: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostToolRequest {
    pub call_id: String,
    pub run_id: String,
    pub name: String,
    pub arguments_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostToolResponse {
    pub call_id: String,
    pub run_id: String,
    pub result: Result<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Support {
    /// Not implemented in this adapter.
    #[default]
    Unsupported,
    /// Implemented, but not available on this live binding.
    Unavailable(String),
    /// Available within the listed constraints, if any.
    Available { constraints: Vec<String> },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// Effective application cap; a native sandbox may narrow the request.
    pub execution: ExecutionBoundary,
    /// Confirmed by the native worker, never inferred from the backend ID.
    pub full_access: bool,
    pub resume: Support,
    pub history_export: Support,
    pub handoff: Support,
    pub steering: Support,
    pub questions: Support,
    pub approvals: Support,
    pub native_child_observation: Support,
    pub native_child_control: Support,
    pub host_tools: Support,
    /// Explicit native evidence negotiated at attachment, when advertised.
    pub prompt_admission: Support,
    pub prompt_settlement: Support,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RuntimeErrorKind {
    Unsupported,
    Rejected,
    Transport,
    Cancelled,
    Uncertain,
    /// A worker could not verify teardown of its owned process resources.
    CleanupUnconfirmed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeError {
    pub kind: RuntimeErrorKind,
    pub message: String,
}

impl RuntimeError {
    pub fn new(kind: RuntimeErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RuntimeError {}

#[derive(Debug, Clone)]
pub enum RuntimeCommand {
    Agent(AgentRequest),
    NativeControl(crate::shared_session::NativeControl),
    /// Target the original steer operation, not the enclosing run.
    CancelSteer {
        target: OperationId,
    },
    HostToolResponse(HostToolResponse),
    ExportHistory(crate::HistoryExportRequest),
    PrepareBranch {
        directory: PathBuf,
        before_user: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct CommandEnvelope {
    pub operation: OperationId,
    pub command: RuntimeCommand,
}

#[derive(Debug, Clone)]
pub struct RuntimeEvent {
    pub binding: Binding,
    /// None for unsolicited updates; causal replies retain their operation ID.
    pub operation: Option<OperationId>,
    pub kind: RuntimeEventKind,
}

#[derive(Debug, Clone)]
pub enum RuntimeEventKind {
    Operations(crate::operation::Batch),
    Agent(AgentEvent),
    /// Worker-to-storage only. Publish the projected record, never the payload.
    CapturedTool {
        record: crate::agent::TimelineRecord,
        payload: serde_json::Value,
    },
    Ready(Capabilities),
    /// A qualified fresh session cannot start without explicit workspace trust.
    WorkspaceTrustRequired,
    Continuation(NativeContinuation),
    HistoryExport(crate::HistoryExport),
    CapabilitiesChanged(Capabilities),
    HostTool(HostToolRequest),
    /// Native collaboration was observed, without a qualified child settlement fence.
    NativeCollaboration,
    /// Live native retry status for the owning turn, not a transcript event.
    Retrying(bool),
    /// The current run demonstrated the native correlation required for steering.
    SteeringAvailable {
        clear_only: bool,
    },
    /// Private evidence that the owned prompt was cancelled and worker cleanup verified.
    /// Does not establish prompt admission or replace the prompt settlement receipt.
    PromptCancelled {
        request_id: String,
        session_id: String,
    },
    /// The adapter correlated the regular input with a native branch anchor.
    NativeInputAnchor(String),
    /// Private completion evidence; never a frontend event or admission receipt.
    NativeCompaction(NativeCompaction),
    NativeControlFinished,
    PreparedBranch(Option<NativeContinuation>),
    /// The backend declined the steer. This never proves a group withdrawal.
    SteerDeferred,
    /// The original steer was revoked; only an explicit attempt can own a reviewed group.
    SteerWithdrawn {
        attempt: Option<OperationId>,
    },
    /// The enclosing operation is the withdrawal attempt, not the original steer.
    SteerWithdrawalUnconfirmed {
        target: OperationId,
    },
    /// Native work settled without establishing whether the steer was consumed.
    SteerUnresolved,
    /// The backend confirmed consumption of this operation in the enclosing run.
    SteerConsumed(crate::agent::TimelineRecord),
    CallbackInput {
        task: String,
        receipt: String,
    },
    /// The shared Pi worker reported an aborted enclosing run before RunFinished.
    PiRunAborted,
    Error(RuntimeError),
}

#[derive(Debug, Clone)]
pub struct NativeCompaction {
    pub identity: Option<[u8; 32]>,
    pub reusable: Option<NativeCompactionSummary>,
}

#[derive(Debug, Clone)]
pub struct NativeCompactionSummary {
    pub text: String,
    pub retained_user: String,
    pub prior: Option<([u8; 32], String)>,
    pub prefix: Vec<NativeCompactionText>,
}

#[derive(Debug, Clone)]
pub struct NativeCompactionText {
    pub user: bool,
    pub text: String,
}

/// Factory validation is synchronous; native startup belongs in the spawned
/// worker. Readiness is sent only after authoritative initialization.
#[cfg(feature = "local")]
pub trait RuntimeFactory: Send + Sync {
    fn backend(&self) -> BackendId;
    fn open(&self, launch: LaunchRequest) -> Result<RuntimeHandle, RuntimeError>;
}

#[cfg(feature = "local")]
pub const COMMAND_CAPACITY: usize = 64;
#[cfg(feature = "local")]
pub const EVENT_CAPACITY: usize = 256;

#[cfg(feature = "local")]
pub struct RuntimeHandle {
    binding: Binding,
    commands: crate::CommandSender,
    idle: watch::Receiver<bool>,
    main_stop: Option<mpsc::Sender<MainStop>>,
    events: mpsc::Receiver<RuntimeEvent>,
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<Result<(), RuntimeError>>>,
    exit: Result<(), RuntimeError>,
}

#[cfg(feature = "local")]
impl RuntimeHandle {
    pub fn binding(&self) -> Binding {
        self.binding
    }

    pub fn idle(&self) -> watch::Receiver<bool> {
        self.idle.clone()
    }

    pub fn command_sender(&self) -> crate::CommandSender {
        self.commands.clone()
    }

    /// Only an already admitted ordinary input can be overtaken safely.
    pub fn try_stop_admitted(
        &self,
        operation: OperationId,
        prompt: OperationId,
    ) -> Result<(), RuntimeError> {
        let unavailable = || {
            RuntimeError::new(
                RuntimeErrorKind::Rejected,
                "Native interrupt queue is unavailable",
            )
        };
        match &self.main_stop {
            Some(port) => port
                .try_send(MainStop { operation, prompt })
                .map_err(|_| unavailable()),
            None => self
                .commands
                .interrupt_admitted(operation, prompt)
                .map_err(|_| unavailable()),
        }
    }

    pub async fn recv(&mut self) -> Option<RuntimeEvent> {
        self.events.recv().await
    }

    pub fn try_recv(&mut self) -> Result<RuntimeEvent, mpsc::error::TryRecvError> {
        self.events.try_recv()
    }

    pub fn request_shutdown(&self) {
        self.stop.send_replace(true);
    }

    pub async fn shutdown(&mut self) -> Result<(), RuntimeError> {
        self.request_shutdown();
        self.join().await
    }

    pub async fn join(&mut self) -> Result<(), RuntimeError> {
        if let Some(task) = &mut self.task {
            let result = task.await;
            self.task = None;
            self.exit = result.unwrap_or_else(|_| {
                Err(RuntimeError::new(
                    RuntimeErrorKind::CleanupUnconfirmed,
                    "Runtime cleanup task failed",
                ))
            });
        }
        self.exit.clone()
    }
}

#[cfg(feature = "local")]
impl Drop for RuntimeHandle {
    fn drop(&mut self) {
        self.request_shutdown();
    }
}

#[cfg(feature = "local")]
pub struct RuntimeEndpoint {
    pub commands: mpsc::Receiver<CommandEnvelope>,
    pub shutdown: watch::Receiver<bool>,
    pub events: RuntimeEventSender,
}

#[cfg(feature = "local")]
#[derive(Clone)]
pub struct RuntimeEventSender {
    binding: Binding,
    idle: watch::Sender<bool>,
    events: mpsc::Sender<RuntimeEvent>,
    shutdown: watch::Receiver<bool>,
}

#[cfg(feature = "local")]
impl RuntimeEventSender {
    pub fn report_idle(&self, idle: bool) {
        self.idle
            .send_if_modified(|value| std::mem::replace(value, idle) != idle);
    }

    pub async fn publish_batch(&self, batch: crate::operation::Batch) -> Result<(), RuntimeError> {
        self.events
            .send(RuntimeEvent {
                binding: self.binding,
                operation: None,
                kind: RuntimeEventKind::Operations(batch),
            })
            .await
            .map_err(|_| RuntimeError::new(RuntimeErrorKind::Uncertain, "Worker event sink lost"))
    }

    pub async fn closed(&self) {
        self.events.closed().await
    }

    pub fn binding(&self) -> Binding {
        self.binding
    }

    pub async fn send(
        &self,
        operation: Option<OperationId>,
        kind: RuntimeEventKind,
    ) -> Result<(), RuntimeError> {
        let mut stop = self.shutdown.clone();
        tokio::select! {
            biased;
            _ = stop.wait_for(|stop| *stop) => Err(RuntimeError::new(RuntimeErrorKind::Cancelled, "Runtime is shutting down")),
            result = self.events.send(RuntimeEvent { binding: self.binding, operation, kind }) => result.map_err(|_| RuntimeError::new(RuntimeErrorKind::Cancelled, "Runtime event receiver closed")),
        }
    }
}

#[cfg(feature = "local")]
struct MainStop {
    operation: OperationId,
    prompt: OperationId,
}

#[cfg(feature = "local")]
pub struct MainStopReceiver(mpsc::Receiver<MainStop>);

#[cfg(feature = "local")]
impl MainStopReceiver {
    /// A stale stop is a refusal for that operation, never an interrupt of the successor.
    pub async fn recv(
        &mut self,
        commands: &mut mpsc::Receiver<CommandEnvelope>,
        active: Option<OperationId>,
    ) -> Result<Option<CommandEnvelope>, OperationId> {
        tokio::select! {
            biased;
            Some(stop) = self.0.recv() => {
                if active != Some(stop.prompt) { return Err(stop.operation); }
                Ok(Some(CommandEnvelope { operation: stop.operation, command: RuntimeCommand::Agent(AgentRequest::Interrupt) }))
            }
            command = commands.recv() => Ok(command),
        }
    }
}

#[cfg(feature = "local")]
pub fn spawn_runtime_with_main_stop<F, Fut>(binding: Binding, run: F) -> RuntimeHandle
where
    F: FnOnce(RuntimeEndpoint, MainStopReceiver) -> Fut,
    Fut: std::future::Future<Output = Result<(), RuntimeError>> + Send + 'static,
{
    let (sender, receiver) = mpsc::channel(1);
    let mut handle = spawn_runtime(binding, |endpoint| {
        run(endpoint, MainStopReceiver(receiver))
    });
    handle.main_stop = Some(sender);
    handle
}

/// Spawn in an active Tokio runtime. The worker must observe shutdown even
/// during native waits, and must clean up resources before returning.
#[cfg(feature = "local")]
pub fn spawn_runtime<F, Fut>(binding: Binding, run: F) -> RuntimeHandle
where
    F: FnOnce(RuntimeEndpoint) -> Fut,
    Fut: std::future::Future<Output = Result<(), RuntimeError>> + Send + 'static,
{
    let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
    launch(
        binding,
        crate::CommandSender::ordered(commands),
        |events, shutdown| {
            run(RuntimeEndpoint {
                commands: command_rx,
                shutdown,
                events,
            })
        },
    )
}

#[cfg(feature = "local")]
pub fn spawn_dispatch_runtime<F, Fut>(binding: Binding, run: F) -> RuntimeHandle
where
    F: FnOnce(crate::DispatchEndpoint) -> Fut,
    Fut: std::future::Future<Output = Result<(), RuntimeError>> + Send + 'static,
{
    let (sender, ports) = crate::submission::channels(binding);
    launch(binding, sender, |events, shutdown| {
        run(crate::DispatchEndpoint {
            ports,
            events,
            shutdown,
        })
    })
}

#[cfg(feature = "local")]
fn launch<F, Fut>(binding: Binding, commands: crate::CommandSender, run: F) -> RuntimeHandle
where
    F: FnOnce(RuntimeEventSender, watch::Receiver<bool>) -> Fut,
    Fut: std::future::Future<Output = Result<(), RuntimeError>> + Send + 'static,
{
    // Keep terminal failure ordered behind accepted facts without waiting for the consumer.
    let (event_tx, events) = mpsc::channel(EVENT_CAPACITY + 1);
    let terminal = event_tx
        .clone()
        .try_reserve_owned()
        .expect("fresh event channel");
    let (stop, shutdown) = watch::channel(false);
    let (idle_tx, idle) = watch::channel(false);
    let event_sender = RuntimeEventSender {
        binding,
        idle: idle_tx,
        events: event_tx,
        shutdown: shutdown.clone(),
    };
    let future = run(event_sender, shutdown);
    let task = tokio::spawn(async move {
        let result = tokio::spawn(future).await.unwrap_or_else(|_| {
            Err(RuntimeError::new(
                RuntimeErrorKind::CleanupUnconfirmed,
                "Runtime supervisor failed",
            ))
        });
        if let Err(error) = &result {
            terminal.send(RuntimeEvent {
                binding,
                operation: None,
                kind: RuntimeEventKind::Error(error.clone()),
            });
        }
        result
    });
    RuntimeHandle {
        binding,
        commands,
        idle,
        main_stop: None,
        events,
        stop,
        task: Some(task),
        exit: Ok(()),
    }
}
