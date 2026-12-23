use std::collections::{HashMap, HashSet};

use e_runtime::{
    agent::{InteractionEvent, Question, QuestionOption, ToolCapability},
    ApprovalAction, ApprovalDecision, ApprovalField, ApprovalKey, ApprovalReview, ApprovalScope,
    QuestionAnswer, RuntimeError,
    RuntimeErrorKind::Rejected,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::wire::{Id, Wire};

pub(crate) struct Pending {
    pub wire_id: Id,
    pub local_id: String,
    pub item_id: String,
    pub kind: Kind,
    pub answered: bool,
    pub full_only: bool,
}

pub(crate) enum Kind {
    Approval(Option<Value>),
    Questions(Vec<NativeQuestion>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NativeQuestion {
    id: String,
    header: String,
    question: String,
    options: Option<Vec<NativeOption>>,
    #[serde(default)]
    is_other: bool,
    #[serde(default)]
    is_secret: bool,
}

#[derive(Deserialize)]
struct NativeOption {
    label: String,
    description: String,
}

pub(crate) fn one_time_callback(
    method: &str,
    params: &Value,
    local_id: &str,
    key: ApprovalKey,
    local_environment: bool,
) -> Option<(Kind, InteractionEvent)> {
    let supplied = |name| params.get(name).is_some_and(|v: &Value| !v.is_null());
    if supplied("environmentId") && (!local_environment || params["environmentId"] != "local") {
        return None;
    }
    let (action, capability, label, allowed_extras): (_, _, _, &[_]) = match method {
        "item/commandExecution/requestApproval" => {
            let kind = optional_text(params, "kind")?.unwrap_or("command");
            if !super::protocol::valid_id(kind)
                || optional_text(params, "approvalId")?
                    .is_some_and(|id| !super::protocol::valid_id(id))
                || optional_text(params, "cwd")?
                    .is_some_and(|cwd| !std::path::Path::new(cwd).is_absolute())
                || optional_text(params, "command")?.is_some_and(|line| line.trim().is_empty())
                || supplied("commandActions") && !params["commandActions"].is_array()
                || supplied("proposedExecpolicyAmendment")
                    && !params["proposedExecpolicyAmendment"]
                        .as_array()?
                        .iter()
                        .all(Value::is_string)
                || supplied("proposedNetworkPolicyAmendments")
                    && !params["proposedNetworkPolicyAmendments"].is_array()
            {
                return None;
            }
            // Unknown operation kinds qualify only with Codex's explicit one-time choice.
            if supplied("availableDecisions") {
                if params["availableDecisions"]
                    .as_array()?
                    .iter()
                    .filter(|v| v.as_str() == Some("accept"))
                    .count()
                    != 1
                {
                    return None;
                }
            } else if kind != "command" {
                return None;
            }
            (
                ApprovalAction::Command,
                ToolCapability::Command,
                "Codex one-time execution request",
                &[
                    "command",
                    "environmentId",
                    "cwd",
                    "kind",
                    "approvalId",
                    "commandActions",
                    "availableDecisions",
                    "additionalPermissions",
                    "proposedExecpolicyAmendment",
                    "proposedNetworkPolicyAmendments",
                ],
            )
        }
        "item/fileChange/requestApproval" if !supplied("grantRoot") => (
            ApprovalAction::FileChange,
            ToolCapability::Edit,
            "Codex one-time file request",
            &[],
        ),
        _ => return None,
    };
    if params.as_object()?.iter().any(|(name, value)| {
        !value.is_null()
            && !matches!(
                name.as_str(),
                "threadId" | "turnId" | "itemId" | "startedAtMs" | "reason"
            )
            && !allowed_extras.contains(&name.as_str())
    }) {
        return None;
    }
    if params
        .get("startedAtMs")
        .is_some_and(|v| !v.is_null() && !v.is_u64())
    {
        return None;
    }
    // Opaque callbacks are never offered for a controller to approve blindly.
    // The existing broker accepts this evidence only at Full, or sends a denial.
    let mut fields = Vec::new();
    let mut bytes = 0;
    for name in ["reason", "command", "cwd"] {
        if let Some(text) = optional_text(params, name)? {
            bytes += text.len();
            if bytes > 64 * 1024 {
                return None;
            }
            fields.push(field(name, text));
        }
    }
    if supplied("additionalPermissions") {
        // Accept the current command, never the proposed rule or a grant for
        // later commands. Unknown permission overlays are not qualified.
        permission_fields(&params["additionalPermissions"], &mut fields)?;
    }
    let mut review = ApprovalReview {
        automation: Some(e_runtime::ToolOperation::CurrentRequestOnly),
        key,
        action,
        scope: ApprovalScope::Once,
        fields,
        reason: None,
        policy_reason: None,
        child_task: None,
    };
    if !review.fields.is_empty() && !review.is_reviewable(label) {
        return None;
    }
    review.fields = vec![field(
        "Request",
        "One-time native request; detailed review unavailable",
    )];
    Some((
        Kind::Approval(None),
        InteractionEvent::Approval {
            id: local_id.into(),
            capability,
            label: label.into(),
            reason: String::new(),
            review: Some(review),
        },
    ))
}

pub(crate) fn present(
    method: &str,
    params: &Value,
    local_id: &str,
    thread: &str,
    key: ApprovalKey,
    file_fields: Option<&[ApprovalField]>,
    local_environment: bool,
) -> Option<(Kind, InteractionEvent)> {
    match method {
        "item/commandExecution/requestApproval"
        | "item/fileChange/requestApproval"
        | "item/permissions/requestApproval" => {
            let reason = optional_text(params, "reason")?.map(str::to_owned);
            let present = |field: &str| params.get(field).is_some_and(|value| !value.is_null());
            if (present("environmentId")
                && (!local_environment || params["environmentId"] != "local"))
                || params.as_object()?.iter().any(|(name, value)| {
                    !value.is_null()
                        && !matches!(
                            name.as_str(),
                            "threadId" | "turnId" | "itemId" | "startedAtMs" | "reason"
                        )
                        && !match method {
                            "item/commandExecution/requestApproval" => matches!(
                                name.as_str(),
                                "command"
                                    | "environmentId"
                                    | "cwd"
                                    | "kind"
                                    | "commandActions"
                                    | "approvalId"
                                    | "availableDecisions"
                                    | "proposedExecpolicyAmendment"
                                    | "proposedNetworkPolicyAmendments"
                            ),
                            "item/permissions/requestApproval" => {
                                matches!(name.as_str(), "permissions" | "cwd" | "environmentId")
                            }
                            _ => false,
                        }
                })
            {
                return None;
            }
            let mut grant = None;
            use super::permission::CodexRequest;
            use e_agent_adapter::permission::Handler;
            let (request, action, capability, scope, label, fields) = match method {
                "item/commandExecution/requestApproval" => {
                    let command = params.get("command")?.as_str()?;
                    let cwd = optional_text(params, "cwd")?;
                    if optional_text(params, "kind")?.unwrap_or("command") != "command"
                        || optional_text(params, "approvalId")?
                            .is_some_and(|id| !super::protocol::valid_id(id))
                        || (present("proposedExecpolicyAmendment")
                            && !params["proposedExecpolicyAmendment"]
                                .as_array()?
                                .iter()
                                .all(Value::is_string))
                        || (present("proposedNetworkPolicyAmendments")
                            && !params["proposedNetworkPolicyAmendments"]
                                .as_array()?
                                .is_empty())
                        || (present("availableDecisions")
                            && params
                                .get("availableDecisions")?
                                .as_array()?
                                .iter()
                                .filter(|v| v.as_str() == Some("accept"))
                                .count()
                                != 1)
                        || command.trim().is_empty()
                        || cwd.is_some_and(|dir| !std::path::Path::new(dir).is_absolute())
                    {
                        return None;
                    }
                    (
                        CodexRequest::Command { line: command, cwd },
                        ApprovalAction::Command,
                        ToolCapability::Command,
                        ApprovalScope::Once,
                        "Codex command execution",
                        vec![
                            field("Command line", command),
                            field(
                                "Working directory",
                                cwd.unwrap_or("Not provided (absolute cwd missing)"),
                            ),
                        ],
                    )
                }
                "item/fileChange/requestApproval" => {
                    if present("grantRoot") {
                        return None;
                    }
                    (
                        CodexRequest::Patch,
                        ApprovalAction::FileChange,
                        ToolCapability::Edit,
                        ApprovalScope::Once,
                        "Codex patch",
                        file_fields?.to_vec(),
                    )
                }
                _ => {
                    let cwd = params.get("cwd")?.as_str()?;
                    if !std::path::Path::new(cwd).is_absolute() {
                        return None;
                    }
                    let permissions = params.get("permissions")?;
                    let mut fields = vec![field("Working directory", cwd)];
                    permission_fields(permissions, &mut fields)?;
                    grant = Some(permissions.clone());
                    (
                        CodexRequest::TurnGrant,
                        ApprovalAction::Permission,
                        ToolCapability::Generic,
                        ApprovalScope::Turn,
                        "Codex additional permissions",
                        fields,
                    )
                }
            };
            let review = ApprovalReview {
                automation: super::permission::Handler.operation(request),
                key,
                action,
                scope,
                fields,
                reason,
                policy_reason: None,
                child_task: None,
            };
            review.is_reviewable(label).then(|| {
                (
                    Kind::Approval(grant),
                    InteractionEvent::Approval {
                        id: local_id.into(),
                        capability,
                        label: label.into(),
                        reason: String::new(),
                        review: Some(review),
                    },
                )
            })
        }
        "item/tool/requestUserInput" => {
            let questions: Vec<NativeQuestion> =
                serde_json::from_value(params.get("questions")?.clone()).ok()?;
            let mut ids = HashSet::new();
            if questions.is_empty()
                || questions.len() > 16
                || questions.iter().any(|q| {
                    let mut labels = HashSet::new();
                    q.is_secret
                        || !ids.insert(&q.id)
                        || q.id.is_empty()
                        || q.id.len() > 128
                        || q.header.len() > 1024
                        || q.question.len() > 4096
                        || q.options.as_ref().is_some_and(|options| {
                            options.is_empty()
                                || options.len() > 16
                                || options.iter().any(|o| {
                                    !labels.insert(&o.label)
                                        || o.label.is_empty()
                                        || o.label.len() > 512
                                        || o.description.len() > 2048
                                })
                        })
                })
            {
                return None;
            }
            // The shared UI offers custom text for choices. Validate 'isOther'
            // on submission; never coerce unsupported custom text into a choice.
            let semantic = questions
                .iter()
                .map(|q| Question {
                    id: q.id.clone(),
                    header: Some(q.header.clone()),
                    question: q.question.clone(),
                    options: q.options.as_ref().map(|opts| {
                        opts.iter()
                            .map(|o| QuestionOption {
                                label: o.label.clone(),
                                description: Some(o.description.clone()),
                            })
                            .collect()
                    }),
                    multi_select: false,
                })
                .collect();
            Some((
                Kind::Questions(questions),
                InteractionEvent::Question {
                    request_id: local_id.into(),
                    session_id: thread.into(),
                    questions: semantic,
                },
            ))
        }
        _ => None,
    }
}

fn field(label: &str, value: &str) -> ApprovalField {
    ApprovalField {
        label: label.into(),
        value: value.into(),
    }
}

fn optional_text<'a>(value: &'a Value, name: &str) -> Option<Option<&'a str>> {
    match value.get(name) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(text)) => Some(Some(text)),
        _ => None,
    }
}

pub(crate) fn file_fields(item: &Value) -> Option<Vec<ApprovalField>> {
    if item.get("type")?.as_str()? != "fileChange" {
        return None;
    }
    let changes = item.get("changes")?.as_array()?;
    if changes.is_empty() || changes.len() > 128 {
        return None;
    }
    let mut fields = Vec::new();
    let mut bytes = 0;
    for change in changes {
        let path = change.get("path")?.as_str()?;
        let kind = change.get("kind")?;
        let operation = match kind.get("type")?.as_str()? {
            "add" => "Add file",
            "delete" => "Delete file",
            "update" => "Update file",
            _ => return None,
        };
        let diff = change.get("diff")?.as_str()?;
        let to = optional_text(kind, "move_path")?;
        if path.trim().is_empty()
            || (diff.is_empty() && to.is_none())
            || to.is_some_and(|dest| {
                dest.trim().is_empty() || dest == path || kind["type"] != "update"
            })
        {
            return None;
        }
        bytes += path.len() + diff.len() + to.map_or(0, str::len);
        if bytes > 64 * 1024 {
            return None;
        }
        fields.push(field(operation, path));
        if let Some(to) = to {
            fields.push(field("Move to", to));
        }
        if !diff.is_empty() {
            fields.push(field("Diff", diff));
        }
    }
    Some(fields)
}

fn permission_fields(permissions: &Value, fields: &mut Vec<ApprovalField>) -> Option<()> {
    let mut grants_access = false;
    for (key, value) in permissions.as_object()? {
        if value.is_null() {
            continue;
        }
        match key.as_str() {
            "network" if value.as_object()?.len() == 1 && value.get("enabled")?.as_bool()? => {
                grants_access = true;
                fields.push(field("Network", "Enable network access"))
            }
            "fileSystem" => {
                for (key, value) in value.as_object()? {
                    if value.is_null() {
                        continue;
                    }
                    match key.as_str() {
                        "read" | "write" => {
                            let label = if key == "read" {
                                "Read path"
                            } else {
                                "Write path"
                            };
                            for path in value.as_array()? {
                                let path = path.as_str()?;
                                if !std::path::Path::new(path).is_absolute() || fields.len() >= 128
                                {
                                    return None;
                                }
                                grants_access = true;
                                fields.push(field(label, path));
                            }
                        }
                        "entries" => {
                            for entry in value.as_array()? {
                                if fields.len() >= 128 || entry.as_object()?.len() != 2 {
                                    return None;
                                }
                                let access = match entry.get("access")?.as_str()? {
                                    "read" => "Read",
                                    "write" => "Write",
                                    "deny" => "Deny",
                                    _ => return None,
                                };
                                grants_access |= entry["access"] != "deny";
                                let (kind, path) = describe_path(entry.get("path")?)?;
                                fields.push(field(&format!("{access} {kind}"), &path));
                            }
                        }
                        "globScanMaxDepth" => fields.push(field(
                            "Glob scan depth",
                            &value.as_u64().filter(|d| *d != 0)?.to_string(),
                        )),
                        _ => return None,
                    }
                }
            }
            _ => return None,
        }
    }
    grants_access.then_some(())
}

fn describe_path(path: &Value) -> Option<(&'static str, String)> {
    if path.as_object()?.len() != 2 {
        return None;
    }
    match path.get("type")?.as_str()? {
        "path" => {
            let path = path.get("path")?.as_str()?;
            std::path::Path::new(path)
                .is_absolute()
                .then(|| ("path", path.into()))
        }
        "glob_pattern" => {
            let glob = path.get("pattern")?.as_str()?;
            (!glob.trim().is_empty()).then(|| ("glob", glob.into()))
        }
        "special" => {
            let value = path.get("value")?;
            let keys = value.as_object()?.len();
            let label = match value.get("kind")?.as_str()? {
                "root" if keys == 1 => "Filesystem root",
                "minimal" if keys == 1 => "Native minimal roots",
                "tmpdir" if keys == 1 => "Native temp directory",
                "slash_tmp" if keys == 1 => "/tmp",
                "project_roots" if keys == 1 || (keys == 2 && value.get("subpath").is_some()) => {
                    "Project roots"
                }
                _ => return None,
            };
            let target = match optional_text(value, "subpath")? {
                Some(subpath) => format!("{label} (subpath: {subpath})"),
                None => label.into(),
            };
            Some(("special path", target))
        }
        _ => None,
    }
}

pub(crate) fn approval_response(grant: &Option<Value>, decision: ApprovalDecision) -> Value {
    let allow = decision == ApprovalDecision::Approve;
    match grant {
        Some(permissions) => {
            json!({"permissions": if allow { permissions.clone() } else { json!({}) }, "scope":"turn"})
        }
        None => json!({"decision":if allow {"accept"} else {"decline"}}),
    }
}

pub(crate) fn refusal_result(method: &str) -> Option<Value> {
    Some(match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            json!({"decision":"decline"})
        }
        "item/permissions/requestApproval" => json!({"permissions":{},"scope":"turn"}),
        "item/tool/requestUserInput" => json!({"answers":{}}),
        "item/tool/call" => {
            json!({"contentItems":[{"type":"inputText","text":"Host tool is not registered for this binding"}],"success":false})
        }
        _ => return None,
    })
}

pub(crate) async fn decline(wire: &mut Wire, id: Id, method: &str) -> Result<(), RuntimeError> {
    match refusal_result(method) {
        Some(result) => wire.reply(id, result).await,
        None => wire.refuse(id).await,
    }
}

pub(crate) fn answers(
    questions: &[NativeQuestion],
    responses: Vec<QuestionAnswer>,
) -> Result<Value, RuntimeError> {
    let invalid = || {
        RuntimeError::new(
            Rejected,
            "Answer each Codex question once with a listed choice or permitted text",
        )
    };
    if responses.len() != questions.len() {
        return Err(invalid());
    }
    let mut answers = HashMap::new();
    for mut response in responses {
        let q = questions
            .iter()
            .find(|q| q.id == response.id)
            .ok_or_else(invalid)?;
        let value = match (response.selected.len(), response.custom.take(), &q.options) {
            (0, Some(text), _)
                if text.len() <= 8192
                    && !text.is_empty()
                    && (q.is_other || q.options.is_none()) =>
            {
                text
            }
            (1, None, Some(options))
                if options.iter().any(|opt| opt.label == response.selected[0]) =>
            {
                response.selected.pop().ok_or_else(invalid)?
            }
            _ => return Err(invalid()),
        };
        if answers
            .insert(response.id, json!({"answers":[value]}))
            .is_some()
        {
            return Err(invalid());
        }
    }
    Ok(json!({"answers":answers}))
}
