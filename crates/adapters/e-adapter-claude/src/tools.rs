use std::path::{Path, PathBuf};

use e_runtime::{
    agent::{ActivityState, ToolActivity},
    tool_observation::{Targets, ToolCall},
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
    let path = dunce::simplified(Path::new(file));
    if path.components().any(|part| part == Component::ParentDir) || path.file_name().is_none() {
        return None;
    }
    if path.is_absolute() {
        Some(path.to_owned())
    } else if path.has_root() || matches!(path.components().next(), Some(Component::Prefix(_))) {
        None
    } else {
        Some(dunce::simplified(cwd).join(path))
    }
}

pub(super) fn activity(id: String, tool: &str, input: &Value) -> Option<ToolActivity> {
    let path = |key| {
        text(input, key).filter(|path| path.len() <= 1024 && !path.chars().any(char::is_control))
    };
    let mut targets = Targets::one(path("file_path"));
    let call = match tool {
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
        _ => ToolCall::custom(
            Some("mcp"),
            Some(tool.strip_prefix("mcp__e-agent__")?),
            Some("e-agent"),
            None,
        ),
    };
    Some(call.invoke(id, ActivityState::Running).project())
}

#[test]
fn tool_contract_preserves_eligible_file_evidence_without_private_bodies() {
    use e_runtime::tool_data::LineSelection;
    use serde_json::json;

    let mut read = Targets::one(Some("a.rs"));
    read.lines = Some(LineSelection {
        start: 4,
        end: Some(6),
    });
    for (name, input, expected) in [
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

pub(super) async fn review(
    cwd: &Path,
    key: ApprovalKey,
    request: &Value,
    tool: &str,
) -> Result<ApprovalReview, &'static str> {
    let review = one_time_review(key, request, tool)
        .ok_or("Claude Code did not provide a complete supported one-time tool review")?;
    if matches!(tool, "Write" | "Edit") {
        let file = text(&request["input"], "file_path")
            .and_then(|s| file_target(cwd, s))
            .ok_or("Claude Code supplied an invalid file path")?;
        if !in_workspace(cwd, &file, tool == "Write").await {
            return Err("Claude Code file destination could not be verified inside the workspace");
        }
    }
    Ok(review)
}

fn one_time_review(key: ApprovalKey, request: &Value, tool: &str) -> Option<ApprovalReview> {
    // Only the native normal one-shot tool check can become an e review.
    if !(request.get("decision_reason_type").is_none()
        || matches!(
            text(request, "decision_reason_type"),
            Some("mode" | "permissionPromptTool")
        ))
        || request.get("blocked_path").is_some()
        || request.get("classifier_approvable").is_some()
        || request.get("mcp_server").is_some()
    {
        return None;
    }
    let input = request.get("input")?;
    let object = input.as_object()?;
    if let Some(name) = tool.strip_prefix("mcp__e-agent__") {
        let review = ApprovalReview {
            automation: None,
            key,
            action: ApprovalAction::Permission,
            scope: ApprovalScope::Once,
            fields: vec![
                field("Application tool", name),
                field("Arguments", &input.to_string()),
            ],
            reason: None,
            policy_reason: None,
            child_task: None,
        };
        return review.is_reviewable(tool).then_some(review);
    }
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

async fn in_workspace(cwd: &Path, file: &Path, create_dirs: bool) -> bool {
    let root = dunce::simplified(cwd);
    if !file.starts_with(root) || file == root {
        return false;
    }
    // Only Write can create a missing directory tree. Never climb past an existing link or error.
    for (depth, path) in file.ancestors().enumerate() {
        match tokio::fs::symlink_metadata(path).await {
            Ok(metadata) => {
                if (depth == 0 && !metadata.is_file()) || (depth > 0 && !metadata.is_dir()) {
                    return false;
                }
                return tokio::fs::canonicalize(path)
                    .await
                    .is_ok_and(|target| target.starts_with(cwd));
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::NotFound
                    && path != root
                    && (depth == 0 || create_dirs) => {}
            Err(_) => return false,
        }
    }
    false
}

fn field(label: &str, value: &str) -> ApprovalField {
    ApprovalField {
        label: label.into(),
        value: value.into(),
    }
}
