//! Facts observed from an agent kernel or completed executable effect.

pub mod timeline;
pub mod tool;

pub use timeline::*;
pub use tool::*;

pub use e_runtime::agent::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewEvent {
    Resolved {
        request_id: crate::preview::PreviewRequestId,
        key: crate::preview::PreviewKey,
        revision: crate::preview::PreviewRevision,
        result: Result<crate::preview::PreviewContent, String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadlineEvent {
    Animation,
    Frame,
}

#[derive(Debug, Clone)]
pub enum AgentEvent {
    Private,
    Mcp(crate::mcp::types::McpEvent),
    Session(SessionEvent),
    Timeline(TimelineEvent),
    Catalog(CatalogEvent),
    Interaction(InteractionEvent),
    Preview(PreviewEvent),
    EffectCompleted(crate::action::EffectResult),
    Deadline(DeadlineEvent),
}

impl From<e_runtime::AgentEvent> for AgentEvent {
    fn from(event: e_runtime::AgentEvent) -> Self {
        match event {
            e_runtime::AgentEvent::GeneratedText { .. }
            | e_runtime::AgentEvent::Compacted { .. } => Self::Private,
            e_runtime::AgentEvent::Mcp(value) => Self::Mcp(value),
            e_runtime::AgentEvent::Session(value) => Self::Session(value),
            e_runtime::AgentEvent::Timeline(value) => Self::Timeline(value),
            e_runtime::AgentEvent::Catalog(value) => Self::Catalog(value),
            e_runtime::AgentEvent::Interaction(value) => Self::Interaction(value),
        }
    }
}
