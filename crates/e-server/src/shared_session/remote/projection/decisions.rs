use super::{heartbeat, session_id, text, HISTORY_REVIEW_PREFIX};
use e_runtime::{
    agent::{InteractionEvent as I, Question, QuestionOption, ToolCapability},
    shared_session::{ChildDecision, ChildReview},
    tool_observation::sensitive,
    AgentEvent, ApprovalAction, ApprovalField, ApprovalReview, ApprovalScope,
};

pub(in crate::shared_session) fn visible_review(value: &ApprovalReview) -> bool {
    value.scope == ApprovalScope::Once && !value.key.request_id.starts_with(HISTORY_REVIEW_PREFIX)
}

fn review(value: &ApprovalReview) -> Option<(String, ApprovalReview)> {
    if !visible_review(value) {
        return None;
    }
    let label = match value.action {
        ApprovalAction::Command => "Run command once",
        ApprovalAction::FileChange => "Change files once",
        ApprovalAction::Permission => "Grant permission once",
    };
    Some((
        label.into(),
        ApprovalReview {
            automation: None,
            key: value.key.clone(),
            action: value.action,
            scope: ApprovalScope::Once,
            fields: vec![ApprovalField {
                label: "Details".into(),
                value: "Hidden on this device. Review on the host before approving.".into(),
            }],
            reason: None,
            policy_reason: value.policy_reason,
            child_task: value.child_task.clone(),
        },
    ))
}

// Never drop or rewrite an individual option: the host validates the selected label.
pub(in crate::shared_session) fn visible_questions(questions: &[Question]) -> bool {
    !questions.iter().any(|item| {
        sensitive(&item.question)
            || item
                .options
                .iter()
                .flatten()
                .any(|option| sensitive(&option.label) || option.label.contains("Attachments:\n[#"))
    })
}

fn choices(questions: &[Question]) -> Option<Vec<Question>> {
    if !visible_questions(questions) {
        return None;
    }
    Some(
        questions
            .iter()
            .map(|item| Question {
                id: item.id.clone(),
                question: text(&item.question),
                header: None,
                options: item.options.as_ref().map(|options| {
                    options
                        .iter()
                        .map(|option| QuestionOption {
                            label: option.label.clone(),
                            description: None,
                            recommended: option.recommended,
                        })
                        .collect()
                }),
                multi_select: item.multi_select,
                allow_other: item.allow_other,
            })
            .collect(),
    )
}

pub(super) fn children(items: &[ChildDecision]) -> Vec<ChildDecision> {
    items
        .iter()
        .filter_map(|item| {
            let review = match &item.review {
                ChildReview::Approval { review: value, .. } => {
                    let (label, review) = review(value)?;
                    ChildReview::Approval {
                        label,
                        reason: String::new(),
                        review,
                    }
                }
                ChildReview::Questions {
                    request_id,
                    session_id: id,
                    questions,
                } => ChildReview::Questions {
                    request_id: request_id.clone(),
                    session_id: session_id(id),
                    questions: choices(questions)?,
                },
            };
            Some(ChildDecision {
                task: item.task.clone(),
                review,
            })
        })
        .collect()
}

pub(super) fn interaction(event: &I) -> AgentEvent {
    AgentEvent::Interaction(match event {
        I::Approval {
            id,
            review: Some(value),
            ..
        } if *id == value.key.request_id => {
            let Some((label, review)) = review(value) else {
                return heartbeat();
            };
            I::Approval {
                id: id.clone(),
                capability: ToolCapability::Generic,
                label,
                reason: String::new(),
                review: Some(review),
            }
        }
        I::ApprovalWithdrawn { key } if !key.request_id.starts_with(HISTORY_REVIEW_PREFIX) => {
            I::ApprovalWithdrawn { key: key.clone() }
        }
        I::Question {
            request_id,
            session_id: id,
            questions,
            follow_up,
        } => I::Question {
            request_id: request_id.clone(),
            session_id: session_id(id),
            follow_up: *follow_up,
            questions: match choices(questions) {
                Some(items) => items,
                None => return heartbeat(),
            },
        },
        I::QuestionResolved { request_id, .. } => I::QuestionResolved {
            request_id: request_id.clone(),
            outcome: "resolved".into(),
        },
        I::Error { .. } => I::Error {
            code: "remote".into(),
            message: "Remote operation failed".into(),
        },
        I::Approval { .. }
        | I::ApprovalWithdrawn { .. }
        | I::AsapQueue { .. }
        | I::PromptStateCaptured { .. }
        | I::PromptDispatched { .. }
        | I::PromptAdmission { .. }
        | I::PromptRejected { .. }
        | I::PromptSettlement { .. }
        | I::CommandResult { .. }
        | I::SetEditorText { .. }
        | I::Heartbeat => I::Heartbeat,
    })
}
