use super::*;
use e_runtime::{
    agent::{ToolItem, ToolReference},
    tool_data::MutationHunk,
    tool_observation::Targets,
};

pub(super) const PREVIEW_BYTES: usize = 256 * 1024;

// DSH 0.2.2-rc.5 announces built-ins as generic ACP calls. These names are
// display evidence only, never permission or execution evidence.
pub(super) fn generic(update: &Value) -> Option<ToolCall> {
    if update["kind"] != "other" || !update["name"].is_null() || !update["_meta"].is_null() {
        return None;
    }
    let title = update["title"].as_str()?;
    let raw = &update["rawInput"];
    let field = |key: &str| raw[key].as_str().filter(|s| !s.trim().is_empty());
    let targets = || Some(Targets::one(Some(field("file_path")?)));
    Some(match title {
        "read" | "read_image" | "view_image" => ToolCall::Read {
            targets: targets()?,
            view: title == "view_image",
        },
        "write" => ToolCall::Write(targets()?),
        "edit" => {
            let targets = targets()?;
            let mut hunks = Vec::new();
            if let (Some(old), Some(new)) = (raw["old_string"].as_str(), raw["new_string"].as_str())
            {
                if old.len() + new.len() <= PREVIEW_BYTES {
                    hunks.push(MutationHunk {
                        path: targets.paths().next().map(str::to_owned),
                        old: Some(old.into()),
                        new: Some(new.into()),
                        anchor_line: None,
                    });
                }
            }
            ToolCall::Edit {
                targets,
                mode: Default::default(),
                hunks,
            }
        }
        "glob" | "grep" => ToolCall::search(Some(field("pattern")?), field("path")),
        "pwsh" => ToolCall::command(Shell::Pwsh, Some(field("command")?), None),
        "todo_write" => {
            let todos = raw["todos"].as_array()?;
            let done = todos
                .iter()
                .filter(|item| item["status"] == "completed")
                .count();
            ToolCall::custom(
                None,
                Some(&format!("{done}/{}", todos.len())),
                None,
                Some(title),
            )
        }
        _ => return e_agent_acp::tool::qualified_mcp(title),
    })
}

pub(super) fn initial(invocation: &ToolInvocation, update: &Value) -> TimelineFact {
    let mut activity = invocation.clone().project();
    let raw = &update["rawInput"];
    match &invocation.call {
        ToolCall::Write(targets) => {
            if let (Some(path), Some(body)) = (targets.paths().next(), raw["content"].as_str()) {
                if body.len() <= PREVIEW_BYTES {
                    activity.reference = Some(ToolReference::Lines {
                        path: path.into(),
                        start: 1,
                        lines: body.split('\n').map(str::to_owned).collect(),
                    });
                }
            }
        }
        ToolCall::Search { .. } => {
            if let Some(title @ ("glob" | "grep")) = update["title"].as_str() {
                activity.label = title.into();
            }
        }
        ToolCall::Custom {
            server: Some(server),
            name: Some(name),
            ..
        } if server == "e-agent" && name == "resolve_model_alias" => {
            if let Some(letter) = raw["letter"]
                .as_str()
                .filter(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_lowercase())
            {
                activity.items.push(ToolItem {
                    id: "letter".into(),
                    label: "letter".into(),
                    reference: ToolReference::PlainText {
                        text: letter.into(),
                    },
                });
            }
        }
        ToolCall::Custom {
            fallback: Some(label),
            name: Some(_),
            ..
        } if label == "todo_write" => {
            if let Some(items) = raw["todos"].as_array() {
                let mut text = String::new();
                for item in items {
                    if let (Some(status), Some(content)) =
                        (item["status"].as_str(), item["content"].as_str())
                    {
                        if text.len() + status.len() + content.len() + 4 > PREVIEW_BYTES {
                            text.push('…');
                            break;
                        }
                        text.push_str(&format!("[{status}] {content}\n"));
                    }
                }
                if !text.is_empty() {
                    activity.items.push(ToolItem {
                        id: "todos".into(),
                        label: "todos".into(),
                        reference: ToolReference::PlainText { text },
                    });
                }
            }
        }
        _ => {}
    }
    TimelineFact::ToolCall(activity)
}
