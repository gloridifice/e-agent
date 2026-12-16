use e_runtime::{
    agent::{ActivityState, TimelineFact, ToolActivity, ToolCapability},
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

pub(super) fn review(key: ApprovalKey, params: &Value) -> Option<Review> {
    let tool = &params["toolCall"];
    call_id(&tool["toolCallId"])?;
    if tool["status"].as_str().is_some_and(|s| s != "pending") {
        return None;
    }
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
    let (label, capability, action, fields, reason) = match tool["kind"].as_str()? {
        "execute" => (
            "Run command",
            ToolCapability::Command,
            ApprovalAction::Command,
            vec![field("Command", unquote(title)?)],
            reason(body)?,
        ),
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
    let fields = ApprovalReview {
        key,
        action,
        scope: ApprovalScope::Once,
        fields,
        reason,
        child_task: None,
    };
    if !fields.is_reviewable(label) {
        return None;
    }
    let mut ids = std::collections::HashSet::new();
    let mut allow = None;
    let mut deny = None;
    let options = params["options"].as_array()?;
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
    Some(Review {
        label,
        capability,
        fields,
        allow: allow?,
        deny,
    })
}

fn unquote(text: &str) -> Option<&str> {
    let inner = text.strip_prefix('`')?.strip_suffix('`')?;
    // Cursor embeds commands in a Markdown title. Do not consent to an ambiguous escape.
    (!inner.trim().is_empty() && !inner.contains('`')).then_some(inner)
}

pub(super) fn activity(id: String, kind: Option<&str>, state: ActivityState) -> ToolActivity {
    let (label, capability) = match kind {
        Some("execute") => ("Command", ToolCapability::Command),
        Some("read") => ("Read", ToolCapability::Read),
        Some("edit" | "delete" | "move") => ("File change", ToolCapability::Edit),
        Some("search") => ("Search", ToolCapability::Search),
        Some("fetch") => ("Fetch", ToolCapability::Generic),
        _ => ("Cursor tool", ToolCapability::Generic),
    };
    ToolActivity {
        id,
        capability,
        label: label.into(),
        summary: String::new(),
        state,
        reference: None,
        items: Vec::new(),
        preview: None,
    }
}

pub(super) fn result(id: String, state: ActivityState) -> TimelineFact {
    TimelineFact::ToolResult {
        activity_id: id,
        output: String::new(),
        state,
        output_truncated: false,
        execution_metrics: None,
        starts_thinking: false,
        mutation_diff: None,
        mutation_hunks: Vec::new(),
    }
}
