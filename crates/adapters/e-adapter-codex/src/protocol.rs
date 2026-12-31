use e_runtime::agent::{
    ActivityState, AgentStatus, AttachedSession, ContentBlock, MessageSource, ModelDescriptor,
    ModelReasoning, ModelSelection, ReasoningEffort, TimelineFact,
};
use e_runtime::tool_observation::{Shell, Targets, ToolCall, ToolInvocation, ToolResult};
use std::collections::HashSet;

use e_runtime::RuntimeError;
use serde::Deserialize;
use serde_json::Value;

pub(crate) fn uncertain(message: &'static str) -> RuntimeError {
    RuntimeError::new(e_runtime::RuntimeErrorKind::Uncertain, message)
}

pub(crate) fn fault(message: &'static str) -> RuntimeError {
    RuntimeError::new(e_runtime::RuntimeErrorKind::Transport, message)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page<T> {
    pub data: Vec<T>,
    pub next_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Model {
    pub model: String,
    display_name: String,
    description: String,
    pub hidden: bool,
    default_reasoning_effort: String,
    supported_reasoning_efforts: Vec<Effort>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Effort {
    reasoning_effort: String,
    description: String,
}

impl Model {
    pub(crate) fn descriptor(self) -> Result<ModelDescriptor, RuntimeError> {
        if !valid_id(&self.model) || self.supported_reasoning_efforts.len() > 32 {
            return Err(fault("Codex returned invalid model metadata"));
        }
        let mut seen = HashSet::new();
        let mut efforts = Vec::new();
        for effort in self.supported_reasoning_efforts {
            if !valid_id(&effort.reasoning_effort) || !seen.insert(effort.reasoning_effort.clone())
            {
                return Err(fault("Codex returned ambiguous reasoning effort metadata"));
            }
            efforts.push(ReasoningEffort {
                id: effort.reasoning_effort.clone(),
                name: effort.reasoning_effort,
                description: display_text(&effort.description, 256),
            });
        }
        let default_effort = seen
            .contains(&self.default_reasoning_effort)
            .then_some(self.default_reasoning_effort);
        Ok(ModelDescriptor {
            name: label(&self.display_name, &self.model),
            id: self.model,
            description: display_text(&self.description, 512),
            context_window: None,
            reasoning: (!efforts.is_empty()).then_some(ModelReasoning {
                efforts,
                default_effort,
            }),
        })
    }
}

pub(crate) fn label(name: &str, id: &str) -> String {
    display_text(name, 256).unwrap_or_else(|| id.to_owned())
}

fn display_text(text: &str, limit: usize) -> Option<String> {
    let text = &text[..text.floor_char_boundary(limit.min(text.len()))];
    let text: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ThreadReply {
    pub thread: Thread,
    pub model: String,
    pub model_provider: String,
    pub reasoning_effort: Option<String>,
    pub cwd: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Thread {
    pub id: String,
    pub name: Option<String>,
    pub preview: String,
    pub cwd: String,
    pub status: ThreadStatus,
    pub created_at: u64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum ThreadStatus {
    Idle,
    Active,
    NotLoaded,
    SystemError,
}

impl ThreadReply {
    pub(crate) fn current(&self) -> ModelSelection {
        ModelSelection {
            provider: self.model_provider.clone(),
            model: self.model.clone(),
            reasoning_effort: self.reasoning_effort.clone(),
        }
    }

    pub(crate) fn attached(&self, max_frame: usize) -> AttachedSession {
        AttachedSession {
            protocol_version: None,
            max_frame_bytes: Some(max_frame),
            id: self.thread.id.clone(),
            status: AgentStatus::Idle,
            provider: Some(self.model_provider.clone()),
            model: Some(self.model.clone()),
            mode: None,
            title: self.thread.name.clone(),
            workspace: Some(self.cwd.clone()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum TurnStatus {
    InProgress,
    Completed,
    Interrupted,
    Failed,
}

impl TurnStatus {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::InProgress => "in progress",
            Self::Completed => "completed",
            Self::Interrupted => "interrupted",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Turn {
    pub id: String,
    pub status: TurnStatus,
    pub items: Vec<Value>,
    pub items_view: Option<String>,
    pub error: Option<TurnError>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct TurnError {
    pub message: String,
}

#[derive(Deserialize)]
pub(crate) struct TurnReply {
    pub turn: Turn,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Delta {
    pub turn_id: String,
    pub item_id: String,
    pub delta: String,
}

pub(crate) fn item_fact(item: &Value, turn: Option<u64>, step: u64) -> Option<TimelineFact> {
    match item.get("type")?.as_str()? {
        "userMessage" => {
            let content: Vec<_> = item
                .get("content")?
                .as_array()?
                .iter()
                .filter_map(|part| {
                    Some(match part.get("type")?.as_str()? {
                        "text" => ContentBlock::Text(part.get("text")?.as_str()?.to_owned()),
                        "image" | "localImage" => ContentBlock::Image {
                            label: "Codex image".into(),
                        },
                        _ => return None,
                    })
                })
                .collect();
            let text = content
                .iter()
                .filter_map(|part| match part {
                    ContentBlock::Text(value) => Some(value.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            Some(TimelineFact::UserMessage {
                text,
                source_kind: Some("user".into()),
                content,
                source: MessageSource::default(),
            })
        }
        // Only live turns carry public summaries. History export must not include reasoning.
        "reasoning" if turn.is_some() => {
            let reasoning = item["summary"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .filter(|part| !part.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
            if reasoning.is_empty() {
                return None;
            }
            Some(TimelineFact::AssistantMessage {
                saved_sequence: None,
                content: Vec::new(),
                text: String::new(),
                reasoning,
                turn,
                step: Some(step),
                usage: None,
            })
        }
        "agentMessage" => {
            let text = item.get("text")?.as_str()?.to_owned();
            Some(TimelineFact::AssistantMessage {
                saved_sequence: None,
                content: vec![ContentBlock::Text(text.clone())],
                text,
                reasoning: String::new(),
                turn,
                step: Some(step),
                usage: None,
            })
        }
        _ => None,
    }
}

pub(crate) fn discard_image_result(item: &mut Value) {
    let Some(fields) = item.as_object_mut() else {
        return;
    };
    if fields.get("type").and_then(Value::as_str) == Some("imageGeneration") {
        fields.remove("result");
    }
}

#[test]
fn tool_contract_unwraps_only_complete_codex_shell_invocations() {
    use serde_json::json;

    for (raw, shell, script) in [
        (
            r#""C:\\Program Files\\PowerShell\\7\\pwsh.exe" -Command "Get-Content 'C:\\my files\\a.txt'""#,
            "pwsh",
            r"Get-Content 'C:\my files\a.txt'",
        ),
        (
            "PowerShell.EXE -NoProfile -Command 'try { [Console]::OutputEncoding=[System.Text.Encoding]::UTF8 } catch {}\nGet-Date'",
            "powershell",
            "Get-Date",
        ),
        ("/bin/bash -lc 'echo \"$HOME\"\ngit status'", "bash", "echo \"$HOME\"\ngit status"),
        ("/bin/zsh -lc 'pwd'", "zsh", "pwd"),
        ("sh -c 'bash -c whoami'", "sh", "bash -c whoami"),
        (r#"cmd.exe /c "dir /b""#, "cmd", "dir /b"),
    ] {
        let item = json!({"type":"commandExecution","command":raw});
        let start = tool_call(&item, "c1".into(), None).unwrap();
        let end = tool_call(&json!({"type":"commandExecution"}), "c1".into(), Some(&start)).unwrap();
        let expected = ToolCall::command(Shell::explicit(Some(shell)), Some(script), None);
        assert_eq!(start.call, expected, "{raw}");
        assert_eq!(end.call, expected, "{raw}");
    }

    for raw in [
        "git status",
        "echo pwsh -Command whoami",
        "other -c 'echo ok'",
        "pwsh -File script.ps1",
        "bash -c 'echo ok' 'unfinished",
        "cmd /c ''",
        "bash -lc 'echo ok' && pwd",
        "bash -lc 'echo ok'&&pwd",
        "bash -c pwd # trailing comment",
        "pwsh -Command 'unterminated",
        "bash -c 'echo $1' name extra",
    ] {
        let item = json!({"type":"commandExecution","command":raw});
        assert_eq!(
            tool_call(&item, "c1".into(), None).unwrap().call,
            ToolCall::command(Shell::Unknown, Some(raw), None),
            "{raw}"
        );
    }
}

#[test]
fn tool_contract_preserves_sparse_commands_and_distinguishes_named_mcp() {
    use serde_json::json;
    for shell in [None, Some("pwsh"), Some("powershell"), Some("elvish")] {
        let start = tool_call(
            &json!({"type":"commandExecution","shell":shell}),
            "c1".into(),
            None,
        )
        .unwrap();
        let completed = json!({"type":"commandExecution","command":"echo example","status":"completed","exitCode":7});
        let call = tool_call(&completed, "c1".into(), Some(&start)).unwrap();
        assert_eq!(
            call.call,
            ToolCall::command(Shell::explicit(shell), Some("echo example"), None)
        );
        assert!(matches!(
            tool_result(&completed, "c1".into(), "", false),
            Some(TimelineFact::ToolResult {
                state: ActivityState::Failure,
                ..
            })
        ));
    }
    let mcp = tool_call(
        &json!({"type":"mcpToolCall","server":"remote","tool":"read"}),
        "c1".into(),
        None,
    )
    .unwrap();
    assert!(
        matches!(mcp.call, ToolCall::Custom { server: Some(server), .. } if server == "remote")
    );
    for (item, expected) in [
        (
            json!({"type":"fileChange","changes":[{"path":"a.rs"}]}),
            ToolCall::Edit {
                targets: Targets::one(Some("a.rs")),
                mode: Default::default(),
                hunks: vec![],
            },
        ),
        (
            json!({"type":"imageView","path":"a.png"}),
            ToolCall::Read {
                targets: Targets::one(Some("a.png")),
                view: true,
            },
        ),
        (
            json!({"type":"webSearch","query":"needle"}),
            ToolCall::search(Some("needle"), None),
        ),
    ] {
        assert_eq!(tool_call(&item, "c1".into(), None).unwrap().call, expected);
    }
}

pub(crate) fn tool_call(
    item: &Value,
    id: String,
    previous: Option<&ToolInvocation>,
) -> Option<ToolInvocation> {
    let kind = item["type"].as_str()?;
    let string = |key: &str| item[key].as_str();
    let call = match kind {
        "commandExecution" => super::command::call(
            Shell::explicit(string("shell")),
            string("command"),
            string("cwd"),
        ),
        "fileChange" => {
            let mut targets = Targets::default();
            if let Some(changes) = item["changes"].as_array() {
                targets.omitted = changes.len() > 16;
                for change in changes.iter().take(16) {
                    if let Some(path) = change["path"].as_str() {
                        targets.add(path, change["diff"].as_str(), 16);
                        if change["kind"]["type"] == "update" {
                            if let Some(to) = change["kind"]["move_path"].as_str() {
                                targets.move_to(path, to, 16);
                            }
                        }
                    }
                }
            }
            ToolCall::Edit {
                targets,
                mode: Default::default(),
                hunks: vec![],
            }
        }
        "imageGeneration" => ToolCall::Write(Targets::one(string("savedPath"))),
        "imageView" => ToolCall::Read {
            targets: Targets::one(string("path")),
            view: true,
        },
        "webSearch" => {
            let action = item.get("action").filter(|a| a["type"] == "search");
            let query = string("query")
                .or_else(|| action?["query"].as_str())
                .or_else(|| action?["queries"].as_array()?.first()?.as_str());
            ToolCall::search(query, None)
        }
        "mcpToolCall" => ToolCall::custom(
            None,
            string("tool"),
            string("server"),
            Some("MCP tool call"),
        ),
        "dynamicToolCall" => ToolCall::custom(
            None,
            string("tool"),
            string("namespace"),
            Some("Dynamic tool call"),
        ),
        "collabAgentToolCall" => ToolCall::custom(
            Some("codex"),
            Some("collaboration"),
            None,
            Some("Native collaboration tool"),
        ),
        _ => return None,
    };
    Some(
        call.enriched(previous.map(|p| &p.call), 16)
            .invoke(id, ActivityState::Running),
    )
}

pub(crate) fn tool_item(kind: &str) -> bool {
    matches!(
        kind,
        "commandExecution"
            | "fileChange"
            | "imageGeneration"
            | "imageView"
            | "webSearch"
            | "mcpToolCall"
            | "dynamicToolCall"
            | "collabAgentToolCall"
    )
}

pub(crate) fn tool_result(
    item: &Value,
    activity_id: String,
    tail: &str,
    streaming_truncated: bool,
) -> Option<TimelineFact> {
    if !tool_item(item["type"].as_str()?) {
        return None;
    }
    let state = match item.get("status").and_then(Value::as_str) {
        Some("completed") => ActivityState::Success,
        None if matches!(
            item.get("type").and_then(Value::as_str),
            Some("webSearch" | "imageView")
        ) =>
        {
            ActivityState::Success
        }
        Some("failed" | "declined") => ActivityState::Failure,
        Some("interrupted" | "cancelled") => ActivityState::Cancelled,
        _ => return None,
    };
    // An explicitly empty aggregate may withhold the streamed text.
    let aggregate = item["aggregatedOutput"].as_str();
    let withheld = aggregate == Some("") && !tail.is_empty();
    let raw = aggregate.or_else(|| (!tail.is_empty()).then_some(tail));
    let (output, truncated) = text_tail(raw.unwrap_or_default(), 32 * 1024);
    Some(
        ToolResult {
            output: raw.map(|_| output.to_owned()),
            truncated: truncated || streaming_truncated || withheld,
            exit_code: item["exitCode"].as_i64(),
            duration_ms: item["durationMs"].as_u64(),
            ..Default::default()
        }
        .project(activity_id, state, false),
    )
}

#[test]
fn tool_contract_explicit_empty_aggregate_does_not_republish_streamed_text() {
    let item =
        serde_json::json!({"type":"commandExecution","status":"completed","aggregatedOutput":""});
    let result = tool_result(&item, "cmd".into(), "private", false);
    assert!(
        matches!(result, Some(TimelineFact::ToolResult { output, output_truncated: true, .. }) if output.is_empty())
    );
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}

pub(crate) fn text_tail(text: &str, max_bytes: usize) -> (&str, bool) {
    let start = text.len().saturating_sub(max_bytes);
    (&text[text.ceil_char_boundary(start)..], start != 0)
}
