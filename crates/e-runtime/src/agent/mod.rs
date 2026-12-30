//! Facts observed from an agent kernel or completed executable effect.

pub mod progress;
pub mod response;
pub mod timeline;
pub mod tool;

pub use timeline::*;
pub use tool::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AgentStatus {
    Idle,
    Running,
    Waiting,
    Error,
    Custom(String),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AttachedSession {
    pub protocol_version: Option<u64>,
    pub max_frame_bytes: Option<usize>,
    pub id: String,
    pub status: AgentStatus,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub title: Option<String>,
    pub workspace: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub live: bool,
    pub created_at: u64,
    /// Modification timestamp; absent when the adapter does not supply it.
    pub modified_at: Option<std::time::SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Delegation {
    pub enabled: bool,
    pub entries: Vec<DelegatedTask>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DelegatedTask {
    pub slot: usize,
    pub label: String,
    pub status: DelegatedStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DelegatedStatus {
    Watching,
    WatchQueued,
    Running,
    Retrying,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SessionEvent {
    Attached(AttachedSession),
    Status(AgentStatus),
    /// Server-owned native control barrier, including post-command reconciliation.
    ControlPending(bool),
    Title(String),
    /// Backend-reported cumulative session cost in USD, not an invoice amount.
    Cost {
        session_id: String,
        usd: Option<f64>,
    },
    /// Local extension status, keyed for replacement or removal.
    ExtensionStatus {
        key: String,
        text: Option<String>,
    },
    /// A normalized service-tier preference reported by a Pi extension.
    FastMode(bool),
    Delegation {
        state: Delegation,
        changed: bool,
    },
    List {
        sessions: Vec<SessionSummary>,
        titles_pending: bool,
    },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum TimelineEvent {
    Snapshot {
        records: Vec<TimelineRecord>,
        truncated: bool,
    },
    Append(TimelineRecord),
    History {
        records: Vec<TimelineRecord>,
        has_more: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Skill {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CommandDescriptor {
    pub name: String,
    pub description: String,
    pub input_hint: Option<String>,
}

pub fn is_provider_login_command(name: &str) -> bool {
    name.eq_ignore_ascii_case("login") || name.eq_ignore_ascii_case("logout")
}

/// Stable fallback messages for clients that receive plain-text session errors.
pub mod dsh_notice {
    pub const INSTALL: &str = "npm install -g @deepseek-ai/dsh@0.2.2-rc.5";
    pub const MISSING: &str = "DSH CLI not found. Install it or check EAGENT_DSH_ACP_EXECUTABLE.";
    pub const INCOMPATIBLE: &str =
        "DSH did not negotiate ACP v1. Update DSH to a compatible version.";
    pub const STARTUP: &str =
        "DSH could not start with --profile acp. If this profile is missing, update DSH.";
    pub const AUTH: &str = "DSH requires authentication. Check your native DSH credentials.";
    pub const DISCONNECTED: &str =
        "DSH disconnected before confirming the outcome. The prompt will not be retried.";
    pub const TIMEOUT: &str = "DSH ACP startup timed out. Check the CLI and network connection.";
}

/// Time budget for a detached, metadata-only model probe.
pub const MODEL_DISCOVERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelDescriptor {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub context_window: Option<u64>,
    pub reasoning: Option<ModelReasoning>,
}

/// Selectable reasoning metadata for one exact provider/model route.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelReasoning {
    pub efforts: Vec<ReasoningEffort>,
    pub default_effort: Option<String>,
}

/// One adapter-owned reasoning effort.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReasoningEffort {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelProvider {
    pub id: String,
    pub name: String,
    pub models: Vec<ModelDescriptor>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelSelection {
    pub provider: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CatalogEvent {
    Skills(Vec<Skill>),
    Commands(Vec<CommandDescriptor>),
    Models {
        providers: Vec<ModelProvider>,
        current: Option<ModelSelection>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QuestionOption {
    pub label: String,
    pub description: Option<String>,
    #[serde(default)]
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Question {
    pub id: String,
    pub question: String,
    pub header: Option<String>,
    pub options: Option<Vec<QuestionOption>>,
    pub multi_select: bool,
    #[serde(default)]
    pub allow_other: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AsapQueueOperation {
    Submit,
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum InteractionEvent {
    AsapQueue {
        session_id: String,
        prompts: Vec<String>,
        operation: Option<AsapQueueOperation>,
        error: Option<String>,
    },
    PromptStateCaptured {
        record_id: u64,
        session_id: String,
        result: Result<ModelSelection, String>,
    },
    PromptDispatched {
        record_id: Option<u64>,
        request_id: String,
        session_id: String,
    },
    PromptAdmission {
        request_id: String,
        session_id: String,
        expects_run: bool,
    },
    PromptRejected {
        request_id: String,
        session_id: String,
    },
    PromptSettlement {
        request_id: String,
        session_id: String,
        confirmed: bool,
    },
    CommandResult {
        id: String,
        outcome: String,
        text: Option<String>,
    },
    Approval {
        id: String,
        capability: ToolCapability,
        label: String,
        reason: String,
        review: Option<crate::ApprovalReview>,
    },
    ApprovalWithdrawn {
        key: crate::ApprovalKey,
    },
    Question {
        request_id: String,
        session_id: String,
        questions: Vec<Question>,
        #[serde(default)]
        follow_up: bool,
    },
    QuestionResolved {
        request_id: String,
        outcome: String,
    },
    Error {
        code: String,
        message: String,
    },
    /// Replace the visible ordinary composer text at an adapter's request.
    /// Hidden Input Page editors retain their own drafts.
    SetEditorText {
        text: String,
    },
    Heartbeat,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum AgentEvent {
    GeneratedText { id: u64, text: Option<String> },
    Compacted { summary: String },
    Mcp(crate::mcp::McpEvent),
    Session(SessionEvent),
    Timeline(TimelineEvent),
    Catalog(CatalogEvent),
    Interaction(InteractionEvent),
}
