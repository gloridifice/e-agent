//! Pi tool projection and Preview helpers.

use super::super::protocol::RpcRecord;
use e_runtime::{
    agent::{
        timeline::TimelineFact,
        tool::{ActivityState, ToolActivity},
    },
    tool_data::{literal_tool_path, LineSelection, MutationDiff, MutationHunk},
    tool_observation::{Shell, Targets, ToolCall, ToolResult},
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
        let mut output = super::retry::resumed(adapter);
        output.merge(preparation(&tool, ActivityState::Running));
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
    result_fact(
        message["toolCallId"].as_str().unwrap_or("pi-tool"),
        message["toolName"].as_str(),
        message,
        message["isError"].as_bool(),
    )
}
fn result_fact(id: &str, name: Option<&str>, result: &Value, error: Option<bool>) -> TimelineFact {
    let state = match error {
        Some(true) => ActivityState::Failure,
        Some(false) => ActivityState::Success,
        None => ActivityState::Running,
    };
    let details = &result["details"];
    ToolResult {
        output: result
            .get("content")
            .filter(|v| !v.is_null())
            .map(content_text),
        truncated: !details["truncation"].is_null(),
        diff: pi_edit_mutation_diff(name, result, state != ActivityState::Success),
        exit_code: details["exitCode"].as_i64().or_else(|| {
            name.filter(|name| name.eq_ignore_ascii_case("bash"))
                .and_then(|_| result["structuredContent"]["exit_code"].as_i64())
        }),
        duration_ms: details["durationMs"].as_u64(),
        ..Default::default()
    }
    .project(id.into(), state, false)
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
    let string = |keys: &[&str]| keys.iter().find_map(|key| arguments[*key].as_str());
    let kind = name.to_ascii_lowercase();
    let path = string(&["path", "file_path", "filePath"])
        .or_else(|| {
            matches!(kind.as_str(), "read" | "read_image" | "view_image")
                .then(|| string(&["image_path"]))
                .flatten()
        })
        .and_then(literal_tool_path);
    let mut targets = Targets::one(path.as_deref());
    let mut json = false;
    let call = match kind.as_str() {
        "read" | "read_image" | "view_image" | "write" => {
            targets.lines = arguments["offset"]
                .as_u64()
                .filter(|start| *start > 0)
                .map(|start| LineSelection {
                    start: start as usize,
                    end: arguments["limit"]
                        .as_u64()
                        .filter(|n| *n > 0)
                        .map(|n| start.saturating_add(n - 1) as usize),
                });
            if kind == "write" {
                ToolCall::Write(targets)
            } else {
                ToolCall::Read {
                    targets,
                    view: kind == "view_image",
                }
            }
        }
        "edit" => {
            let hunks = edit_mutation_hunks(&arguments, path.as_deref()).unwrap_or_default();
            json = hunks.is_empty() && path.is_none();
            ToolCall::Edit {
                targets,
                hunks,
                mode: Default::default(),
            }
        }
        "grep" | "find" => ToolCall::search(string(&["pattern", "query"]), path.as_deref()),
        "ls" => ToolCall::List { path },
        "bash" | "powershell" | "pwsh" | "sh" | "cmd" | "fish" | "zsh" | "nu" | "nushell"
        | "command" | "shell" => {
            let shell = if matches!(kind.as_str(), "command" | "shell") {
                string(&["shell"])
            } else {
                Some(name)
            };
            ToolCall::command(
                Shell::explicit(shell),
                string(&["command", "cmd"]),
                string(&["cwd"]),
            )
        }
        _ => {
            json = true;
            ToolCall::custom(Some("pi"), Some(name), None, None)
        }
    };
    let mut invocation = call.invoke(id, state);
    invocation.arguments = json.then(|| bounded_json(&arguments));
    invocation.project()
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
        Some("text_end" | "thinking_end") => return adapter.timeline(TimelineFact::AwaitingModel),
        Some("text_delta") => (delta.get("delta").and_then(Value::as_str).unwrap_or(""), ""),
        Some("thinking_delta") => ("", delta.get("delta").and_then(Value::as_str).unwrap_or("")),
        _ => return AdapterOutput::default(),
    };
    let chunk = TimelineFact::AssistantChunk {
        text: text.to_owned(),
        reasoning: reasoning.to_owned(),
        turn: Some(adapter.current_turn.max(1)),
        step: Some(0),
        usage: record.field("usage").and_then(token_usage),
    };
    if !adapter.retry.awaiting_output() || (text.trim().is_empty() && reasoning.trim().is_empty()) {
        return adapter.timeline(chunk);
    }
    let mut output = super::retry::resumed(adapter);
    output.merge(adapter.timeline(chunk));
    output
}

pub(super) fn tool_start(adapter: &mut PiAdapter, record: &RpcRecord) -> AdapterOutput {
    let id = record.string("toolCallId").unwrap_or("pi-tool");
    adapter.preparing_tools.retain(|_, tool| tool.id != id);
    let name = record.string("toolName").unwrap_or("tool");
    let args = record.field("args").cloned().unwrap_or(Value::Null);
    let mut output = super::retry::resumed(adapter);
    output.merge(adapter.timeline(TimelineFact::ToolCall(tool_activity(id, name, args))));
    output
}

pub(super) fn tool_end(adapter: &mut PiAdapter, record: &RpcRecord) -> AdapterOutput {
    let result = record.field("result").unwrap_or(&Value::Null);
    let id = record.string("toolCallId").unwrap_or("pi-tool");
    let error = record.bool("isError");
    if error.is_some() {
        adapter.pending_tool_result_messages.insert(id.into());
    }
    adapter.timeline(result_fact(id, record.string("toolName"), result, error))
}
