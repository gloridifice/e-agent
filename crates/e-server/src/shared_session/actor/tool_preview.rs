use std::path::PathBuf;

use e_runtime::{
    agent::{AgentEvent, TimelineEvent, TimelineFact, ToolActivity, ToolReference},
    tool_data::{literal_tool_path, literal_tool_text, ToolPreviewPrimary},
    tool_snapshot::{self, ToolSnapshot},
    RuntimeEvent, RuntimeEventKind,
};
use tokio::task::JoinHandle;

use crate::storage::RecordId;

pub(super) type Pending = Option<JoinHandle<RuntimeEvent>>;

pub(super) fn needs_write(event: &RuntimeEvent) -> bool {
    matches!(&event.kind, RuntimeEventKind::CapturedTool { .. })
        || matches!(&event.kind, RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
            if matches!(record.fact, TimelineFact::ToolCall(_) | TimelineFact::ToolResult { .. }))
}

pub(super) async fn receive(pending: &mut Pending) -> Option<RuntimeEvent> {
    let job = pending.as_mut()?;
    let result = job.await;
    *pending = None;
    result.ok()
}

pub(super) fn publish(
    root: PathBuf,
    conversation: String,
    mut event: RuntimeEvent,
) -> RuntimeEvent {
    let mut payload = None;
    event.kind = match event.kind {
        RuntimeEventKind::CapturedTool {
            record,
            payload: raw,
        } => {
            payload = Some(raw);
            RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
        }
        kind => kind,
    };
    if let RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) =
        &mut event.kind
    {
        let call = matches!(record.fact, TimelineFact::ToolCall(_));
        let raw_call = call && payload.is_some();
        let saved = RecordId::random().ok().and_then(|id| {
            tool_snapshot::write_capture(&root, &conversation, id.as_str(), &record.fact, payload)
                .map_err(|error| eprintln!("Cannot save tool preview: {error}"))
                .ok()
                .map(|()| id.as_str().to_owned())
        });
        match &mut record.fact {
            TimelineFact::ToolCall(tool) => compact(tool),
            TimelineFact::ToolResult {
                output,
                output_truncated,
                execution_metrics,
                mutation_diff,
                mutation_hunks,
                ..
            } => {
                execution_metrics.get_or_insert_with(|| e_runtime::agent::ToolExecutionMetrics {
                    duration_ms: None,
                    output_lines: Some(output.lines().count()),
                    output_lines_truncated: *output_truncated,
                    started_unix_ms: None,
                    ended_unix_ms: None,
                });
                *output = String::new();
                *mutation_diff = None;
                *mutation_hunks = Vec::new();
            }
            _ => return event,
        }
        if let Some(id) = saved {
            let (call, result) = if call {
                (Some(id), None)
            } else {
                (None, Some(id))
            };
            record.fact = TimelineFact::ToolSnapshot {
                fact: Box::new(record.fact.clone()),
                snapshot: ToolSnapshot {
                    conversation,
                    raw_call: if raw_call { call.clone() } else { None },
                    call,
                    result,
                },
            };
        }
    }
    event
}

fn compact(tool: &mut ToolActivity) {
    tool.label = literal_tool_text(&tool.label, 256, false).unwrap_or_else(|| "tool".into());
    tool.summary = literal_tool_text(&tool.summary, 512, false).unwrap_or_default();
    tool.reference = tool.reference.as_ref().and_then(reference).or_else(|| {
        tool.items
            .iter()
            .find_map(|item| reference(&item.reference))
    });
    tool.items = Vec::new();
    if let Some(preview) = &mut tool.preview {
        preview.secondary = None;
        if let ToolPreviewPrimary::Command { command, .. } = &mut preview.primary {
            *command = first_line(command);
        }
        if matches!(preview.primary, ToolPreviewPrimary::Json { .. })
            || serde_json::to_vec(&preview).map_or(true, |bytes| bytes.len() > 8192)
        {
            tool.preview = None;
        }
    }
}

fn first_line(s: &str) -> String {
    literal_tool_text(s.lines().next().unwrap_or_default(), 2048, false).unwrap_or_default()
}

fn reference(value: &ToolReference) -> Option<ToolReference> {
    let path = match value {
        ToolReference::Path { path }
        | ToolReference::Lines { path, .. }
        | ToolReference::Diff {
            path: Some(path), ..
        } => path,
        ToolReference::Hunks(hunks) => hunks.iter().find_map(|h| h.path.as_ref())?,
        ToolReference::Command { command } => {
            return Some(ToolReference::Command {
                command: first_line(command),
            })
        }
        ToolReference::SearchResult { query, .. } => {
            return Some(ToolReference::SearchResult {
                query: first_line(query),
                matches: vec![],
            })
        }
        _ => return None,
    };
    Some(ToolReference::Path {
        path: literal_tool_path(path)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use e_runtime::{
        agent::{ActivityState, TimelineRecord},
        local_ipc::MAX_FRAME_BYTES,
        Binding,
    };

    #[test]
    fn output_larger_than_an_ipc_frame_stays_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let conversation = "c".repeat(32);
        let len = MAX_FRAME_BYTES + 1;
        let event = RuntimeEvent {
            binding: Binding {
                instance: 1,
                epoch: 1,
            },
            operation: None,
            kind: RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(
                TimelineRecord {
                    sequence: Some(1),
                    time_ms: None,
                    surface: None,
                    source_sequences: vec![],
                    fact: TimelineFact::ToolResult {
                        activity_id: "read".into(),
                        output: "x".repeat(len),
                        state: ActivityState::Success,
                        output_truncated: false,
                        execution_metrics: None,
                        starts_thinking: false,
                        mutation_diff: None,
                        mutation_hunks: vec![],
                    },
                },
            ))),
        };
        let event = publish(dir.path().to_owned(), conversation.clone(), event);
        let RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) =
            event.kind
        else {
            panic!()
        };
        assert!(serde_json::to_vec(&record).unwrap().len() < 2048);
        let TimelineFact::ToolSnapshot { snapshot, .. } = record.fact else {
            panic!()
        };
        assert!(
            matches!(snapshot.load(dir.path(), &conversation).unwrap().as_slice(), [TimelineFact::ToolResult { output, .. }] if output.len() == len && output.bytes().all(|b| b == b'x'))
        );
    }
}
