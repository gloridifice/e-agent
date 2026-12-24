use e_agent_adapter::permission::Handler as PermissionHandler;
use e_runtime::{
    ApprovalAction, ApprovalField, ApprovalKey, ApprovalReview, ApprovalScope, ToolOperation,
};
use serde::Deserialize;
use serde_json::Value;

pub(crate) struct Handler;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Call {
    pub(super) id: String,
    pub(super) tool: String,
    input: Option<Value>,
    #[serde(default)]
    omitted: bool,
    pub(super) nonce: Option<String>,
    pub(super) background: Option<String>,
}

impl PermissionHandler for Handler {
    type Request<'a> = &'a Call;
    fn operation(&self, call: &Call) -> Option<ToolOperation> {
        let input = call.input.as_ref()?.as_object()?;
        Some(match call.tool.as_str() {
            "bash" => match input.get("command").and_then(Value::as_str) {
                Some(line) => ToolOperation::Command {
                    line: line.to_owned(),
                    exact: input.len() == 1,
                },
                None => ToolOperation::Native,
            },
            "read" | "grep" | "ls" | "find" | "tool_search" => ToolOperation::Read,
            "write" | "edit" => ToolOperation::Change,
            _ => ToolOperation::Native,
        })
    }
}

impl Handler {
    pub(super) fn parse_call(message: &str) -> Option<Call> {
        if message.len() > 60_000 {
            return None;
        }
        let call: Call = serde_json::from_str(message).ok()?;
        let identity = |text: &str| {
            !text.trim().is_empty() && text.len() <= 256 && !text.chars().any(char::is_control)
        };
        let valid_input = match &call.input {
            Some(input) => !call.omitted && input.is_object(),
            None => call.omitted,
        };
        (identity(&call.id) && identity(&call.tool) && valid_input).then_some(call)
    }

    pub(super) fn review(key: ApprovalKey, call: Call) -> Option<(String, ApprovalReview)> {
        let full_only = |key| {
            (
                "Pi native tool".into(),
                e_agent_adapter::permission::full_only(key, ApprovalAction::Permission),
            )
        };
        if call.omitted {
            return Some(full_only(key));
        }
        let operation = Self.operation(&call)?;
        let action = match operation {
            ToolOperation::Command { .. } => ApprovalAction::Command,
            ToolOperation::Change => ApprovalAction::FileChange,
            _ => ApprovalAction::Permission,
        };
        let label = format!("Pi: {}", call.tool);
        let review = ApprovalReview {
            automation: Some(operation),
            key,
            action,
            scope: ApprovalScope::Once,
            fields: vec![
                ApprovalField {
                    label: "Tool call".into(),
                    value: call.id,
                },
                ApprovalField {
                    label: "Arguments".into(),
                    value: call.input?.to_string(),
                },
            ],
            reason: None,
            policy_reason: None,
            child_task: None,
        };
        Some(if review.is_reviewable(&label) {
            (label, review)
        } else {
            full_only(review.key)
        })
    }
}

pub fn child_review(key: ApprovalKey, title: &str, message: &str) -> Option<ApprovalReview> {
    let review = ApprovalReview {
        automation: None,
        key,
        action: ApprovalAction::Permission,
        scope: ApprovalScope::Once,
        fields: vec![ApprovalField {
            label: "Pi".into(),
            value: if message.is_empty() { title } else { message }.into(),
        }],
        reason: None,
        policy_reason: None,
        child_task: None,
    };
    review.is_reviewable(title).then_some(review)
}
