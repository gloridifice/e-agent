use std::path::Path;

use e_agent_acp::permission::{Acp, AcpCall, Handler};
use e_runtime::{
    agent::{ActivityState, InteractionEvent, TimelineFact, ToolCapability},
    ApprovalAction, ApprovalField, ApprovalKey, ApprovalReview, ApprovalScope, ToolOperation,
};
use serde_json::Value;

pub(super) const CONFLICT: &str = "conflicting Cursor tool evidence";

pub(super) fn permission(id: Value, selected: Option<&str>) -> Value {
    Acp::response(&id, selected)
}

pub(super) struct Review {
    pub tool_id: String,
    pub label: &'static str,
    pub capability: ToolCapability,
    pub fields: ApprovalReview,
    pub allow: String,
    pub deny: Option<String>,
    pub full_only: Option<&'static str>,
}

impl Review {
    pub fn supplement(&mut self, params: &Value, custom: bool) {
        if self.full_only.is_some() {
            return;
        }
        let tool = &params["toolCall"];
        let exact = tool["rawInput"]["cwd"]
            .as_str()
            .is_some_and(|cwd| Path::new(cwd).is_absolute())
            && tool["rawInput"]["command"].is_string()
            && tool["_meta"].is_null()
            && tool["name"].is_null()
            && params["_meta"].is_null()
            && !custom;
        let operation = Acp.operation(AcpCall {
            kind: tool["kind"].as_str(),
            command: tool["rawInput"]["command"]
                .as_str()
                .or_else(|| tool["title"].as_str().and_then(unquote)),
            mcp: Acp::mcp(tool),
            exact,
        });
        self.fields.automation = Some(operation.unwrap_or(ToolOperation::Native));
    }

    pub fn event(&self) -> InteractionEvent {
        InteractionEvent::Approval {
            id: self.fields.key.request_id.clone(),
            capability: self.capability.clone(),
            label: self.label.into(),
            reason: "Cursor requests one-time permission".into(),
            review: Some(self.fields.clone()),
        }
    }

    pub fn restrict_to_full(&mut self, key: ApprovalKey) -> ApprovalKey {
        self.label = "Cursor native tool";
        self.capability = ToolCapability::Generic;
        self.full_only = Some(CONFLICT);
        std::mem::replace(&mut self.fields, full_only_fields(key)).key
    }
}

fn full_only_fields(key: ApprovalKey) -> ApprovalReview {
    ApprovalReview {
        automation: Some(ToolOperation::CurrentRequestOnly),
        key,
        action: ApprovalAction::Permission,
        scope: ApprovalScope::Once,
        fields: vec![ApprovalField {
            label: "Native tool".into(),
            value: "Complete review details unavailable".into(),
        }],
        reason: None,
        policy_reason: None,
        child_task: None,
    }
}

pub(super) fn call_id(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 4096)
}

pub(super) fn observe(evidence: &mut e_agent_acp::tool::Evidence, tool: &Value) -> bool {
    let title = tool["title"].as_str().unwrap_or_default();
    let command = unquote(title);
    let path = title
        .strip_prefix("Read ")
        .or_else(|| title.strip_prefix("Delete "))
        .and_then(unquote);
    evidence.observe_with_operands(tool, command, path)
}

pub(super) fn review(
    key: ApprovalKey,
    params: &Value,
    conflict: bool,
) -> Result<Review, &'static str> {
    let tool = &params["toolCall"];
    let tool_id = call_id(&tool["toolCallId"]).ok_or("Cursor did not identify the tool")?;
    if tool_id.trim().is_empty()
        || tool_id.chars().any(char::is_control)
        || tool_id.starts_with("interaction_")
        || (!tool["status"].is_null() && tool["status"] != "pending")
    {
        return Err("the Cursor tool is not pending");
    }
    let (allow, deny) = Acp::choices(&params["options"])
        .filter(|(allow, deny)| {
            super::identity(allow) && deny.as_deref().is_none_or(super::identity)
        })
        .ok_or("Cursor did not offer an unambiguous one-time permission")?;
    // Cursor's AskQuestion fallback encodes each answer as an allow_once option.
    if deny.as_deref() == Some("__ask_question_skip__") {
        return Err("unsupported Cursor interaction");
    }
    let display = (!conflict)
        .then(|| details(key.clone(), tool))
        .flatten()
        .filter(|(label, _, fields)| fields.is_reviewable(label));
    let full_only = display.is_none().then_some(if conflict {
        CONFLICT
    } else {
        "Cursor did not provide complete review details"
    });
    let (label, capability, fields) = display.unwrap_or_else(|| {
        (
            "Cursor native tool",
            ToolCapability::Generic,
            full_only_fields(key),
        )
    });
    Ok(Review {
        tool_id: tool_id.to_owned(),
        label,
        capability,
        fields,
        allow,
        deny,
        full_only,
    })
}

fn details(
    key: ApprovalKey,
    tool: &Value,
) -> Option<(&'static str, ToolCapability, ApprovalReview)> {
    let title = tool["title"].as_str()?;
    let body = tool
        .get("content")
        .filter(|c| !c.is_null())
        .map(Value::as_array);
    let body: &[_] = match body {
        None => &[],
        Some(Some(body)) => body,
        _ => return None,
    };
    let field = |label: &str, value: &str| ApprovalField {
        label: label.into(),
        value: value.into(),
    };
    let reason = |body: &[Value]| match body {
        [] => Some(None),
        [entry] if entry["type"] == "content" && entry["content"]["type"] == "text" => {
            Some(Some(entry["content"]["text"].as_str()?.to_owned()))
        }
        _ => None,
    };
    let raw = tool.get("rawInput").filter(|v| !v.is_null());
    if !matches!(tool["kind"].as_str(), Some("read" | "edit" | "execute")) {
        let locations = match tool.get("locations") {
            None | Some(Value::Null) => &[][..],
            Some(list) => list.as_array()?.as_slice(),
        };
        let review = Acp::fallback(key, title, tool["kind"].as_str(), raw, locations, body)?;
        return Some(("Cursor native tool", ToolCapability::Generic, review));
    }
    if tool["kind"] != "execute"
        && raw.is_some_and(|input| !input.as_object().is_some_and(|o| o.is_empty()))
    {
        return None;
    }
    let (label, capability, action, fields, reason) = match tool["kind"].as_str()? {
        "execute" => {
            let command = unquote(title)?;
            let mut fields = vec![field("Command", command)];
            if let Some(input) = raw {
                for (key, value) in input.as_object()? {
                    match key.as_str() {
                        "command" if value.as_str()? == command => (),
                        "cwd" if std::path::Path::new(value.as_str()?).is_absolute() => {
                            fields.push(field("Working directory", value.as_str()?))
                        }
                        _ => return None,
                    }
                }
            }
            if fields.len() == 1 {
                fields.push(field(
                    "Working directory",
                    "Not provided (absolute cwd missing)",
                ));
            }
            (
                "Run command",
                ToolCapability::Command,
                ApprovalAction::Command,
                fields,
                reason(body)?,
            )
        }
        "read" => (
            "Read file",
            ToolCapability::Read,
            ApprovalAction::Permission,
            vec![field("Path", unquote(title.strip_prefix("Read ")?)?)],
            reason(body)?,
        ),
        "edit" => match body {
            [diff] if diff["type"] == "diff" => {
                let path = diff["path"].as_str().filter(|s| !s.trim().is_empty())?;
                if title.contains('`') {
                    let (_, quoted) = title.split_once('`')?;
                    if quoted.strip_suffix('`')? != path {
                        return None;
                    }
                }
                let old = match diff.get("oldText")? {
                    Value::Null => "(new file)",
                    value => value.as_str()?,
                };
                let new = diff["newText"].as_str()?;
                (
                    "Change file",
                    ToolCapability::Edit,
                    ApprovalAction::FileChange,
                    vec![
                        field("Path", path),
                        field("Before", old),
                        field("After", new),
                    ],
                    None,
                )
            }
            [] => (
                "Delete file",
                ToolCapability::Edit,
                ApprovalAction::FileChange,
                vec![field("Path", unquote(title.strip_prefix("Delete ")?)?)],
                None,
            ),
            _ => return None,
        },
        _ => return None,
    };
    if let Some(locations) = tool.get("locations").filter(|l| !l.is_null()) {
        let locations = locations.as_array()?;
        if !locations.is_empty() {
            let target = fields.iter().find(|field| field.label == "Path")?;
            if locations
                .iter()
                .any(|location| location["path"].as_str() != Some(&target.value))
            {
                return None;
            }
        }
    }
    let fields = ApprovalReview {
        automation: None,
        key,
        action,
        scope: ApprovalScope::Once,
        fields,
        reason,
        policy_reason: None,
        child_task: None,
    };
    Some((label, capability, fields))
}

pub(super) fn unquote(text: &str) -> Option<&str> {
    let inner = text.strip_prefix('`')?.strip_suffix('`')?;
    // Cursor embeds commands in a Markdown title. Do not consent to an ambiguous escape.
    (!inner.trim().is_empty() && !inner.contains('`')).then_some(inner)
}

pub(super) fn result(id: String, state: ActivityState, exit_code: Option<i64>) -> TimelineFact {
    e_runtime::tool_observation::ToolResult {
        exit_code,
        ..Default::default()
    }
    .project(id, state, false)
}
