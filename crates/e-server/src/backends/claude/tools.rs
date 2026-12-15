use std::path::{Path, PathBuf};

use e_runtime::{
    agent::{ActivityState, ToolActivity, ToolCapability, ToolReference},
    ApprovalAction, ApprovalField, ApprovalKey, ApprovalReview, ApprovalScope,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(super) fn fingerprint(value: &Value) -> Option<[u8; 32]> {
    Some(Sha256::digest(serde_json::to_vec(value).ok()?).into())
}

pub(super) fn activity(id: String, tool: &str, input: &Value) -> Option<ToolActivity> {
    let (capability, path) = match tool {
        "Read" => (ToolCapability::Read, text(input, "file_path")),
        "Edit" => (ToolCapability::Edit, text(input, "file_path")),
        "Write" => (ToolCapability::Create, text(input, "file_path")),
        "Glob" | "Grep" => (ToolCapability::Search, text(input, "path")),
        _ => return None,
    };
    let reference = path
        .filter(|path| path.len() <= 1024 && !path.chars().any(char::is_control))
        .map(|path| ToolReference::Path { path: path.into() });
    Some(ToolActivity {
        id,
        capability,
        label: tool.into(),
        summary: tool.into(),
        state: ActivityState::Running,
        reference,
        items: Vec::new(),
        preview: None,
    })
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

pub(super) fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}
