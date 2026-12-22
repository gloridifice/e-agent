use std::path::{Path, PathBuf};

use e_runtime::{
    agent::{ActivityState, ToolActivity},
    tool_observation::{Targets, ToolCall},
    ApprovalAction, ApprovalField, ApprovalKey, ApprovalReview, ApprovalScope,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::transport::text;

pub(super) fn fingerprint(value: &Value) -> Option<[u8; 32]> {
    Some(Sha256::digest(serde_json::to_vec(value).ok()?).into())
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

    for (name, input, expected) in [
        (
            "Read",
            json!({"file_path":"a.rs","offset":4,"limit":3}),
            ToolCall::Read {
                targets: Targets {
                    lines: Some(LineSelection {
                        start: 4,
                        end: Some(6),
                    }),
                    ..Targets::one(Some("a.rs"))
                },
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
) -> Option<ApprovalReview> {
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
            child_task: None,
        };
        return review.is_reviewable(tool).then_some(review);
    }
    let file = text(input, "file_path")?;
    if file.is_empty() || file.contains(['\n', '\r']) || file.len() > 4096 {
        return None;
    }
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
        child_task: None,
    };
    if !review.is_reviewable(tool) {
        return None;
    }
    in_workspace(cwd, Path::new(file)).await.then_some(review)
}

// Refuse external files and symlink/reparse destinations rather than turning
// a one-shot review into permission for an uninspected target.
async fn in_workspace(cwd: &Path, file: &Path) -> bool {
    if !file.is_absolute()
        || file
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let is_safe = |path: PathBuf| path.starts_with(cwd) && path != cwd;
    match tokio::fs::symlink_metadata(file).await {
        Ok(metadata) if metadata.is_file() => {
            tokio::fs::canonicalize(file).await.is_ok_and(is_safe)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let (Some(parent), Some(name)) = (file.parent(), file.file_name()) else {
                return false;
            };
            tokio::fs::canonicalize(parent)
                .await
                .is_ok_and(|parent| is_safe(parent.join(name)))
        }
        _ => false,
    }
}

fn field(label: &str, value: &str) -> ApprovalField {
    ApprovalField {
        label: label.into(),
        value: value.into(),
    }
}
