use std::sync::Arc;

use e_runtime::{
    agent::{
        AgentStatus, CatalogEvent, InteractionEvent, SessionEvent, TimelineEvent, TimelineFact,
        TimelineRecord,
    },
    shared_session::{ServerMessage, Update, MAX_SNAPSHOT_ROWS},
    AgentEvent, BackendId,
};

use super::Wire;

#[cfg(test)]
mod tests;

// Reserve frames for session recovery and observer health.
const MAX_ROWS: usize = MAX_SNAPSHOT_ROWS - 2;
const TOOL_BYTES: usize = 4096;
const CHUNK_BYTES: usize = 4096;
const TRUNCATED: &str = "\n[Stream truncated for reattachment]\n";

#[derive(Default)]
pub(super) enum ContextUsage {
    #[default]
    Unknown,
    Current(u64),
    Stale,
}

impl ContextUsage {
    pub(super) fn charge_input(&mut self, tokens: u64) {
        if let Self::Current(used) = self {
            *used = used.saturating_add(tokens);
        }
    }

    pub(super) fn observe(&mut self, update: &Update) {
        let (Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
        | Update::SubmissionEcho { record, .. }) = update
        else {
            return;
        };
        match metadata(record) {
            TimelineFact::AssistantChunk { usage, .. }
            | TimelineFact::AssistantMessage { usage, .. } => {
                if let Some(usage) = usage.filter(|u| {
                    u.input_tokens != 0 || u.cache_read_tokens != 0 || u.cache_write_tokens != 0
                }) {
                    *self = Self::Current(usage.context_tokens());
                    return;
                }
            }
            TimelineFact::UserMessage { text, content, .. }
                if content.iter().all(|part| {
                    matches!(part, e_runtime::agent::timeline::ContentBlock::Text(_))
                }) =>
            {
                self.charge_input(crate::history::context::estimated_tokens(text));
                return;
            }
            // Tool and subagent bodies may already have been moved to private previews.
            TimelineFact::UserMessage { .. }
            | TimelineFact::ToolPreparation { .. }
            | TimelineFact::ToolCall(_)
            | TimelineFact::ToolResult { .. }
            | TimelineFact::SubagentStarted { .. }
            | TimelineFact::SubagentFinished { .. }
            | TimelineFact::CommandFinished { .. } => {}
            _ => return,
        }
        if matches!(self, Self::Current(_)) {
            *self = Self::Stale;
        }
    }
}

#[derive(Default)]
pub(super) struct LiveState {
    attached: Option<Wire>,
    status: Option<Wire>,
    control: Option<Wire>,
    settlement: Option<Wire>,
    progress: Option<Wire>,
    catalog: Option<Wire>,
    commands: Option<Wire>,
    skills: Option<Wire>,
    mcp_available: Option<Wire>,
    mcp_reload_required: Option<Wire>,
    turn: Option<Wire>,
    awaiting_model: Option<Wire>,
    retry: Option<Wire>,
    compaction: Option<(String, Wire)>,
    pub(super) context: ContextUsage,
    approval: Option<Wire>,
    question: Option<Wire>,
    rows: Vec<TimelineRecord>,
}

impl LiveState {
    pub(super) fn observed_tools(&self) -> Vec<serde_json::Value> {
        self.rows
            .iter()
            .filter_map(|row| match metadata(row) {
                TimelineFact::ToolCall(tool)
                    if matches!(
                        tool.state,
                        e_runtime::agent::ActivityState::Running
                            | e_runtime::agent::ActivityState::Waiting
                    ) =>
                {
                    Some(serde_json::json!({
                        "id": tool.id.chars().take(256).collect::<String>(),
                        "label": tool.label.chars().take(160).collect::<String>(),
                        "state": tool.state,
                    }))
                }
                _ => None,
            })
            .take(32)
            .collect()
    }

    pub(super) fn observe(&mut self, backend: BackendId, update: &Update, bytes: usize) {
        let Update::Agent(event) = update else {
            if matches!(update, Update::Binding(None)) {
                *self = Self::default();
            }
            return;
        };
        let slot = match event {
            AgentEvent::Session(SessionEvent::Attached(_)) => &mut self.attached,
            AgentEvent::Session(SessionEvent::ControlPending(_)) => &mut self.control,
            AgentEvent::Session(SessionEvent::Status(status)) => {
                if *status == AgentStatus::Idle {
                    self.clear_turn();
                }
                &mut self.status
            }
            AgentEvent::Session(SessionEvent::ExtensionStatus { key, .. })
                if backend == BackendId::Antigravity && key == "antigravity-settlement" =>
            {
                &mut self.settlement
            }
            AgentEvent::Session(SessionEvent::ExtensionStatus { key, .. })
                if backend == BackendId::Claude && key == e_runtime::agent::progress::KEY =>
            {
                &mut self.progress
            }
            AgentEvent::Catalog(CatalogEvent::Models { .. }) => &mut self.catalog,
            AgentEvent::Catalog(CatalogEvent::Commands(_)) => &mut self.commands,
            AgentEvent::Catalog(CatalogEvent::Skills(_)) => &mut self.skills,
            AgentEvent::Mcp(e_runtime::mcp::McpEvent::Available(_)) => &mut self.mcp_available,
            AgentEvent::Mcp(e_runtime::mcp::McpEvent::ReloadRequired(_)) => {
                &mut self.mcp_reload_required
            }
            AgentEvent::Interaction(InteractionEvent::Approval { .. }) => &mut self.approval,
            AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key }) => {
                if matches!(self.approval.as_deref(), Some(ServerMessage::SnapshotEvent {
                    event: AgentEvent::Interaction(InteractionEvent::Approval { id, review, .. })
                }) if review.as_ref().map_or(id == &key.request_id, |r| r.key == *key))
                {
                    self.approval = None;
                }
                return;
            }
            AgentEvent::Interaction(InteractionEvent::Question { .. }) => &mut self.question,
            AgentEvent::Interaction(InteractionEvent::QuestionResolved { request_id, .. }) => {
                if matches!(self.question.as_deref(), Some(ServerMessage::SnapshotEvent {
                    event: AgentEvent::Interaction(InteractionEvent::Question { request_id: id, .. })
                }) if id == request_id)
                {
                    self.question = None;
                }
                return;
            }
            AgentEvent::Timeline(TimelineEvent::Append(record)) => match &record.fact {
                TimelineFact::AwaitingModel => &mut self.awaiting_model,
                TimelineFact::TurnStart => {
                    self.clear_turn();
                    &mut self.turn
                }
                TimelineFact::TurnEnd { .. } => {
                    if backend == BackendId::Antigravity {
                        self.turn = None;
                        self.retry = None;
                        self.rows
                            .retain(|row| matches!(metadata(row), TimelineFact::ToolCall(_)));
                    } else {
                        self.clear_turn();
                    }
                    return;
                }
                TimelineFact::CompactionStarted { id, .. }
                | TimelineFact::AutoCompactionStarted { id } => {
                    self.compaction = Some((id.clone(), state_event(event.clone())));
                    return;
                }
                TimelineFact::CompactionFinished { id, error, .. }
                | TimelineFact::AutoCompactionFinished { id, error } => {
                    if self
                        .compaction
                        .as_ref()
                        .is_some_and(|(active, _)| active == id)
                    {
                        self.compaction = None;
                        if error.is_none() {
                            self.context = ContextUsage::Unknown;
                        }
                    }
                    return;
                }
                TimelineFact::RetryScheduled { .. } | TimelineFact::RetryStarted { .. } => {
                    &mut self.retry
                }
                TimelineFact::RetryPaused { .. } | TimelineFact::RetryFinished { .. } => {
                    self.retry = None;
                    return;
                }
                _ => {
                    self.row(record, bytes);
                    return;
                }
            },
            _ => return,
        };
        *slot = Some(state_event(event.clone()));
    }

    pub(super) fn has_command(&self, name: &str) -> bool {
        matches!(self.commands.as_deref(), Some(ServerMessage::SnapshotEvent {
            event: AgentEvent::Catalog(CatalogEvent::Commands(items)),
        }) if items.iter().any(|item| item.name == name))
    }

    pub(super) fn has_skill(&self, name: &str) -> bool {
        matches!(self.skills.as_deref(), Some(ServerMessage::SnapshotEvent {
            event: AgentEvent::Catalog(CatalogEvent::Skills(items)),
        }) if items.iter().any(|item| item.name == name))
    }

    pub(super) fn compacting(&self) -> bool {
        self.compaction.is_some()
    }

    pub(super) fn settlement_unconfirmed(&self) -> bool {
        matches!(
            self.settlement.as_deref(),
            Some(ServerMessage::SnapshotEvent {
                event: AgentEvent::Session(SessionEvent::ExtensionStatus { text: Some(_), .. }),
            })
        )
    }

    fn clear_turn(&mut self) {
        self.progress = None;
        self.turn = None;
        self.awaiting_model = None;
        self.retry = None;
        self.rows.clear();
    }

    fn put_tool(&mut self, id: &str, record: TimelineRecord) {
        if let Some(previous) = self.rows.iter_mut().find(|row| tool(row, id)) {
            *previous = record;
        } else if self.rows.len() < MAX_ROWS {
            self.rows.push(record);
        }
    }

    fn row(&mut self, record: &TimelineRecord, bytes: usize) {
        match metadata(record) {
            TimelineFact::ToolPreparation { id, state, .. } => {
                use e_runtime::agent::ActivityState;
                if !matches!(state, ActivityState::Running | ActivityState::Waiting) {
                    self.rows.retain(|row| !matches!(&row.fact, TimelineFact::ToolPreparation { id: active, .. } if active == id));
                } else if bytes <= TOOL_BYTES {
                    self.put_tool(id, record.clone());
                }
            }
            TimelineFact::ToolCall(call) => {
                let mut record = record.clone();
                if bytes > TOOL_BYTES {
                    if let TimelineFact::ToolCall(call) = &mut record.fact {
                        call.reference = None;
                        call.preview = None;
                        call.items.clear();
                        call.summary
                            .truncate(call.summary.floor_char_boundary(2048));
                        call.summary.push('…');
                    }
                }
                self.put_tool(&call.id, record);
            }
            TimelineFact::ToolResult { activity_id, .. } => {
                self.rows.retain(|row| !tool(row, activity_id));
            }
            TimelineFact::AssistantMessage { turn, step, .. } => {
                self.awaiting_model = None;
                self.rows.retain(|row| !chunk(row, *turn, *step));
            }
            TimelineFact::AssistantChunk {
                text,
                reasoning,
                turn,
                step,
                ..
            } => {
                self.awaiting_model = None;
                if let Some(previous) = self.rows.iter_mut().find(|row| chunk(row, *turn, *step)) {
                    if let TimelineFact::AssistantChunk {
                        text: old_text,
                        reasoning: old_reasoning,
                        ..
                    } = &mut previous.fact
                    {
                        append(old_text, text);
                        append(old_reasoning, reasoning);
                    }
                } else if self.rows.len() < MAX_ROWS {
                    let mut record = record.clone();
                    if let TimelineFact::AssistantChunk {
                        text, reasoning, ..
                    } = &mut record.fact
                    {
                        bound(text);
                        bound(reasoning);
                    }
                    self.rows.push(record);
                }
            }
            _ => (),
        }
    }

    pub(super) fn pending_approval(&self) -> Option<&AgentEvent> {
        match self.approval.as_deref()? {
            ServerMessage::SnapshotEvent { event } => Some(event),
            _ => None,
        }
    }

    pub(super) fn events(&self, approval: bool, question: bool) -> Vec<Wire> {
        let mut events = Vec::new();
        events.extend(
            [
                &self.attached,
                &self.catalog,
                &self.commands,
                &self.skills,
                &self.mcp_available,
                &self.mcp_reload_required,
                &self.status,
                &self.control,
                &self.settlement,
                &self.turn,
                &self.progress,
            ]
            .into_iter()
            .filter_map(Clone::clone),
        );
        events.extend(self.rows.iter().map(|record| {
            state_event(AgentEvent::Timeline(TimelineEvent::Append(record.clone())))
        }));
        events.extend(self.awaiting_model.iter().cloned());
        events.extend(self.retry.iter().cloned());
        events.extend(self.compaction.iter().map(|(_, event)| event.clone()));
        if approval {
            events.extend(self.approval.iter().cloned());
        }
        if question {
            events.extend(self.question.iter().cloned());
        }
        events
    }
}

fn tool(record: &TimelineRecord, id: &str) -> bool {
    matches!(metadata(record), TimelineFact::ToolCall(call) if call.id == id)
        || matches!(metadata(record), TimelineFact::ToolPreparation { id: preparing, .. } if preparing == id)
}

pub(super) fn metadata(record: &TimelineRecord) -> &TimelineFact {
    match &record.fact {
        TimelineFact::ToolSnapshot { fact, .. } => fact,
        fact => fact,
    }
}

fn chunk(record: &TimelineRecord, turn: Option<u64>, step: Option<u64>) -> bool {
    matches!(&record.fact, TimelineFact::AssistantChunk { turn: t, step: s, .. } if *t == turn && *s == step)
}

fn append(existing: &mut String, next: &str) {
    if existing.len() <= CHUNK_BYTES {
        let remaining = CHUNK_BYTES.saturating_sub(existing.len());
        existing.push_str(&next[..next.floor_char_boundary(remaining)]);
        if next.len() > remaining {
            existing.push_str(TRUNCATED);
        }
    }
}

fn bound(text: &mut String) {
    if text.len() > CHUNK_BYTES {
        text.truncate(text.floor_char_boundary(CHUNK_BYTES));
        text.push_str(TRUNCATED);
    }
}

fn state_event(event: AgentEvent) -> Wire {
    Arc::new(ServerMessage::SnapshotEvent { event })
}
