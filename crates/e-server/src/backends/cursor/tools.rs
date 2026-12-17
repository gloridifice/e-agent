use e_runtime::{
    agent::{ActivityState, TimelineFact, ToolCapability},
    ApprovalAction, ApprovalField, ApprovalKey, ApprovalReview, ApprovalScope,
};
use serde_json::{json, Value};

pub(super) fn permission(id: Value, selected: Option<&str>) -> Value {
    let outcome = selected.map_or_else(
        || json!({"outcome":"cancelled"}),
        |option| json!({"outcome":"selected", "optionId":option}),
    );
    json!({"jsonrpc":"2.0", "id":id, "result":{"outcome":outcome}})
}

pub(super) struct Review {
    pub tool_id: String,
    pub label: &'static str,
    pub capability: ToolCapability,
    pub fields: ApprovalReview,
    pub allow: String,
    pub deny: Option<String>,
}

pub(super) fn call_id(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 4096)
}

pub(super) fn review(key: ApprovalKey, params: &Value) -> Result<Review, &'static str> {
    let tool = &params["toolCall"];
    let tool_id = call_id(&tool["toolCallId"]).ok_or("Cursor did not identify the tool")?;
    if !tool["status"].is_null() && tool["status"] != "pending" {
        return Err("the Cursor tool is not pending");
    }
    let (label, capability, fields) =
        details(key, tool).ok_or("Cursor review is incomplete or contains conflicting evidence")?;
    if !fields.is_reviewable(label) {
        return Err("Cursor review exceeds the display limit or contains unsafe text");
    }
    let (allow, deny) = choices(&params["options"])
        .ok_or("Cursor did not offer an unambiguous one-time permission")?;
    Ok(Review {
        tool_id: tool_id.to_owned(),
        label,
        capability,
        fields,
        allow,
        deny,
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
        key,
        action,
        scope: ApprovalScope::Once,
        fields,
        reason,
        child_task: None,
    };
    Some((label, capability, fields))
}

fn choices(value: &Value) -> Option<(String, Option<String>)> {
    let mut ids = std::collections::HashSet::new();
    let mut allow = None;
    let mut deny = None;
    let options = value.as_array()?;
    if options.len() > 8 {
        return None;
    }
    for option in options {
        let id = option["optionId"].as_str().filter(|s| super::identity(s))?;
        if !ids.insert(id) {
            return None;
        }
        match option["kind"].as_str()? {
            "allow_once" if allow.is_none() => allow = Some(id.to_owned()),
            "reject_once" if deny.is_none() => deny = Some(id.to_owned()),
            "allow_always" | "reject_always" => (),
            _ => return None,
        }
    }
    Some((allow?, deny))
}

fn unquote(text: &str) -> Option<&str> {
    let inner = text.strip_prefix('`')?.strip_suffix('`')?;
    // Cursor embeds commands in a Markdown title. Do not consent to an ambiguous escape.
    (!inner.trim().is_empty() && !inner.contains('`')).then_some(inner)
}

pub(super) fn result(id: String, state: ActivityState) -> TimelineFact {
    e_runtime::tool_observation::ToolResult::default().project(id, state, false)
}
