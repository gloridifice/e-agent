use e_runtime::{AgentRequest, ApprovalDecision, ApprovalKey, ToolOperation as Op};

/// Adapters bind requests to live native calls before passing their evidence here.
/// Only use a native override if a subsequent turn can narrow it without killing work.
pub trait Handler {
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

pub const REVIEW_DECLINED: &str = "native-review-declined";

pub fn review_declined(reason: &'static str) -> e_runtime::agent::InteractionEvent {
    e_runtime::agent::InteractionEvent::Error {
        code: REVIEW_DECLINED.into(),
        message: format!("Permission automatically declined: {reason}. No approval was granted."),
    }
}
