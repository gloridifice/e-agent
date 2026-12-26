use super::{failure, heartbeat, prompt, text, Receipts};
use e_runtime::{
    agent::{
        TimelineEvent, TimelineFact as F, TimelineRecord, ToolActivity, ToolCapability, TurnStop,
    },
    shared_session::{HistoryEntry, HistoryFact, ToolFacts, ToolStatus},
    tool_observation::Operation,
    AgentEvent,
};

pub(super) fn history(entry: &HistoryEntry, receipts: Receipts<'_>) -> HistoryEntry {
    let fact = match &entry.fact {
        HistoryFact::User(body) => HistoryFact::User(prompt(body, receipts)),
        HistoryFact::Assistant {
            text: body,
            completed_unix_ms,
            interrupted,
        } => HistoryFact::Assistant {
            text: text(body),
            completed_unix_ms: *completed_unix_ms,
            interrupted: *interrupted,
        },
        HistoryFact::CallbackBatch(rows) => HistoryFact::CallbackBatch(super::callback_rows(rows)),
        HistoryFact::CallbackSilent => HistoryFact::CallbackSilent,
        HistoryFact::BotDispatch(_) | HistoryFact::Btw(_) | HistoryFact::Notice(_) => {
            HistoryFact::Notice("Session update".into())
        }
        HistoryFact::Tool { facts, .. } | HistoryFact::ToolSnapshot { facts, .. } => {
            let image = matches!(&entry.fact, HistoryFact::ToolSnapshot { snapshot, .. } if snapshot.call.is_some())
                && facts.valid()
                && facts.operation == Some(Operation::Read)
                && facts.status == ToolStatus::Completed
                && facts
                    .operand
                    .as_deref()
                    .is_some_and(|path| image::ImageFormat::from_path(path).is_ok());
            HistoryFact::Tool {
                tool: if image {
                    "Image"
                } else {
                    facts
                        .operation
                        .filter(|op| op.kind() == facts.kind)
                        .map_or("Tool", Operation::key)
                }
                .into(),
                summary: String::new(),
                facts: ToolFacts {
                    operation: facts.operation.filter(|op| op.kind() == facts.kind),
                    kind: facts.kind,
                    status: facts.status,
                    shell: None,
                    operand: None,
                },
            }
        }
    };
    HistoryEntry {
        sequence: entry.sequence,
        fact,
    }
}

pub(super) fn event(
    event: &TimelineEvent,
    receipts: Receipts<'_>,
    sequence: Option<u64>,
) -> AgentEvent {
    use TimelineEvent as T;
    AgentEvent::Timeline(match event {
        T::Append(item) => match record(item, receipts) {
            Some(mut item) => {
                if matches!(item.fact, F::ToolCall(_) | F::SubagentStarted { .. }) {
                    // Native sequences can be absent or restart with each binding.
                    item.sequence = sequence;
                }
                T::Append(item)
            }
            None => return heartbeat(),
        },
        T::Snapshot { records, truncated } => T::Snapshot {
            records: records
                .iter()
                .filter_map(|item| record(item, receipts))
                .collect(),
            truncated: *truncated,
        },
        T::History { records, has_more } => T::History {
            records: records
                .iter()
                .filter_map(|item| record(item, receipts))
                .collect(),
            has_more: *has_more,
        },
    })
}

pub(super) fn record(item: &TimelineRecord, receipts: Receipts<'_>) -> Option<TimelineRecord> {
    Some(TimelineRecord {
        sequence: item.sequence,
        time_ms: item.time_ms,
        surface: item.surface.clone(),
        source_sequences: item.source_sequences.clone(),
        fact: fact(&item.fact, receipts)?,
    })
}

fn activity(tool: &ToolActivity) -> ToolActivity {
    use ToolCapability as C;
    let label = if crate::live_transcript::image_path(tool).is_some() {
        "Image"
    } else {
        match tool.capability {
            C::Read | C::SkillRead => "read",
            C::View => "view",
            C::Edit => "edit",
            C::Insert => "insert",
            C::Replace => "replace",
            C::Create => "write",
            C::Command => "command",
            C::Search => "search",
            C::Generic | C::Custom { .. } => "Tool",
        }
    };
    ToolActivity {
        id: tool.id.clone(),
        state: tool.state,
        label: label.into(),
        summary: String::new(),
        capability: match tool.capability {
            C::Custom { .. } => C::Generic,
            C::Read
            | C::SkillRead
            | C::View
            | C::Edit
            | C::Insert
            | C::Replace
            | C::Search
            | C::Command
            | C::Create
            | C::Generic => tool.capability.clone(),
        },
        metadata: None,
        reference: None,
        items: Vec::new(),
        preview: None,
    }
}

fn fact(value: &F, receipts: Receipts<'_>) -> Option<F> {
    Some(match value {
        F::UserMessage {
            text: body,
            source_kind,
            source,
            ..
        } => {
            if !matches!(source_kind.as_deref(), None | Some("user"))
                || !matches!(source.kind.as_deref(), None | Some("user"))
                || source.form.as_deref() == Some("instructions")
            {
                return None;
            }
            F::UserMessage {
                text: prompt(body, receipts),
                source_kind: source_kind.clone(),
                content: Vec::new(),
                source: Default::default(),
            }
        }
        F::AssistantChunk {
            text: body,
            turn,
            step,
            ..
        } => F::AssistantChunk {
            text: text(body),
            reasoning: String::new(),
            turn: *turn,
            step: *step,
            usage: None,
        },
        F::AssistantMessage {
            saved_sequence,
            text: body,
            turn,
            step,
            ..
        } => F::AssistantMessage {
            saved_sequence: *saved_sequence,
            text: text(body),
            reasoning: String::new(),
            content: Vec::new(),
            turn: *turn,
            step: *step,
            usage: None,
        },
        F::AwaitingModel
        | F::RunStarted
        | F::RunFinished
        | F::TurnStart
        | F::StepStart { .. }
        | F::StepEnd { .. } => value.clone(),
        F::ToolPreparation { id, state, .. } => F::ToolPreparation {
            id: id.clone(),
            name: "Tool".into(),
            received_chars: 0,
            state: *state,
        },
        F::ToolCall(tool) => F::ToolCall(activity(tool)),
        F::ToolSnapshot { fact: inner, .. } => {
            if !matches!(
                inner.as_ref(),
                F::ToolCall(_)
                    | F::ToolResult { .. }
                    | F::SubagentStarted { .. }
                    | F::SubagentFinished { .. }
            ) {
                return None;
            }
            return fact(inner, receipts);
        }
        F::ToolResult {
            activity_id,
            state,
            starts_thinking,
            ..
        } => F::ToolResult {
            activity_id: activity_id.clone(),
            state: *state,
            starts_thinking: *starts_thinking,
            output: String::new(),
            output_truncated: true,
            execution_metrics: None,
            mutation_diff: None,
            mutation_hunks: Vec::new(),
        },
        F::TurnEnd {
            reason,
            error_message,
            error_code,
        } => F::TurnEnd {
            reason: reason
                .as_ref()
                .filter(|r| {
                    TurnStop::from_reason(r).is_some()
                        || matches!(
                            r.as_str(),
                            "failed" | "error" | "completed" | "stop" | "end_turn"
                        )
                })
                .cloned(),
            error_message: failure(error_message).or_else(|| failure(error_code)),
            error_code: None,
        },
        F::RetryScheduled {
            id,
            retry,
            max_retries,
            delay_ms,
            step,
            covered_turn_end,
            ..
        } => F::RetryScheduled {
            id: id.clone(),
            retry: *retry,
            max_retries: *max_retries,
            delay_ms: *delay_ms,
            reason: None,
            step: *step,
            covered_turn_end: *covered_turn_end,
        },
        F::RetryStarted {
            id, retry, step, ..
        } => F::RetryStarted {
            id: id.clone(),
            retry: *retry,
            step: *step,
            reason: None,
        },
        F::RetryPaused { id, .. } => F::RetryPaused {
            id: id.clone(),
            reason: None,
        },
        F::RetryFinished {
            id,
            outcome,
            covered_turn_end,
            ..
        } => F::RetryFinished {
            id: id.clone(),
            outcome: *outcome,
            reason: None,
            covered_turn_end: *covered_turn_end,
        },
        F::RetryProgress {
            id,
            state,
            retry,
            max_retries,
            remaining_secs,
            covered_turn_end,
            ..
        } => F::RetryProgress {
            id: id.clone(),
            state: *state,
            retry: *retry,
            max_retries: *max_retries,
            remaining_secs: *remaining_secs,
            reason: None,
            covered_turn_end: *covered_turn_end,
        },
        F::SubagentStarted {
            root_id,
            parent_id,
            activity: tool,
        } => F::SubagentStarted {
            root_id: root_id.clone(),
            parent_id: parent_id.clone(),
            activity: activity(tool),
        },
        F::SubagentFinished { id, failed, .. } => F::SubagentFinished {
            id: id.clone(),
            failed: *failed,
            output: String::new(),
            output_truncated: true,
            update: None,
        },
        F::CompactionStarted { id, .. } => F::CompactionStarted {
            id: id.clone(),
            model_name: None,
        },
        F::AutoCompactionStarted { id } => F::AutoCompactionStarted { id: id.clone() },
        F::CompactionFinished { id, error, .. } => F::CompactionFinished {
            id: id.clone(),
            model_name: None,
            error: failure(error),
        },
        F::AutoCompactionFinished { id, error } => F::AutoCompactionFinished {
            id: id.clone(),
            error: failure(error),
        },
        F::UsageCost { .. }
        | F::ResponseMetrics { .. }
        | F::SessionTitle { .. }
        | F::TodoWrite { .. }
        | F::CommandStarted { .. }
        | F::CommandFinished { .. }
        | F::WorkflowStarted { .. }
        | F::WorkflowMemberStarted { .. }
        | F::WorkflowMemberFinished { .. }
        | F::WorkflowFinished { .. }
        | F::CompactionSummary { .. }
        | F::GoalChanged { .. }
        | F::ModeChanged { .. }
        | F::SessionState { .. }
        | F::Audit { .. }
        | F::Custom { .. } => return None,
    })
}
