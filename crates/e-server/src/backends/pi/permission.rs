use crate::permissions::handlers::Handler as PermissionHandler;
use e_runtime::{
    AgentRequest, ApprovalAction, ApprovalDecision, ApprovalField, ApprovalKey, ApprovalReview,
    ApprovalScope, ToolOperation,
};
use serde::Deserialize;
use serde_json::Value;

pub(crate) struct Handler;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Call {
    id: String,
    tool: String,
    input: Value,
}

impl PermissionHandler for Handler {
    type Request<'a> = &'a Call;
    fn operation(&self, call: &Call) -> Option<ToolOperation> {
        let input = call.input.as_object()?;
        Some(match call.tool.as_str() {
            "bash" => ToolOperation::Command {
                line: input.get("command")?.as_str()?.to_owned(),
                exact: input.len() == 1,
            },
            "read" | "grep" | "ls" | "find" | "tool_search" => ToolOperation::Read,
            "write" | "edit" => ToolOperation::Change,
            _ => ToolOperation::Native,
        })
    }
    fn answer(&self, key: ApprovalKey, decision: ApprovalDecision) -> AgentRequest {
        AgentRequest::ApprovalAnswer {
            id: key.request_id,
            allow: decision == ApprovalDecision::Approve,
        }
    }
}

impl Handler {
    pub(super) fn hook_review(key: ApprovalKey, message: &str) -> Option<(String, ApprovalReview)> {
        let call: Call = serde_json::from_str(message).ok()?;
        if call.id.trim().is_empty() || call.tool.trim().is_empty() {
            return None;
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
                    value: call.input.to_string(),
                },
            ],
            reason: None,
            policy_reason: None,
            child_task: None,
        };
        review.is_reviewable(&label).then_some((label, review))
    }
    pub(crate) fn child_review(
        key: ApprovalKey,
        title: &str,
        message: &str,
    ) -> Option<ApprovalReview> {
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
}
