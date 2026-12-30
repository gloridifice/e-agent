use e_runtime::{
    shared_session::{Action, ChildDecision, ChildResponse, ChildReview},
    AgentRequest,
};
use e_tui::{
    input_page::InputPageSession,
    runtime::state::{ApprovalCard, QuestionBatch, RuntimeState},
};

#[derive(Default)]
pub(super) struct ChildDecisions(Vec<ChildDecision>);

impl ChildDecisions {
    pub(super) fn pending_reason(&self) -> Option<&'static str> {
        Some(match &self.0.first()?.review {
            ChildReview::Approval { .. } => "Waiting for child approval",
            ChildReview::Questions { .. } => "Waiting for a child answer",
        })
    }

    pub(super) fn retire_parent(&self, state: &mut RuntimeState) {
        let ui = &mut state.interaction;
        let key = ui
            .approval
            .as_ref()
            .and_then(|card| card.review.as_ref())
            .map(|review| &review.key);
        if !self.0.iter().any(|child| {
            matches!(&child.review, ChildReview::Approval { review, .. } if Some(&review.key) == key)
        }) {
            ui.approval = None;
        }
        let child_question = self.0.iter().any(|child| {
            matches!(&child.review, ChildReview::Questions { request_id, .. } if Some(request_id) == ui.question.as_ref())
        });
        if ui.question.is_some() && !child_question {
            if ui
                .input_page
                .as_ref()
                .and_then(InputPageSession::question_rpc_id)
                == ui.question.as_deref()
            {
                ui.input_page = None;
            }
            ui.question = None;
        }
        self.show(state);
    }

    pub(super) fn replace(&mut self, decisions: Vec<ChildDecision>, state: &mut RuntimeState) {
        let ui = &mut state.interaction;
        for previous in &self.0 {
            if decisions.contains(previous) {
                continue;
            }
            match &previous.review {
                ChildReview::Approval { review, .. }
                    if ui
                        .approval
                        .as_ref()
                        .and_then(|card| card.review.as_ref())
                        .is_some_and(|card| card.key == review.key) =>
                {
                    ui.approval = None;
                }
                ChildReview::Questions { request_id, .. }
                    if ui.question.as_ref() == Some(request_id) =>
                {
                    ui.question = None;
                    if ui
                        .input_page
                        .as_ref()
                        .and_then(InputPageSession::question_rpc_id)
                        == Some(request_id)
                    {
                        ui.input_page = None;
                    }
                }
                _ => {}
            }
        }
        self.0 = decisions;
        self.show(state);
    }

    pub(super) fn show(&self, state: &mut RuntimeState) {
        if state.history_page.is_some() || state.mcp.is_some() {
            return;
        }
        let ui = &mut state.interaction;
        if ui.approval.is_some() || ui.input_page.is_some() {
            return;
        }
        if let Some(child) = self.0.first() {
            match &child.review {
                ChildReview::Approval {
                    label,
                    reason,
                    review,
                } => {
                    ui.approval = Some(ApprovalCard {
                        id: review.key.request_id.clone(),
                        tool_name: label.clone(),
                        reason: reason.clone(),
                        review: Some(review.clone()),
                        review_offset: 0,
                    });
                }
                ChildReview::Questions {
                    request_id,
                    session_id,
                    questions,
                } => {
                    let mut batch = QuestionBatch::new(
                        request_id.clone(),
                        session_id.clone(),
                        questions.clone(),
                    );
                    batch.source_label = Some(format!(
                        "App Task {}",
                        child.task.chars().take(8).collect::<String>()
                    ));
                    ui.question = Some(request_id.clone());
                    ui.input_page = Some(InputPageSession::question(batch));
                }
            }
        }
    }

    pub(super) fn answer(&self, request: &AgentRequest) -> Option<Action> {
        for child in &self.0 {
            let response = match (&child.review, request) {
                (
                    ChildReview::Approval { review, .. },
                    AgentRequest::DecideApproval { key, decision },
                ) if review.key == *key => ChildResponse::Approval {
                    key: key.clone(),
                    decision: *decision,
                },
                (
                    ChildReview::Questions { request_id: id, .. },
                    AgentRequest::AnswerQuestions {
                        request_id,
                        answers,
                    },
                ) if id == request_id => ChildResponse::Answers {
                    request_id: request_id.clone(),
                    answers: answers.clone(),
                },
                (
                    ChildReview::Questions { request_id: id, .. },
                    AgentRequest::CancelQuestions { request_id },
                ) if id == request_id => ChildResponse::CancelQuestions {
                    request_id: request_id.clone(),
                },
                _ => continue,
            };
            return Some(Action::RespondToChild {
                task: child.task.clone(),
                response,
            });
        }
        None
    }
}
