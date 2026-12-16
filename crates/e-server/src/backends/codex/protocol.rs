use e_runtime::agent::{
    ActivityState, AgentStatus, AttachedSession, ContentBlock, MessageSource, ModelDescriptor,
    ModelReasoning, ModelSelection, ReasoningEffort, TimelineFact, ToolActivity, ToolCapability,
    ToolItem, ToolReference,
};
use e_runtime::tool_data::{literal_tool_path, literal_tool_text, ToolPreview, ToolPreviewPrimary};
use std::collections::HashSet;

use e_runtime::RuntimeError;
use serde::Deserialize;
use serde_json::Value;

use super::wire::fault;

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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Turn {
    pub id: String,
    pub status: TurnStatus,
    pub items: Vec<Value>,
    pub items_view: Option<String>,
    pub error: Option<TurnError>,
}

#[derive(Deserialize)]
pub(crate) struct TurnError {
    pub message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScopedTurn {
    pub thread_id: String,
    pub turn: Turn,
}

#[derive(Deserialize)]
pub(crate) struct TurnReply {
    pub turn: Turn,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScopedItem {
    pub thread_id: String,
    pub turn_id: String,
    pub item: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Delta {
    pub thread_id: String,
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
        "agentMessage" => {
            let text = item.get("text")?.as_str()?.to_owned();
            Some(TimelineFact::AssistantMessage {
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

fn tool_kind(kind: &str) -> Option<(ToolCapability, &'static str)> {
    Some(match kind {
        "commandExecution" => (ToolCapability::Command, "Command execution"),
        "fileChange" => (ToolCapability::Edit, "File changes"),
        "imageView" => (ToolCapability::View, "View image"),
        "imageGeneration" => (ToolCapability::Create, "Generate image"),
        "mcpToolCall" => (ToolCapability::Generic, "MCP tool call"),
        "dynamicToolCall" => (ToolCapability::Generic, "Dynamic tool call"),
        "collabAgentToolCall" => (
            ToolCapability::Custom {
                namespace: "codex".into(),
                name: "collaboration".into(),
            },
            "Native collaboration tool",
        ),
        "webSearch" => (ToolCapability::Search, "Web search"),
        _ => return None,
    })
}

pub(crate) fn tool_call(
    item: &Value,
    id: String,
    previous: Option<&ToolActivity>,
) -> Option<ToolActivity> {
    let kind = item.get("type")?.as_str()?;
    let (capability, label) = tool_kind(kind)?;
    let previous = previous.filter(|previous| previous.label == label);
    let string = |key| item.get(key).and_then(Value::as_str);
    let mut reference = None;
    let mut items = Vec::new();
    let primary = match kind {
        "commandExecution" => string("command")
            .and_then(|command| literal_tool_text(command, 8192, true))
            .map(|command| {
                reference = Some(ToolReference::Command {
                    command: command.clone(),
                });
                ToolPreviewPrimary::Command {
                    command,
                    metrics: Default::default(),
                }
            }),
        "fileChange" => {
            let changes = item.get("changes").and_then(Value::as_array);
            const MAX_TARGETS: usize = 16;
            let mut omitted = changes.is_some_and(|changes| changes.len() > MAX_TARGETS);
            if let Some(old) = previous {
                items.clone_from(&old.items);
                omitted |= matches!(
                    old.preview.as_ref().map(|preview| &preview.primary),
                    Some(ToolPreviewPrimary::Locations { omitted: true, .. })
                );
            }
            for change in changes.into_iter().flatten().take(MAX_TARGETS) {
                let Some(path) = change["path"].as_str().and_then(literal_tool_path) else {
                    continue;
                };
                let diff = change["diff"].as_str().and_then(|diff| {
                    // Incomplete patches are not rendered as if they were complete.
                    (diff.len() <= 2048)
                        .then(|| literal_tool_text(diff, 2048, true))
                        .flatten()
                });
                if let Some(old) = items.iter_mut().find(|old| old.label == path) {
                    if let Some(diff) = diff {
                        old.reference = ToolReference::Diff {
                            path: Some(path),
                            diff,
                        };
                    }
                    continue;
                }
                if items.len() == MAX_TARGETS {
                    omitted = true;
                    break;
                }
                items.push(ToolItem {
                    id: format!("change:{}", items.len()),
                    label: path.clone(),
                    reference: diff.map_or_else(
                        || ToolReference::Path { path: path.clone() },
                        |diff| ToolReference::Diff {
                            path: Some(path.clone()),
                            diff,
                        },
                    ),
                });
            }
            (!items.is_empty()).then(|| ToolPreviewPrimary::Locations {
                paths: items.iter().map(|item| item.label.clone()).collect(),
                omitted,
            })
        }
        "imageView" | "imageGeneration" => string(if kind == "imageView" {
            "path"
        } else {
            "savedPath"
        })
        .and_then(literal_tool_path)
        .map(|path| {
            reference = Some(ToolReference::Path { path: path.clone() });
            ToolPreviewPrimary::Location { path, lines: None }
        }),
        "webSearch" => {
            let action = item
                .get("action")
                .filter(|action| action["type"] == "search");
            string("query")
                .or_else(|| action.and_then(|action| action["query"].as_str()))
                .or_else(|| {
                    action.and_then(|action| action["queries"].as_array()?.first()?.as_str())
                })
                .and_then(|query| literal_tool_text(query, 4096, false))
                .map(|query| ToolPreviewPrimary::Search { query, path: None })
        }
        _ => {
            let (old_tool, old_server) = match previous.and_then(|tool| tool.preview.as_ref()) {
                Some(ToolPreview {
                    primary: ToolPreviewPrimary::Named { tool, server },
                    ..
                }) => (Some(tool), server.clone()),
                _ => (None, None),
            };
            let ident = |key| string(key).and_then(|name| literal_tool_text(name, 256, false));
            let server = match kind {
                "mcpToolCall" => ident("server"),
                "dynamicToolCall" => ident("namespace"),
                _ => None,
            }
            .or(old_server);
            ident("tool")
                .or_else(|| old_tool.cloned())
                .map(|tool| ToolPreviewPrimary::Named { tool, server })
        }
    };
    let preview = primary.map(|primary| ToolPreview {
        name: label.into(),
        primary,
        secondary: None,
    });
    let mut activity = ToolActivity {
        id,
        capability,
        label: label.into(),
        summary: String::new(),
        state: ActivityState::Running,
        reference,
        items,
        preview,
    };
    if let Some(previous) = previous {
        if activity.preview.is_none() {
            activity.preview.clone_from(&previous.preview);
            activity.reference.clone_from(&previous.reference);
            activity.items.clone_from(&previous.items);
        }
    }
    activity.summary = activity
        .preview
        .as_ref()
        .and_then(|preview| preview.primary.activity_operand())
        .unwrap_or_default();
    Some(activity)
}

pub(crate) fn tool_result(
    item: &Value,
    activity_id: String,
    tail: &str,
    streaming_truncated: bool,
) -> Option<TimelineFact> {
    tool_kind(item.get("type")?.as_str()?)?;
    let state = match item.get("status").and_then(Value::as_str) {
        Some("completed")
            if item
                .get("exitCode")
                .and_then(Value::as_i64)
                .is_some_and(|code| code != 0) =>
        {
            ActivityState::Failure
        }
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
    let output = item
        .get("aggregatedOutput")
        .and_then(Value::as_str)
        .unwrap_or(tail);
    let (output, truncated) = text_tail(output, 32 * 1024);
    Some(TimelineFact::ToolResult {
        activity_id,
        output: output.to_owned(),
        state,
        output_truncated: truncated || streaming_truncated,
        execution_metrics: None,
        starts_thinking: false,
        mutation_diff: None,
        mutation_hunks: Vec::new(),
    })
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}

pub(crate) fn text_tail(text: &str, max_bytes: usize) -> (&str, bool) {
    let start = text.len().saturating_sub(max_bytes);
    (&text[text.ceil_char_boundary(start)..], start != 0)
}
