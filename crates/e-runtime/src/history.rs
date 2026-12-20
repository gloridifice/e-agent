use crate::BackendId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextKind {
    User,
    Assistant,
    ToolSummary,
}

impl ContextKind {
    pub const ALL: [Self; 3] = [Self::User, Self::Assistant, Self::ToolSummary];

    pub fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::ToolSummary => "tool_summary",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ContextMessage {
    pub kind: ContextKind,
    pub text: String,
}

/// Export the latest finalized portion of the attached branch, not UI history.
#[derive(Debug, Clone, Copy)]
pub struct HistoryExportRequest {
    pub max_turns: usize,
    pub max_items: usize,
    pub max_text_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct HistoryExport {
    pub backend: BackendId,
    pub source_id: String,
    /// Newest native turn observed, even if omitted from the export.
    pub head_turn: Option<String>,
    /// Chronological, whole entries in the retained range.
    pub items: Vec<HistoryItem>,
    pub omissions: Vec<HistoryOmission>,
}

#[derive(Debug, Clone)]
pub struct HistoryItem {
    pub turn_id: String,
    pub item_id: String,
    pub content: HistoryContent,
}

#[derive(Debug, Clone)]
pub enum HistoryContent {
    User(String),
    Assistant(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryOmission {
    Limit,
    UnfinishedOrPartialTurn,
    NonTextOrPrivateItem,
}
