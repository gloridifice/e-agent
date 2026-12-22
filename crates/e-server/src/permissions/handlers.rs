use e_runtime::{
    AgentRequest, ApprovalAction, ApprovalDecision, ApprovalField, ApprovalKey, ApprovalReview,
    ApprovalScope, ToolOperation as Op,
};
use serde::Deserialize;
use serde_json::{json, Value};

/// Adapters bind requests to live native calls before passing their evidence here.
/// Only use a native override if a subsequent turn can narrow it without killing work.
pub(crate) trait Handler {
    type Request<'a>
    where
        Self: Sized;
    fn operation(&self, request: Self::Request<'_>) -> Option<Op>
    where
        Self: Sized;

    fn native_turn_policy(&self) -> bool {
        false
    }
    fn answer(&self, key: ApprovalKey, decision: ApprovalDecision) -> AgentRequest {
        AgentRequest::DecideApproval { key, decision }
    }
}

pub(crate) struct AcpCall<'a> {
    pub kind: Option<&'a str>,
    pub command: Option<&'a str>,
    pub exact: bool,
    pub mcp: bool,
}
pub(crate) struct Acp;
impl Handler for Acp {
    type Request<'a> = AcpCall<'a>;
    fn operation(&self, call: AcpCall<'_>) -> Option<Op> {
        if call.kind == Some("execute") {
            return Some(Op::Command {
                line: call.command.filter(|line| !line.trim().is_empty())?.into(),
                exact: call.exact && !call.mcp,
            });
        }
        if call.mcp {
            return Some(Op::Native);
        }
        match call.kind? {
            "read" | "search" => Some(Op::Read),
            "edit" | "move" | "delete" => Some(Op::Change),
            "fetch" | "think" => Some(Op::Native),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Choice<'a> {
    option_id: &'a str,
    kind: &'a str,
}
impl Acp {
    pub(crate) fn correlate(
        operation: Option<Op>,
        conflict: bool,
    ) -> Result<Option<Op>, &'static str> {
        if conflict {
            operation
                .map(|_| Some(Op::CurrentRequestOnly))
                .ok_or("conflicting evidence for an unidentified tool")
        } else {
            Ok(operation)
        }
    }

    pub(crate) fn declined(
        event: &e_runtime::agent::InteractionEvent,
        decision: ApprovalDecision,
    ) -> bool {
        decision == ApprovalDecision::Deny
            && matches!(event,
                e_runtime::agent::InteractionEvent::Approval { review: Some(review), .. }
                    if matches!(review.automation, Some(Op::CurrentRequestOnly))
            )
    }

    pub(crate) fn mcp(tool: &Value) -> bool {
        tool["_meta"]["is_mcp_tool_call"] == true
            && tool["name"]
                .as_str()
                .is_some_and(|name| !name.trim().is_empty())
            && tool["rawInput"].is_object()
    }
    /// Preserve native evidence only for opaque calls, never after conflicting typed fields.
    pub(crate) fn fallback(
        key: ApprovalKey,
        title: &str,
        kind: Option<&str>,
        input: Option<&Value>,
        locations: &[Value],
        content: &[Value],
    ) -> Option<ApprovalReview> {
        let input = input.filter(|v| !v.is_null());
        if input.is_some_and(|v| !v.is_object()) || title.trim().is_empty() || title.contains('\n')
        {
            return None;
        }
        let mut fields = vec![
            ApprovalField {
                label: "Native tool".into(),
                value: title.into(),
            },
            ApprovalField {
                label: "Kind".into(),
                value: kind.unwrap_or("Not provided").into(),
            },
        ];
        if let Some(input) = input {
            fields.push(ApprovalField {
                label: "Native arguments".into(),
                value: input.to_string(),
            });
        }
        for (label, items) in [("Locations", locations), ("Content", content)] {
            if !items.is_empty() {
                fields.push(ApprovalField {
                    label: label.into(),
                    value: serde_json::to_string(items).ok()?,
                });
            }
        }
        if fields.len() == 2 {
            return None;
        }
        Some(ApprovalReview {
            key,
            action: ApprovalAction::Permission,
            scope: ApprovalScope::Once,
            fields,
            reason: None,
            policy_reason: None,
            child_task: None,
            automation: None,
        })
    }
    pub(crate) fn choices(value: &Value) -> Option<(String, Option<String>)> {
        let options = value.as_array()?;
        if options.len() > 32 {
            return None;
        }
        let mut ids = std::collections::HashSet::new();
        let (mut allow, mut deny) = (None, None);
        for option in options {
            let Choice { option_id, kind } = Choice::deserialize(option).ok()?;
            if option_id.trim().is_empty()
                || option_id.len() > 256
                || option_id.chars().any(char::is_control)
                || !ids.insert(option_id)
            {
                return None;
            }
            match kind {
                "allow_once" if allow.is_none() => allow = Some(option_id.into()),
                "reject_once" if deny.is_none() => deny = Some(option_id.into()),
                "allow_always" | "reject_always" => (),
                _ => return None,
            }
        }
        Some((allow?, deny))
    }
    pub(crate) fn response(id: &Value, selected: Option<&str>) -> Value {
        let outcome = selected.map_or_else(
            || json!({"outcome":"cancelled"}),
            |option| json!({"outcome":"selected","optionId":option}),
        );
        json!({"jsonrpc":"2.0","id":id,"result":{"outcome":outcome}})
    }
}
