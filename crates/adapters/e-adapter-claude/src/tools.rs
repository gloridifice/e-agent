use std::path::{Path, PathBuf};

use e_runtime::{
    agent::{ActivityState, ToolActivity},
    tool_observation::{Shell, Targets, ToolCall},
    ApprovalAction, ApprovalField, ApprovalKey, ApprovalReview, ApprovalScope,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::transport::text;

pub(super) struct ToolInput {
    file: Option<PathBuf>,
    arguments: [u8; 32],
}

impl ToolInput {
    pub(super) fn capture(cwd: &Path, name: &str, input: &Value) -> Option<Self> {
        let (file, bytes) = if matches!(name, "Write" | "Edit") {
            let path = text(input, "file_path").and_then(|s| file_target(cwd, s));
            let arguments: std::collections::BTreeMap<_, _> = input
                .as_object()?
                .iter()
                .filter(|(key, _)| key.as_str() != "file_path")
                .collect();
            (path, serde_json::to_vec(&arguments).ok()?)
        } else {
            (None, serde_json::to_vec(input).ok()?)
        };
        Some(Self {
            file,
            arguments: Sha256::digest(bytes).into(),
        })
    }

    pub(super) fn verify(&self, cwd: &Path, name: &str, input: &Value) -> Result<(), &'static str> {
        let current =
            Self::capture(cwd, name, input).ok_or("Claude Code supplied invalid tool arguments")?;
        if matches!(name, "Write" | "Edit") && (self.file.is_none() || current.file.is_none()) {
            return Err("Claude Code supplied an invalid file path");
        }
        if self.file != current.file {
            return Err("Claude Code requested a different file path");
        }
        if self.arguments != current.arguments {
            return Err("Claude Code changed the tool arguments");
        }
        Ok(())
    }
}

fn file_target(cwd: &Path, file: &str) -> Option<PathBuf> {
    use std::path::Component;
    if file.is_empty() || file.len() > 4096 || file.contains(['\0', '\n', '\r']) {
        return None;
    }
    let key = e_agent_adapter::path::key(file);
    let path = Path::new(key.as_ref());
    if path.file_name().is_none() {
        return None;
    }
    if path.is_absolute() {
        Some(path.to_owned())
    } else if path.has_root() || matches!(path.components().next(), Some(Component::Prefix(_))) {
        None
    } else {
        Some(e_agent_adapter::path::native(cwd).join(path))
    }
}

pub(super) fn activity(id: String, tool: &str, input: &Value) -> Option<ToolActivity> {
    let path = |key| {
        text(input, key).filter(|path| path.len() <= 1024 && !path.chars().any(char::is_control))
    };
    let mut targets = Targets::one(path("file_path"));
    let call = match tool {
        "PowerShell" => ToolCall::command(Shell::PowerShell, text(input, "command"), None),
        "Bash" => ToolCall::command(Shell::Bash, text(input, "command"), None),
        "Read" => {
            targets.lines = input["offset"].as_u64().filter(|n| *n > 0).map(|start| {
                e_runtime::tool_data::LineSelection {
                    start: start as usize,
                    end: input["limit"]
                        .as_u64()
                        .filter(|n| *n > 0)
                        .map(|n| start.saturating_add(n - 1) as usize),
                }
            });
            ToolCall::Read {
                targets,
                view: false,
            }
        }
        "Write" => ToolCall::Write(targets),
        "Edit" => ToolCall::Edit {
            targets,
            mode: Default::default(),
            hunks: vec![],
        },
        "Glob" | "Grep" => ToolCall::search(text(input, "pattern"), path("path")),
        _ => match tool.strip_prefix("mcp__").and_then(|s| s.split_once("__")) {
            Some((server, name)) => ToolCall::custom(Some("mcp"), Some(name), Some(server), None),
            None => ToolCall::custom(None, Some(tool), None, None),
        },
    };
    Some(call.invoke(id, ActivityState::Running).project())
}

#[test]
fn tool_contract_preserves_typed_operands_without_private_bodies() {
    use e_runtime::tool_data::LineSelection;
    use serde_json::json;

    let mut read = Targets::one(Some("a.rs"));
    read.lines = Some(LineSelection {
        start: 4,
        end: Some(6),
    });
    for (name, input, expected) in [
        (
            "PowerShell",
            json!({"command":"Get-Location","description":"Show directory"}),
            ToolCall::command(Shell::PowerShell, Some("Get-Location"), None),
        ),
        (
            "Bash",
            json!({"command":"pwd"}),
            ToolCall::command(Shell::Bash, Some("pwd"), None),
        ),
        (
            "Read",
            json!({"file_path":"a.rs","offset":4,"limit":3}),
            ToolCall::Read {
                targets: read,
                view: false,
            },
        ),
        (
            "Edit",
            json!({"file_path":"a.rs","new_string":"private"}),
            ToolCall::Edit {
                targets: Targets::one(Some("a.rs")),
                mode: Default::default(),
                hunks: vec![],
            },
        ),
        (
            "Write",
            json!({"file_path":"a.rs","content":"private"}),
            ToolCall::Write(Targets::one(Some("a.rs"))),
        ),
        (
            "Grep",
            json!({"path":"src"}),
            ToolCall::search(None, Some("src")),
        ),
    ] {
        assert_eq!(
            activity("c1".into(), name, &input).unwrap(),
            expected.invoke("c1", ActivityState::Running).project()
        );
    }
}

pub(super) fn review(
    key: ApprovalKey,
    request: &Value,
    tool: &str,
) -> Result<ApprovalReview, &'static str> {
    let input = &request["input"];
    if !input.is_object() {
        return Err("Claude Code supplied invalid tool arguments");
    }
    if let Some(review) = file_review(key.clone(), input, tool) {
        return Ok(review);
    }
    let identity = match tool.strip_prefix("mcp__e-agent__") {
        Some(name) => field("Application tool", name),
        None => field("Tool", tool),
    };
    let review = ApprovalReview {
        automation: Some(e_runtime::ToolOperation::Native),
        key,
        action: ApprovalAction::Permission,
        scope: ApprovalScope::Once,
        fields: vec![identity, field("Arguments", &input.to_string())],
        reason: None,
        policy_reason: None,
        child_task: None,
    };
    if !review.is_reviewable(tool) {
        return Ok(e_agent_adapter::permission::full_only(
            review.key,
            review.action,
        ));
    }
    Ok(review)
}

fn file_review(key: ApprovalKey, input: &Value, tool: &str) -> Option<ApprovalReview> {
    let object = input.as_object()?;
    let file = text(input, "file_path")?;
    let mut fields = vec![field("File", file)];
    match tool {
        "Write" if object.len() == 2 => fields.push(field("New contents", text(input, "content")?)),
        "Edit" if object.len() == 3 + usize::from(object.contains_key("replace_all")) => {
            fields.push(field("Old text", text(input, "old_string")?));
            fields.push(field("New text", text(input, "new_string")?));
            let all = match input.get("replace_all") {
                Some(v) => v.as_bool()?,
                None => false,
            };
            fields.push(field(
                "Replace all occurrences",
                if all { "Yes" } else { "No" },
            ));
        }
        _ => return None,
    }
    let review = ApprovalReview {
        automation: e_agent_adapter::permission::Handler::operation(
            &super::permission::Handler,
            tool,
        ),
        key,
        action: ApprovalAction::FileChange,
        scope: ApprovalScope::Once,
        fields,
        reason: None,
        policy_reason: None,
        child_task: None,
    };
    review.is_reviewable(tool).then_some(review)
}

fn field(label: &str, value: &str) -> ApprovalField {
    ApprovalField {
        label: label.into(),
        value: value.into(),
    }
}
