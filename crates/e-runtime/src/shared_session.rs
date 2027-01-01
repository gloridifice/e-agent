//! Version-negotiated frontend messages for the local session service.
use std::path::PathBuf;

mod observation;
pub use observation::{ObservationReason, ObservationStatus};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ContextSettings {
    pub fallback_turns: std::num::NonZeroU32,
}

pub const LOCAL_COMPACT_NOTICE: &str = "Local compaction saved. The next send starts a fresh context; original history remains available.";

impl Default for ContextSettings {
    fn default() -> Self {
        Self {
            fallback_turns: std::num::NonZeroU32::new(10).unwrap(),
        }
    }
}

pub const MAX_SNAPSHOT_ROWS: usize = 512;
/// Live rows, fifteen live-state slots and three singleton collections.
pub const MAX_SNAPSHOT_FRAMES: usize = MAX_SNAPSHOT_ROWS + 15 + 3;

use serde::{Deserialize, Serialize};

use crate::{
    agent::{ModelSelection, Question},
    prompt_queue::PromptDelivery,
    AgentEvent, ApprovalDecision, ApprovalKey, ApprovalReview, BackendId, Binding, QuestionAnswer,
};

/// Presentation metadata only. A subscription can replace its own palette.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SvgPalette {
    pub light: bool,
    pub colors: std::collections::BTreeMap<String, u32>,
}

/// Private to one local subscription. Never part of a replay cursor or visitor request.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalContinuity {
    pub current: [u8; 16],
    pub previous: Option<[u8; 16]>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientMessage {
    AttachWithPrompts {
        target: AttachTarget,
        frontend: crate::prompt::Frontend,
        continuity: Option<LocalContinuity>,
    },
    ReadPrompts {
        frontend: crate::prompt::Frontend,
    },
    Attach {
        target: AttachTarget,
    },
    WatchCatalog,
    WatchActivity,
    WatchPresence {
        conversations: Vec<String>,
    },
    ReadPermissionLevel,
    #[cfg(feature = "local")]
    InspectService,
    #[cfg(feature = "local")]
    ShutdownForUpdate,
    #[cfg(feature = "local")]
    LocalCatalog {
        request: crate::local_catalog::Request,
    },
    ManageHost,
    VisitHost,
    VisitStream,
    Act {
        generation: u64,
        id: u64,
        binding: Option<Binding>,
        action: Action,
    },
    TakeControl {
        generation: u64,
        id: u64,
    },
    SvgPalette {
        palette: SvgPalette,
    },
    AssignmentInput {
        generation: u64,
        pending: bool,
    },
    ReleaseLocalShell {
        generation: u64,
        hold: u64,
    },
    Older {
        before: u64,
    },
    Detach,
}

#[cfg(feature = "local")]
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceStatus {
    pub executable: PathBuf,
    pub pid: u32,
    pub active_work: usize,
    pub other_clients: usize,
}

#[cfg(feature = "local")]
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ShutdownReply {
    Accepted,
    Blocked { reason: String },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AttachTarget {
    NewCodex {
        cwd: Option<PathBuf>,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
    },
    NewPi {
        project_approval: Option<bool>,
        cwd: Option<PathBuf>,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
    },
    NewAntigravity {
        cwd: Option<PathBuf>,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
    },
    NewClaude {
        cwd: Option<PathBuf>,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
    },
    NewDsh {
        cwd: Option<PathBuf>,
        executable: Option<PathBuf>,
    },
    Existing {
        conversation: String,
        cursor: Option<Cursor>,
    },
    NewCursor {
        cwd: Option<PathBuf>,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
    },
    NewOmp {
        cwd: Option<PathBuf>,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub stream: String,
    pub sequence: u64,
    pub before: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AttachMode {
    Initial,
    Resume,
    Snapshot {
        durable_through: u64,
        state_events: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub backend: BackendId,
    pub model: Option<ModelSelection>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Btw {
        question: String,
    },
    SavePrompts {
        edit: Box<crate::prompt::Edit>,
    },
    SetPermissionLevel {
        level: crate::PermissionLevel,
    },
    SetSessionPermission {
        level: Option<crate::PermissionLevel>,
    },
    Rename {
        title: Option<String>,
    },
    Mcp {
        request: crate::mcp::McpRequest,
    },
    SubmitRecord {
        text: String,
        state: crate::prompt_queue::PromptState,
        restore_route: bool,
        delivery: PromptDelivery,
    },
    NativeControl {
        control: NativeControl,
    },
    AcquireLocalShell,
    Branch {
        point: BranchPoint,
    },
    BranchChoices,
    SwitchWorkspace {
        /// An empty selector requests only a count refresh for the local listing.
        selector: String,
    },
    Submit {
        text: String,
        route: Route,
        delivery: PromptDelivery,
    },
    DecideWorkspaceTrust {
        key: WorkspaceTrustKey,
        trust: bool,
    },
    EditQueuedPrompt {
        submission: u64,
        expected: String,
        text: String,
    },
    RemoveQueuedPrompt {
        submission: u64,
        expected: String,
    },
    CancelQueuedPrompt {
        submission: u64,
    },
    WithdrawAsap {
        submission: u64,
        confirmation: Option<[u8; 16]>,
    },
    WithdrawAfterTurn {
        submission: u64,
    },
    Interrupt,
    StopAll,
    /// Discard pending input and interrupt only the main run.
    StopMain,
    /// Local controller only. Interrupt the admitted assignment, not a later run or waiting inputs.
    StopAssignment {
        task: crate::bot::Stop,
    },
    ForceEnd,
    ResumeCallbacks,
    DelegateCodex {
        brief: String,
    },
    Delegate {
        agent: String,
        brief: String,
    },
    CancelChild {
        task: String,
    },
    DismissTask {
        task: String,
    },
    DiscardCallback {
        task: String,
    },
    RespondToChild {
        task: String,
        response: ChildResponse,
    },
    DecideApproval {
        key: ApprovalKey,
        decision: ApprovalDecision,
    },
    AnswerConfirmation {
        session_id: String,
        request_id: String,
        allow: bool,
    },
    AnswerQuestions {
        session_id: String,
        request_id: String,
        answers: Vec<QuestionAnswer>,
    },
    CancelQuestions {
        session_id: String,
        request_id: String,
    },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BranchPoint {
    SettledHead,
    BeforeLatestUser,
    BeforeUser { sequence: u64 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BranchChoice {
    pub sequence: u64,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativeControl {
    Compact { instructions: String },
    SetCompactionModel { provider: String, model: String },
    ResetCompactionModel,
    Reload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceTrustKey {
    pub candidate: Binding,
    pub submission: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceTrustReview {
    pub key: WorkspaceTrustKey,
    pub generation: u64,
    pub source: Option<Binding>,
    pub workspace: String,
}

impl WorkspaceTrustReview {
    pub fn reviewable_path(path: &str) -> bool {
        std::path::Path::new(path).is_absolute()
            && path.len() <= 128 * 1024
            && !path.chars().any(|c| c.is_control() || matches!(c,
                '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{206f}'
            ))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submission {
    pub id: u64,
    pub route: Route,
    pub delivery: PromptDelivery,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<SubmittedRecord>,
    pub phase: SubmissionPhase,
    pub agent_transition: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<SubmissionDisplay>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WithdrawalReview {
    pub token: [u8; 16],
    pub submission: u64,
    pub count: usize,
    pub agent: BackendId,
}

impl Submission {
    pub fn withdrawal(&self) -> Action {
        match self.delivery {
            PromptDelivery::Asap => Action::WithdrawAsap {
                submission: self.id,
                confirmation: None,
            },
            PromptDelivery::AfterTurn => Action::WithdrawAfterTurn {
                submission: self.id,
            },
        }
    }

    pub fn editable(&self) -> bool {
        self.display.is_none()
            && matches!(
                self.phase,
                SubmissionPhase::Queued | SubmissionPhase::Waiting
            )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmittedRecord {
    pub state: crate::prompt_queue::PromptState,
    pub restore_route: bool,
    pub binding: Binding,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmissionDisplay {
    pub progress: SubmissionProgress,
    pub notice: Option<SwitchNotice>,
    pub failure: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionProgress {
    Starting,
    Switching,
    Sending,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchNotice {
    pub sequence: u64,
    pub text: String,
}

pub use crate::prompt_queue::SubmissionPhase;

/// Service-owned state, not a native permission review or a delivery receipt.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryState {
    #[default]
    Ready,
    FreshSend,
    NeedsEnd,
    CleanupUnconfirmed,
}

impl RecoveryState {
    pub const KEY: &'static str = "e.session-recovery";
    pub const DISCONNECTED: &'static str =
        "Native worker disconnected; unsettled input will not be replayed";
    const FRESH_SEND: &'static str = "Send a new message to continue with this history.";
    const NEEDS_END: &'static str = "Native work has not settled.";
    const CLEANUP_UNCONFIRMED: &'static str = "Previous work could not be verified as stopped.";

    pub fn blocks_update_restart(self) -> bool {
        matches!(self, Self::NeedsEnd | Self::CleanupUnconfirmed)
    }

    // Use the existing status envelope: older clients can display the guidance,
    // and new clients only offer Force End after seeing this advertisement.
    pub fn event(self) -> AgentEvent {
        let text = match self {
            Self::Ready => None,
            Self::FreshSend => Some(Self::FRESH_SEND),
            Self::NeedsEnd => Some(Self::NEEDS_END),
            Self::CleanupUnconfirmed => Some(Self::CLEANUP_UNCONFIRMED),
        };
        AgentEvent::Session(crate::agent::SessionEvent::ExtensionStatus {
            key: Self::KEY.into(),
            text: text.map(str::to_owned),
        })
    }

    pub fn from_status(text: Option<&str>) -> Self {
        match text {
            None => Self::Ready,
            Some(Self::FRESH_SEND) => Self::FreshSend,
            Some(Self::NEEDS_END) => Self::NeedsEnd,
            // Fail closed on an unknown future phase.
            Some(_) => Self::CleanupUnconfirmed,
        }
    }
}

pub fn cancellable_submission(entries: &[Submission]) -> Option<u64> {
    entries
        .iter()
        .rev()
        .find(|entry| entry.delivery == PromptDelivery::Asap)
        .or_else(|| entries.last())
        .filter(|entry| {
            !matches!(
                entry.phase,
                SubmissionPhase::Configuring
                    | SubmissionPhase::Dispatched
                    | SubmissionPhase::Uncertain
                    | SubmissionPhase::CancellingSteer
            )
        })
        .map(|entry| entry.id)
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChildResponse {
    Approval {
        key: ApprovalKey,
        decision: ApprovalDecision,
    },
    Answers {
        request_id: String,
        answers: Vec<QuestionAnswer>,
    },
    CancelQuestions {
        request_id: String,
    },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildDecision {
    pub task: String,
    pub review: ChildReview,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChildReview {
    Approval {
        label: String,
        reason: String,
        review: ApprovalReview,
    },
    Questions {
        request_id: String,
        session_id: String,
        questions: Vec<Question>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServerMessage {
    Attached {
        conversation: String,
        backend: BackendId,
        route: Option<ModelSelection>,
        cwd: PathBuf,
        title: String,
        seed_draft: Option<String>,
        stream: String,
        mode: AttachMode,
        /// Exclusive sequence before the contiguous updates in this subscription.
        sequence: u64,
        /// Inclusive end of the replay queued at attach time.
        replay_through: u64,
        control: Control,
        binding: Option<Binding>,
        before: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree_discovery_us: Option<u64>,
        #[serde(default)]
        worktree_count: u32,
        permissions: crate::Permissions,
    },
    Update {
        sequence: u64,
        update: Update,
    },
    SnapshotEvent {
        event: AgentEvent,
    },
    Mcp {
        binding: Binding,
        event: crate::mcp::McpEvent,
    },
    SnapshotChildDecisions {
        decisions: Vec<ChildDecision>,
    },
    SnapshotChildTasks {
        tasks: Vec<ChildTaskStatus>,
        callbacks_paused: bool,
    },
    SnapshotSubmissions {
        entries: Vec<Submission>,
    },
    History {
        before: Option<u64>,
        entries: Vec<HistoryEntry>,
    },
    HistoryUnavailable {
        before: u64,
        busy: bool,
    },
    BranchChoices {
        id: u64,
        choices: Vec<BranchChoice>,
    },
    Branched {
        id: u64,
        conversation: String,
        editor: Option<String>,
        continuation: BranchContinuation,
    },
    WithdrawalRequired {
        id: u64,
        review: WithdrawalReview,
    },
    WorkspaceTrustRequired {
        review: WorkspaceTrustReview,
    },
    WorkspaceTrustWithdrawn {
        key: WorkspaceTrustKey,
    },
    Reply {
        id: u64,
        error: Option<String>,
    },
    Error {
        message: String,
    },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchContinuation {
    Native,
    HistoryHandoff,
}

/// Per read-only connection; the application resume list fits in one request.
pub const MAX_PRESENCE_IDS: usize = 32;

/// A complete snapshot of known presence for the requested conversation IDs.
/// Omitted IDs are unknown. This traffic never shares an attachment connection.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresenceSnapshot {
    pub rows: Vec<(String, FrontendPresence)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrontendPresence {
    Controller,
    ObserversOnly,
    Unattached,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub generation: u64,
    pub controller: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildTaskStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
    pub task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_log: Option<PathBuf>,
    pub label: String,
    pub backend: BackendId,
    pub model: Option<String>,
    pub started_unix_ms: u64,
    pub retrying: bool,
    #[serde(default)]
    pub command: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_unix_ms: Option<u64>,
}

impl ChildTaskStatus {
    pub fn returning(&self) -> bool {
        self.finished_unix_ms.is_some()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Update {
    BotDispatch {
        sequence: u64,
        link: crate::bot::SessionLink,
    },
    Btw {
        sequence: u64,
        exchange: BtwExchange,
    },
    Permissions(crate::Permissions),
    SessionCreated(String),
    Title(String),
    Workspace(PathBuf),
    Control(Control),
    Binding(Option<Binding>),
    Route(Route),
    Agent(AgentEvent),
    SubmissionEcho {
        submission: u64,
        record: crate::agent::TimelineRecord,
    },
    ChildDecisions(Vec<ChildDecision>),
    WorktreeCount(u32),
    ChildTask(ChildTaskStatus),
    CallbacksPaused(bool),
    ChildSettled {
        task: String,
        label: String,
        succeeded: bool,
        first_line: Option<String>,
        finished_unix_ms: Option<u64>,
    },
    CallbackEntered(Vec<TaskReturn>),
    CallbackSilence {
        remove: Option<u64>,
        add: Option<u64>,
    },
    CallbackDiscarded(Vec<String>),
    Submissions(Vec<Submission>),
    ContextRecovery(ContextRecovery),
    Notice(String),
    Failure(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextRecovery {
    Summary,
    Partial { turns: Option<std::num::NonZeroU32> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskReturn {
    pub task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<String>,
    pub label: String,
    pub succeeded: bool,
    pub first_line: Option<String>,
    pub command_log: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BtwExchange {
    pub question: String,
    pub state: BtwState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BtwState {
    Pending,
    Answered(String),
    Failed(String),
    Interrupted,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryEntry {
    pub sequence: u64,
    pub fact: HistoryFact,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Command,
    File,
    Search,
    Tool,
    #[default]
    Native,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Started,
    Completed,
    Failed,
    Cancelled,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolFacts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<crate::tool_observation::Operation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    pub kind: ToolKind,
    pub operand: Option<String>,
    pub status: ToolStatus,
}

impl ToolFacts {
    pub fn display_label<'a>(&'a self, fallback: &'a str) -> &'a str {
        self.shell
            .as_deref()
            .filter(|shell| *shell != "unknown")
            .unwrap_or(fallback)
    }

    pub fn valid(&self) -> bool {
        self.operation.is_none_or(|op| op.kind() == self.kind)
            && self.shell.as_deref().is_none_or(|shell| {
                self.operation == Some(crate::tool_observation::Operation::Command)
                    && crate::tool_observation::safe_shell(shell)
            })
            && self.operand.as_deref().is_none_or(|value| {
                self.kind != ToolKind::Native
                    && value.len() <= 512
                    && crate::tool_data::literal_tool_text(value, 512, false).is_some()
            })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum HistoryFact {
    BotDispatch(crate::bot::SessionLink),
    Btw(BtwExchange),
    CallbackBatch(Vec<TaskReturn>),
    CallbackSilent,
    User(String),
    Assistant {
        text: String,
        completed_unix_ms: Option<u64>,
        interrupted: bool,
    },
    Tool {
        tool: String,
        summary: String,
        facts: ToolFacts,
    },
    ToolSnapshot {
        tool: String,
        summary: String,
        facts: ToolFacts,
        snapshot: crate::tool_snapshot::ToolSnapshot,
    },
    Notice(String),
}
