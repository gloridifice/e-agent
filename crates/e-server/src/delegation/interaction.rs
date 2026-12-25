use std::collections::VecDeque;

use e_runtime::{
    agent::{InteractionEvent, Question},
    AgentRequest, ApprovalReview, Binding,
};

use crate::storage::TaskId;

use super::ChildEvent;

pub const QUESTION_PREFIX: &str = "e-task-question:";
pub const CONFIRM_PREFIX: &str = "e-task-confirm:";

#[derive(Default)]
pub(super) struct Interactions(VecDeque<Pending>);

struct Pending {
    binding: Binding,
    task: TaskId,
    native_id: String,
    view: PendingInteraction,
}

pub enum PendingInteraction {
    Approval {
        id: String,
        label: String,
        reason: String,
        review: Option<ApprovalReview>,
    },
    Questions {
        id: String,
        session_id: String,
        questions: Vec<Question>,
        task: String,
    },
}

impl Interactions {
    pub(super) fn observe(&mut self, event: ChildEvent, task: &TaskId) {
        let binding = event.binding;
        let short = &task.as_str()[..8];
        let (native_id, view) = match event.interaction {
            InteractionEvent::Approval {
                id,
                label,
                reason,
                review: Some(mut review),
                ..
            } if review.key.binding == binding
                && review.key.request_id == id
                && review.is_reviewable(&label) =>
            {
                review.child_task = Some(short.into());
                (
                    id.clone(),
                    PendingInteraction::Approval {
                        id,
                        label,
                        reason,
                        review: Some(review),
                    },
                )
            }
            InteractionEvent::Approval {
                id,
                label,
                reason,
                review: None,
                ..
            } => {
                let visible = format!("{CONFIRM_PREFIX}{}{id}", task.as_str());
                (
                    id,
                    PendingInteraction::Approval {
                        id: visible,
                        label: format!("[App Task {short}] {label}"),
                        reason,
                        review: None,
                    },
                )
            }
            InteractionEvent::ApprovalWithdrawn { key } => {
                self.0.retain(|pending| pending.binding != binding || !matches!(&pending.view, PendingInteraction::Approval { review: Some(review), .. } if review.key == key));
                return;
            }
            InteractionEvent::Question {
                request_id,
                session_id,
                questions,
                ..
            } => {
                let visible = format!("{QUESTION_PREFIX}{}{request_id}", task.as_str());
                (
                    request_id,
                    PendingInteraction::Questions {
                        id: visible,
                        session_id,
                        questions,
                        task: short.into(),
                    },
                )
            }
            InteractionEvent::QuestionResolved { request_id, .. } => {
                self.0.retain(|pending| {
                    pending.binding != binding
                        || pending.native_id != request_id
                        || !matches!(pending.view, PendingInteraction::Questions { .. })
                });
                return;
            }
            _ => return,
        };
        if let Some(previous) = self.0.iter_mut().find(|pending| {
            pending.binding == binding
                && pending.native_id == native_id
                && std::mem::discriminant(&pending.view) == std::mem::discriminant(&view)
        }) {
            previous.view = view;
        } else {
            self.0.push_back(Pending {
                binding,
                task: task.clone(),
                native_id,
                view,
            });
        }
    }

    pub(super) fn retire(&mut self, binding: Binding) {
        self.0.retain(|pending| pending.binding != binding);
    }

    pub(super) fn take_answer(
        &mut self,
        task: Option<&TaskId>,
        request: &AgentRequest,
    ) -> Option<(Binding, AgentRequest)> {
        let index = self.0.iter().position(|pending| {
            if task.is_some_and(|task| task != &pending.task) {
                return false;
            }
            match (&pending.view, request) {
                (
                    PendingInteraction::Approval {
                        review: Some(review),
                        ..
                    },
                    AgentRequest::DecideApproval { key, .. },
                ) => &review.key == key,
                (
                    PendingInteraction::Approval {
                        id, review: None, ..
                    },
                    AgentRequest::ApprovalAnswer { id: requested, .. },
                ) => id == requested,
                (
                    PendingInteraction::Questions { id, questions, .. },
                    AgentRequest::AnswerQuestions {
                        request_id,
                        answers,
                    },
                ) => id == request_id && crate::questions::validate(questions, answers).is_ok(),
                (
                    PendingInteraction::Questions { id, .. },
                    AgentRequest::CancelQuestions { request_id },
                ) => id == request_id,
                _ => false,
            }
        })?;
        let Pending {
            binding, native_id, ..
        } = self.0.remove(index)?;
        let reply = match request {
            AgentRequest::ApprovalAnswer { allow, .. } => AgentRequest::ApprovalAnswer {
                id: native_id,
                allow: *allow,
            },
            AgentRequest::AnswerQuestions { answers, .. } => AgentRequest::AnswerQuestions {
                request_id: native_id,
                answers: answers.clone(),
            },
            AgentRequest::CancelQuestions { .. } => AgentRequest::CancelQuestions {
                request_id: native_id,
            },
            _ => request.clone(),
        };
        Some((binding, reply))
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&TaskId, &PendingInteraction)> {
        self.0.iter().map(|pending| (&pending.task, &pending.view))
    }
}
