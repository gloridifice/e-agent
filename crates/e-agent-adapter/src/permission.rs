use e_runtime::{
    ApprovalAction, ApprovalField, ApprovalKey, ApprovalReview, ApprovalScope, ToolOperation as Op,
};

/// A verified one-time callback with no reliable controller-facing review.
/// The live broker grants it only at Full and denies it at every other level.
pub fn full_only(key: ApprovalKey, action: ApprovalAction) -> ApprovalReview {
    ApprovalReview {
        key,
        automation: Some(Op::CurrentRequestOnly),
        action,
        scope: ApprovalScope::Once,
        fields: vec![ApprovalField {
            label: "Request".into(),
            value: "One-time native request; detailed review unavailable".into(),
        }],
        reason: None,
        policy_reason: None,
        child_task: None,
    }
}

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
}

pub const REVIEW_DECLINED: &str = "native-review-declined";

pub fn review_declined(reason: &'static str) -> e_runtime::agent::InteractionEvent {
    e_runtime::agent::InteractionEvent::Error {
        code: REVIEW_DECLINED.into(),
        message: format!("Permission automatically declined: {reason}. No approval was granted."),
    }
}
