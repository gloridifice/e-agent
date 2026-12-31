//! Kernel-neutral timeline facts produced by an agent adapter.

use super::tool::ToolActivity;

use crate::tool_data::{MutationDiff, MutationHunk};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SurfaceOperation {
    Append,
    Replace { start: u64, end: u64 },
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ContentBlock {
    Text(String),
    Reasoning(String),
    Image { label: String },
    Custom { namespace: String, kind: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct MessageSource {
    pub kind: Option<String>,
    pub form: Option<String>,
    pub summary: Option<String>,
    pub producer: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

impl TokenUsage {
    pub fn context_tokens(self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    pub fn context_percent(self, window: u64) -> u64 {
        self.context_tokens()
            .saturating_mul(100)
            .saturating_add(window / 2)
            .checked_div(window)
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LifecycleOutcome {
    Success,
    Failure,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RetryStep {
    pub turn: u64,
    pub step: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnStop {
    Cancelled,
    Interrupted,
    TokenLimit,
    RequestLimit,
    Refused,
}

impl TurnStop {
    pub fn from_reason(reason: &str) -> Option<Self> {
        Some(match reason {
            "cancelled" | "aborted" => Self::Cancelled,
            "interrupted" => Self::Interrupted,
            "length" | "max_tokens" | "max-tokens" => Self::TokenLimit,
            "max_turn_requests" => Self::RequestLimit,
            "refusal" => Self::Refused,
            _ => return None,
        })
    }
}

/// Accept only bounded, single-line display text from a provider's message field.
pub fn retry_reason(message: Option<&str>) -> Option<String> {
    let text: String = message?
        .chars()
        .take(512)
        .map(|ch| match ch {
            '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => ' ',
            ch if ch.is_control() => ' ',
            ch => ch,
        })
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolExecutionMetrics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    pub duration_ms: Option<u64>,
    pub output_lines: Option<usize>,
    pub output_lines_truncated: bool,
    pub started_unix_ms: Option<u64>,
    pub ended_unix_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum TimelineFact {
    UserMessage {
        text: String,
        source_kind: Option<String>,
        content: Vec<ContentBlock>,
        source: MessageSource,
    },
    AssistantChunk {
        text: String,
        reasoning: String,
        turn: Option<u64>,
        step: Option<u64>,
        usage: Option<TokenUsage>,
    },
    AssistantMessage {
        /// Assigned by the service after the reply is committed to application history.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        saved_sequence: Option<u64>,
        text: String,
        reasoning: String,
        content: Vec<ContentBlock>,
        turn: Option<u64>,
        step: Option<u64>,
        usage: Option<TokenUsage>,
    },
    /// Live wait after a completed output block, not a new turn or a transcript row.
    AwaitingModel,
    /// Provider-reported price for the immediately following final assistant
    /// message. This is capture metadata and never a transcript surface.
    UsageCost {
        usd_nanos: u64,
    },
    /// Capture-only metadata for the immediately following final response.
    ResponseMetrics {
        duration_ms: Option<u64>,
        outcome: Option<LifecycleOutcome>,
        provider: Option<String>,
        model: Option<String>,
    },
    /// Capture-only enclosing run boundaries, distinct from internal turns.
    RunStarted,
    RunFinished,
    ToolPreparation {
        id: String,
        name: String,
        received_chars: u64,
        state: super::tool::ActivityState,
    },
    ToolCall(ToolActivity),
    /// Shared-session metadata only. Native adapters never emit this wrapper.
    ToolSnapshot {
        fact: Box<TimelineFact>,
        snapshot: crate::tool_snapshot::ToolSnapshot,
    },
    ToolResult {
        activity_id: String,
        output: String,
        state: super::tool::ActivityState,
        output_truncated: bool,
        /// Present only on native history/snapshot records. `Some` with an
        /// unknown duration prevents replay time from masquerading as zero.
        execution_metrics: Option<ToolExecutionMetrics>,
        /// Whether this result immediately begins a new model-thinking phase.
        /// Backends that emit the next model call as an explicit `TurnStart`
        /// leave this false so the lifecycle is not counted twice.
        starts_thinking: bool,
        /// Event-supplied unified mutation text (e.g. Pi `details.patch`).
        mutation_diff: Option<MutationDiff>,
        /// Event-supplied mutation fragments (e.g. DSH edit `meta.diffs`).
        mutation_hunks: Vec<MutationHunk>,
    },
    TurnStart,
    StepStart {
        turn: Option<u64>,
        step: Option<u64>,
    },
    StepEnd {
        turn: Option<u64>,
        step: Option<u64>,
    },
    TurnEnd {
        reason: Option<String>,
        error_message: Option<String>,
        error_code: Option<String>,
    },
    SessionTitle {
        title: Option<String>,
    },
    TodoWrite {
        todos: Vec<(String, String)>,
    },
    RetryScheduled {
        id: String,
        retry: u64,
        max_retries: Option<u64>,
        delay_ms: Option<u64>,
        reason: Option<String>,
        step: Option<RetryStep>,
        covered_turn_end: Option<u64>,
    },
    RetryStarted {
        id: String,
        retry: u64,
        step: Option<RetryStep>,
        reason: Option<String>,
    },
    /// Automatic retries are no longer reported as active, but the outcome is not known.
    RetryPaused {
        id: String,
        reason: Option<String>,
    },
    RetryFinished {
        id: String,
        outcome: LifecycleOutcome,
        reason: Option<String>,
        /// Sequence of a turn error already represented by this retry.
        covered_turn_end: Option<u64>,
    },
    RetryProgress {
        id: String,
        state: super::tool::ActivityState,
        retry: u64,
        max_retries: u64,
        remaining_secs: Option<u64>,
        reason: Option<String>,
        covered_turn_end: Option<u64>,
    },
    CommandStarted {
        id: String,
        name: String,
        args: Option<String>,
    },
    CommandFinished {
        id: String,
        success: bool,
        text: Option<String>,
    },
    SubagentStarted {
        root_id: String,
        parent_id: String,
        activity: ToolActivity,
    },
    SubagentFinished {
        id: String,
        failed: bool,
        output: String,
        output_truncated: bool,
        update: Option<Box<ToolActivity>>,
    },
    WorkflowStarted {
        id: String,
        name: String,
    },
    WorkflowMemberStarted {
        workflow_id: String,
        sequence: u64,
        label: String,
    },
    WorkflowMemberFinished {
        workflow_id: String,
        sequence: u64,
        outcome: LifecycleOutcome,
    },
    WorkflowFinished {
        id: String,
        outcome: LifecycleOutcome,
    },
    CompactionStarted {
        id: String,
        model_name: Option<String>,
    },
    AutoCompactionStarted {
        id: String,
    },
    CompactionSummary {
        id: String,
        summary: String,
    },
    CompactionFinished {
        id: String,
        model_name: Option<String>,
        error: Option<String>,
    },
    AutoCompactionFinished {
        id: String,
        error: Option<String>,
    },
    GoalChanged {
        summary: String,
    },
    ModeChanged {
        mode: String,
    },
    SessionState {
        state: String,
    },
    Audit {
        namespace: String,
        kind: String,
    },
    Custom {
        namespace: String,
        kind: Option<String>,
        summary: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TimelineRecord {
    pub sequence: Option<u64>,
    pub time_ms: Option<u64>,
    pub surface: Option<SurfaceOperation>,
    pub source_sequences: Vec<u64>,
    pub fact: TimelineFact,
}

impl TimelineRecord {
    pub fn is_replay_relevant(&self) -> bool {
        self.is_surface() || self.surface.is_some()
    }

    pub fn is_surface(&self) -> bool {
        matches!(
            self.fact,
            TimelineFact::UserMessage { .. }
                | TimelineFact::AssistantMessage { .. }
                | TimelineFact::ToolCall(_)
                | TimelineFact::ToolSnapshot { .. }
                | TimelineFact::ToolResult { .. }
                | TimelineFact::TurnStart
                | TimelineFact::TurnEnd { .. }
                | TimelineFact::TodoWrite { .. }
                | TimelineFact::RetryScheduled { .. }
                | TimelineFact::RetryStarted { .. }
                | TimelineFact::RetryPaused { .. }
                | TimelineFact::RetryFinished { .. }
                | TimelineFact::RetryProgress { .. }
                | TimelineFact::CommandStarted { .. }
                | TimelineFact::CommandFinished { .. }
                | TimelineFact::SubagentStarted { .. }
                | TimelineFact::SubagentFinished { .. }
                | TimelineFact::WorkflowStarted { .. }
                | TimelineFact::WorkflowMemberStarted { .. }
                | TimelineFact::WorkflowMemberFinished { .. }
                | TimelineFact::WorkflowFinished { .. }
                | TimelineFact::CompactionStarted { .. }
                | TimelineFact::AutoCompactionStarted { .. }
                | TimelineFact::CompactionSummary { .. }
                | TimelineFact::CompactionFinished { .. }
                | TimelineFact::AutoCompactionFinished { .. }
                | TimelineFact::GoalChanged { .. }
                | TimelineFact::ModeChanged { .. }
                | TimelineFact::SessionState { .. }
        )
    }
}
