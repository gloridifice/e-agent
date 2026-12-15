//! Pi tool projection and Preview helpers.

use super::super::protocol::RpcRecord;
use e_runtime::{
    agent::{
        timeline::TimelineFact,
        tool::{ActivityState, ToolActivity, ToolCapability, ToolReference},
    },
    tool_data::{
        LineSelection, MutationDiff, MutationHunk, ToolMetrics, ToolPreview, ToolPreviewPrimary,
    },
};
use serde_json::Value;

use super::{
    content::{content_text, token_usage},
    AdapterOutput, PiAdapter,
};

const GENERIC_JSON_CHARS: usize = 2_000;

pub(super) struct PreparingTool {
    id: String,
    name: String,
    received_chars: u64,
    last_update: std::time::Instant,
}

fn preparation(tool: &PreparingTool, state: ActivityState) -> AdapterOutput {
    AdapterOutput::event(e_runtime::AgentEvent::Timeline(
        e_runtime::agent::TimelineEvent::Append(e_runtime::agent::timeline::TimelineRecord {
            sequence: None,
            time_ms: None,
            surface: None,
            source_sequences: Vec::new(),
            fact: TimelineFact::ToolPreparation {
                id: tool.id.clone(),
                name: tool.name.clone(),
                received_chars: tool.received_chars,
                state,
            },
        }),
    ))
}

pub(super) fn finish_preparations(adapter: &mut PiAdapter, state: ActivityState) -> AdapterOutput {
    let mut output = AdapterOutput::default();
    for (_, tool) in adapter.preparing_tools.drain() {
        output.merge(preparation(&tool, state));
    }
    output
}

fn tool_preparation(adapter: &mut PiAdapter, delta: &Value, kind: &str) -> AdapterOutput {
    let Some(index) = delta.get("contentIndex").and_then(Value::as_u64) else {
        return AdapterOutput::default();
    };
    let now = std::time::Instant::now();
    if kind == "toolcall_start" {
        let partial = delta
            .get("partial")
            .and_then(|partial| partial.get("content"))
            .and_then(Value::as_array)
            .and_then(|content| {
                usize::try_from(index)
                    .ok()
                    .and_then(|index| content.get(index))
            });
        let id = delta
            .get("id")
            .or_else(|| partial.and_then(|call| call.get("id")))
            .and_then(Value::as_str);
        let name = delta
            .get("toolName")
            .or_else(|| partial.and_then(|call| call.get("name")))
            .and_then(Value::as_str);
        let (Some(id), Some(name)) = (id, name) else {
            return AdapterOutput::default();
        };
        if adapter.preparing_tools.len() >= 128 {
            return AdapterOutput::default();
        }
        let tool = PreparingTool {
            id: id.into(),
            name: name.into(),
            received_chars: 0,
            last_update: now,
        };
        let output = preparation(&tool, ActivityState::Running);
        adapter.preparing_tools.insert(index, tool);
        return output;
    }
    let Some(tool) = adapter.preparing_tools.get_mut(&index) else {
        return AdapterOutput::default();
    };
    if kind == "toolcall_delta" {
        tool.received_chars = tool.received_chars.saturating_add(
            delta
                .get("delta")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .count() as u64,
        );
        if now.duration_since(tool.last_update) < std::time::Duration::from_millis(100) {
            return AdapterOutput::default();
        }
    }
    tool.last_update = now;
    preparation(tool, ActivityState::Running)
}

pub(super) fn tool_result_fact(message: &Value) -> TimelineFact {
    let is_error = message
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    TimelineFact::ToolResult {
        activity_id: message
            .get("toolCallId")
            .and_then(Value::as_str)
            .unwrap_or("pi-tool")
            .to_owned(),
        output: content_text(message.get("content").unwrap_or(&Value::Null)),
        state: if is_error {
            ActivityState::Failure
        } else {
            ActivityState::Success
        },
        output_truncated: message
            .get("details")
            .and_then(|details| details.get("truncation"))
            .is_some_and(|value| !value.is_null()),
        execution_metrics: None,
        starts_thinking: false,
        mutation_diff: pi_edit_mutation_diff(
            message.get("toolName").and_then(Value::as_str),
            message,
            is_error,
        ),
        mutation_hunks: Vec::new(),
    }
}
pub(super) fn pi_edit_mutation_diff(
    tool_name: Option<&str>,
    result: &Value,
    is_error: bool,
) -> Option<MutationDiff> {
    if is_error || !tool_name.is_some_and(|name| name.eq_ignore_ascii_case("edit")) {
        return None;
    }
    result
        .get("details")
        .and_then(|details| details.get("patch"))
        .and_then(Value::as_str)
        .filter(|patch| !patch.is_empty())
        .map(|patch| MutationDiff {
            path: None,
            source: patch.to_owned(),
        })
}
pub(super) fn tool_activity(id: &str, name: &str, arguments: Value) -> ToolActivity {
    tool_activity_with_state(id, name, arguments, ActivityState::Running)
}

pub(super) fn tool_activity_with_state(
    id: &str,
    name: &str,
    arguments: Value,
    state: ActivityState,
) -> ToolActivity {
    let mut capability = match name.to_ascii_lowercase().as_str() {
        "read" | "read_image" => ToolCapability::Read,
        "view_image" => ToolCapability::View,
        "edit" => ToolCapability::Edit,
        "write" => ToolCapability::Create,
        "grep" | "find" | "ls" => ToolCapability::Search,
        "bash" | "powershell" | "command" | "shell" | "sh" | "pwsh" => ToolCapability::Command,
        _ => ToolCapability::Custom {
            namespace: "pi".into(),
            name: name.into(),
        },
    };
    let string = |keys: &[&str]| {
        keys.iter().find_map(|key| {
            arguments
                .get(*key)
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
    };
    let path = match capability {
        ToolCapability::Read | ToolCapability::View => {
            string(&["path", "file_path", "filePath", "image_path"])
        }
        _ => string(&["path", "file_path", "filePath"]),
    };
    let command = string(&["command", "cmd"]);
    let query = string(&["pattern", "query"]);
    let skill_name = path
        .as_deref()
        .filter(|path| {
            capability == ToolCapability::Read
                && path.rsplit(['/', '\\']).next() == Some("SKILL.md")
        })
        .map(|path| {
            path.rsplit(['/', '\\'])
                .nth(1)
                .filter(|part| !part.is_empty() && *part != "." && *part != "..")
                .unwrap_or_default()
                .to_owned()
        });
    if skill_name.is_some() {
        capability = ToolCapability::SkillRead;
    }
    let summary = skill_name
        .or_else(|| command.clone())
        .or_else(|| path.clone())
        .or_else(|| query.clone())
        .unwrap_or_else(|| bounded_json(&arguments).0);
    let reference = match capability {
        ToolCapability::Read
        | ToolCapability::View
        | ToolCapability::SkillRead
        | ToolCapability::Create => path.clone().map(|path| ToolReference::Path { path }),
        ToolCapability::Edit => edit_mutation_hunks(&arguments, path.as_deref())
            .map(ToolReference::Hunks)
            .or_else(|| path.clone().map(|path| ToolReference::Path { path })),
        ToolCapability::Command => command
            .clone()
            .map(|command| ToolReference::Command { command }),
        ToolCapability::Search => Some(ToolReference::SearchResult {
            query: query.clone().unwrap_or_default(),
            matches: Vec::new(),
        }),
        _ => None,
    };
    let preview = match capability {
        ToolCapability::Read
        | ToolCapability::View
        | ToolCapability::SkillRead
        | ToolCapability::Create => path.map(|path| ToolPreview {
            name: name.into(),
            primary: ToolPreviewPrimary::Location {
                path,
                lines: arguments
                    .get("offset")
                    .and_then(Value::as_u64)
                    .map(|start| LineSelection {
                        start: start as usize,
                        end: arguments
                            .get("limit")
                            .and_then(Value::as_u64)
                            .map(|limit| start.saturating_add(limit).saturating_sub(1) as usize),
                    }),
            },
            secondary: None,
        }),
        ToolCapability::Command => command.map(|command| ToolPreview {
            name: name.into(),
            primary: ToolPreviewPrimary::Command {
                command,
                metrics: ToolMetrics::default(),
            },
            secondary: None,
        }),
        ToolCapability::Search => Some(ToolPreview {
            name: name.into(),
            primary: ToolPreviewPrimary::Search {
                query: query.unwrap_or_default(),
                path,
            },
            secondary: None,
        }),
        ToolCapability::Edit if reference.is_some() => None,
        ToolCapability::Edit
        | ToolCapability::Insert
        | ToolCapability::Replace
        | ToolCapability::Generic
        | ToolCapability::Custom { .. } => {
            let (source, truncated) = bounded_json(&arguments);
            Some(ToolPreview {
                name: name.into(),
                primary: ToolPreviewPrimary::Json { source, truncated },
                secondary: None,
            })
        }
    };
    ToolActivity {
        id: id.into(),
        capability,
        label: name.into(),
        summary,
        state,
        reference,
        items: Vec::new(),
        preview,
    }
}
pub(super) fn edit_mutation_hunks(
    arguments: &Value,
    path: Option<&str>,
) -> Option<Vec<MutationHunk>> {
    let replacements = if let Some(edits) = arguments.get("edits").and_then(Value::as_array) {
        if edits.is_empty() {
            return None;
        }
        edits
            .iter()
            .map(|edit| {
                Some((
                    edit.get("oldText")?.as_str()?,
                    edit.get("newText")?.as_str()?,
                ))
            })
            .collect::<Option<Vec<_>>>()?
    } else {
        vec![(
            arguments.get("oldText")?.as_str()?,
            arguments.get("newText")?.as_str()?,
        )]
    };
    Some(
        replacements
            .into_iter()
            .map(|(old, new)| MutationHunk {
                path: path.map(str::to_owned),
                old: Some(old.to_owned()),
                new: Some(new.to_owned()),
                anchor_line: None,
            })
            .collect(),
    )
}
pub(super) fn bounded_json(value: &Value) -> (String, bool) {
    let source = serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".into());
    let mut chars = source.chars();
    let bounded = chars.by_ref().take(GENERIC_JSON_CHARS).collect::<String>();
    let truncated = chars.next().is_some();
    (bounded, truncated)
}

pub(super) fn message_update(adapter: &mut PiAdapter, record: &RpcRecord) -> AdapterOutput {
    let Some(delta) = record.field("assistantMessageEvent") else {
        return AdapterOutput::default();
    };
    let kind = delta.get("type").and_then(Value::as_str);
    if let Some(kind @ ("toolcall_start" | "toolcall_delta" | "toolcall_end")) = kind {
        return tool_preparation(adapter, delta, kind);
    }
    let (text, reasoning) = match kind {
        Some("text_delta") => (delta.get("delta").and_then(Value::as_str).unwrap_or(""), ""),
        Some("thinking_delta") => ("", delta.get("delta").and_then(Value::as_str).unwrap_or("")),
        _ => return AdapterOutput::default(),
    };
    adapter.timeline(TimelineFact::AssistantChunk {
        text: text.to_owned(),
        reasoning: reasoning.to_owned(),
        turn: Some(adapter.current_turn.max(1)),
        step: Some(0),
        usage: record.field("usage").map(token_usage),
    })
}

pub(super) fn tool_start(adapter: &mut PiAdapter, record: &RpcRecord) -> AdapterOutput {
    let id = record.string("toolCallId").unwrap_or("pi-tool");
    adapter.preparing_tools.retain(|_, tool| tool.id != id);
    let name = record.string("toolName").unwrap_or("tool");
    let args = record.field("args").cloned().unwrap_or(Value::Null);
    adapter.timeline(TimelineFact::ToolCall(tool_activity(id, name, args)))
}

pub(super) fn tool_end(adapter: &mut PiAdapter, record: &RpcRecord) -> AdapterOutput {
    let result = record.field("result").cloned().unwrap_or(Value::Null);
    let is_error = record.bool("isError").unwrap_or(false);
    let activity_id = record.string("toolCallId").unwrap_or("pi-tool").to_owned();
    adapter
        .pending_tool_result_messages
        .insert(activity_id.clone());
    adapter.timeline(TimelineFact::ToolResult {
        activity_id,
        output: content_text(result.get("content").unwrap_or(&Value::Null)),
        state: if is_error {
            ActivityState::Failure
        } else {
            ActivityState::Success
        },
        output_truncated: result
            .get("details")
            .and_then(|details| details.get("truncation"))
            .is_some_and(|value| !value.is_null()),
        execution_metrics: None,
        starts_thinking: false,
        mutation_diff: pi_edit_mutation_diff(record.string("toolName"), &result, is_error),
        mutation_hunks: Vec::new(),
    })
}
