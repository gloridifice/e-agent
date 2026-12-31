use super::*;
use e_runtime::{
    agent::Question,
    operation::{Attempt, DecisionKey, DecisionKind, Revoker, Scope, Target},
    QuestionAnswer,
};

pub(super) const STALE_APPROVAL: &str = "Approval is no longer pending on this binding";
pub(super) const STALE_CONFIRMATION: &str =
    "Confirmation is no longer pending on this binding and session";
pub(super) const STALE_QUESTION: &str = "Question is no longer pending on this binding and session";

pub(super) struct Review {
    key: DecisionKey,
    event: InteractionEvent,
    visible: bool,
    answer: Option<Answer>,
}
struct Answer {
    operation: OperationId,
    revoke: Arc<Revoker>,
    automatic: bool,
}
impl Drop for Answer {
    fn drop(&mut self) {
        self.revoke.revoke();
    }
}

pub(super) struct FollowUpQuestion {
    request_id: String,
    session_id: String,
    questions: Vec<Question>,
}

impl Actor {
    pub(super) fn alert_decisions(&self) -> [Option<super::super::activity::Request>; 2] {
        use super::super::{
            activity::Request,
            remote::{visible_questions, visible_review},
        };
        use e_runtime::{session_activity::Decision, shared_session::ChildReview};
        let mut local = None;
        let mut visitor = None;
        let mut offer = |request: Request, visible: bool| {
            local.get_or_insert_with(|| request.clone());
            if visible {
                visitor.get_or_insert(request);
            }
        };
        if let Some(review) = self
            .review
            .as_ref()
            .filter(|r| r.visible && r.answer.is_none())
        {
            let (kind, visible) = match &review.event {
                InteractionEvent::Approval { review, .. } => (
                    Decision::Approval,
                    review.as_ref().is_some_and(visible_review),
                ),
                InteractionEvent::Question { questions, .. } => {
                    (Decision::Question, visible_questions(questions))
                }
                _ => unreachable!(),
            };
            offer(
                Request {
                    owner: Some(review.key.owner),
                    task: None,
                    id: review.key.request.clone(),
                    kind,
                },
                visible,
            );
        }
        if let Some(q) = &self.follow_up_question {
            offer(
                Request {
                    owner: None,
                    task: None,
                    id: q.request_id.clone(),
                    kind: Decision::Question,
                },
                visible_questions(&q.questions),
            );
        }
        for child in &self.tasks.decisions {
            let (id, kind, visible) = match &child.review {
                ChildReview::Approval { review, .. } => (
                    &review.key.request_id,
                    Decision::Approval,
                    visible_review(review),
                ),
                ChildReview::Questions {
                    request_id,
                    questions,
                    ..
                } => (request_id, Decision::Question, visible_questions(questions)),
            };
            offer(
                Request {
                    owner: None,
                    task: Some(child.task.clone()),
                    id: id.clone(),
                    kind,
                },
                visible,
            );
        }
        [local, visitor]
    }

    pub(super) fn matches_follow_up(&self, session_id: &str, request_id: &str) -> bool {
        self.follow_up_question
            .as_ref()
            .is_some_and(|q| q.request_id == request_id && q.session_id == session_id)
    }

    pub(super) async fn answer_follow_up(
        &mut self,
        owner: (u64, u64),
        answers: Vec<QuestionAnswer>,
    ) -> anyhow::Result<()> {
        let pending = self.follow_up_question.as_ref().expect("matched question");
        crate::questions::validate(&pending.questions, &answers)?;
        let text = crate::questions::follow_up(&pending.questions, &answers);
        self.submit_follow_up(text, owner).await?;
        self.resolve_follow_up("answered")
    }

    pub(super) fn resolve_follow_up(&mut self, outcome: &str) -> anyhow::Result<()> {
        if let Some(pending) = self.follow_up_question.take() {
            self.broadcast(Update::Agent(AgentEvent::Interaction(
                InteractionEvent::QuestionResolved {
                    request_id: pending.request_id,
                    outcome: outcome.into(),
                },
            )))?;
        }
        Ok(())
    }

    pub(super) fn invalidate_answer(&mut self, stopping: bool) {
        if let Some(review) = &self.review {
            if stopping && review.key.kind == DecisionKind::BackgroundTool {
                return;
            }
            if let Some(answer) = &review.answer {
                if stopping || !answer.automatic {
                    answer.revoke.revoke();
                }
            }
        }
    }
    pub(super) fn observe_review(
        &mut self,
        owner: Attempt,
        event: &InteractionEvent,
    ) -> anyhow::Result<bool> {
        let background = owner.run.is_none() && owner.operation == OperationId(0);
        let (kind, request) = match event {
            InteractionEvent::Approval {
                id,
                label,
                review: Some(review),
                ..
            } => {
                ensure!(
                    review.key.request_id == *id
                        && review.key.binding == owner.binding
                        && review.is_reviewable(label),
                    "Invalid native review"
                );
                (
                    if background {
                        DecisionKind::BackgroundTool
                    } else {
                        DecisionKind::Tool
                    },
                    id,
                )
            }
            InteractionEvent::Approval {
                id, review: None, ..
            } => (DecisionKind::Confirmation, id),
            InteractionEvent::Question {
                request_id,
                session_id,
                questions,
                follow_up,
            } => {
                ensure!(self.matches_session(session_id), "Invalid question session");
                if *follow_up {
                    ensure!(
                        self.scheduler.foreground() == Some(owner),
                        "Unowned follow-up question"
                    );
                    self.withdraw_history_review("superseded");
                    self.follow_up_question = Some(FollowUpQuestion {
                        request_id: request_id.clone(),
                        session_id: session_id.clone(),
                        questions: questions.clone(),
                    });
                    self.broadcast(Update::Agent(AgentEvent::Interaction(event.clone())))?;
                    return Ok(true);
                }
                (DecisionKind::Questions, request_id)
            }
            InteractionEvent::ApprovalWithdrawn { key } => {
                if self.review.as_ref().is_some_and(|r| {
                    crate::permissions::closes_approval(
                        &r.key,
                        r.answer.as_ref().map(|a| a.operation),
                        owner,
                        key,
                    )
                }) {
                    self.review = None;
                    self.withdraw_approval()?;
                }
                return Ok(true);
            }
            InteractionEvent::QuestionResolved { request_id, .. } => {
                if self.review.as_ref().is_some_and(|r| {
                    r.key.owner == owner
                        && r.key.kind == DecisionKind::Questions
                        && r.key.request == *request_id
                }) {
                    self.review = None;
                    self.question = None;
                    self.broadcast(Update::Agent(AgentEvent::Interaction(event.clone())))?;
                }
                return Ok(true);
            }
            _ => return Ok(false),
        };
        ensure!(
            self.review.is_none()
                && (!background || kind == DecisionKind::BackgroundTool)
                && (background || self.scheduler.foreground() == Some(owner)),
            "Unowned or overlapping decision"
        );
        if self.backend == BackendId::Pi {
            self.register_pi_decision(request)?;
        }
        self.withdraw_history_review("superseded");
        self.review = Some(Review {
            key: DecisionKey {
                owner,
                kind,
                request: request.clone(),
            },
            event: event.clone(),
            visible: false,
            answer: None,
        });
        Ok(true)
    }

    pub(super) fn reconsider(&mut self) -> anyhow::Result<()> {
        let Some(review) = self.review.as_mut().filter(|r| r.answer.is_none()) else {
            return Ok(());
        };
        if self.stop_attempt.is_some() && review.key.kind != DecisionKind::BackgroundTool {
            return Ok(());
        }
        let mut changed = !review.visible;
        match &mut review.event {
            InteractionEvent::Approval {
                id,
                review: details,
                ..
            } => {
                if let Some(details) = details.as_mut().filter(|_| !self.bindings.link_held()) {
                    match self.policy.broker().decide(details.automation.as_ref()) {
                        Ok(decision) => {
                            let request = AgentRequest::DecideApproval {
                                key: details.key.clone(),
                                decision,
                            };
                            return self.reply_decision(request, true);
                        }
                        Err(reason) => {
                            changed |= details.policy_reason != Some(reason);
                            details.policy_reason = Some(reason);
                        }
                    }
                }
                self.approval = Some(ApprovalKey {
                    binding: review.key.owner.binding,
                    request_id: id.clone(),
                });
            }
            InteractionEvent::Question {
                request_id,
                questions,
                ..
            } => self.question = Some((request_id.clone(), questions.clone())),
            _ => unreachable!(),
        }
        if changed {
            review.visible = true;
            let event = review.event.clone();
            self.broadcast(Update::Agent(AgentEvent::Interaction(event)))?;
        }
        Ok(())
    }

    pub(super) fn reply_decision(
        &mut self,
        request: AgentRequest,
        automatic: bool,
    ) -> anyhow::Result<()> {
        ensure!(
            !self.bindings.link_held(),
            "Native link unavailable; no decision was sent"
        );
        let operation = self.next_operation()?;
        let review = self
            .review
            .as_mut()
            .filter(|r| r.answer.is_none() && (automatic || r.visible))
            .context(match &request {
                AgentRequest::DecideApproval { .. } => STALE_APPROVAL,
                AgentRequest::ApprovalAnswer { .. } => STALE_CONFIRMATION,
                AgentRequest::AnswerQuestions { .. } | AgentRequest::CancelQuestions { .. } => {
                    STALE_QUESTION
                }
                _ => "Decision no longer pending",
            })?;
        let k = &review.key;
        ensure!(
            self.stop_attempt.is_none() || k.kind == DecisionKind::BackgroundTool,
            "Native turn is stopping"
        );
        let valid = match &request {
            AgentRequest::DecideApproval { key, .. } => {
                matches!(k.kind, DecisionKind::Tool | DecisionKind::BackgroundTool)
                    && key.binding == k.owner.binding
                    && key.request_id == k.request
            }
            AgentRequest::ApprovalAnswer { id, .. } => {
                k.kind == DecisionKind::Confirmation && *id == k.request
            }
            AgentRequest::AnswerQuestions { request_id, .. }
            | AgentRequest::CancelQuestions { request_id } => {
                k.kind == DecisionKind::Questions && *request_id == k.request
            }
            _ => false,
        };
        ensure!(valid, "Decision kind or target mismatch");
        let (revoke, auth) = Revoker::issue(k.owner.binding, operation, Scope::Decision(k.clone()));
        let revoke = Arc::new(revoke);
        if automatic {
            let (
                AgentRequest::DecideApproval { decision, .. },
                InteractionEvent::Approval {
                    review: Some(details),
                    ..
                },
            ) = (&request, &review.event)
            else {
                anyhow::bail!("Not a tool review")
            };
            if !self
                .policy
                .authorize(&revoke, details.automation.as_ref(), *decision)
            {
                return Ok(());
            }
        }
        #[cfg(feature = "acceptance")]
        let tool_decision = match &request {
            AgentRequest::DecideApproval { decision, .. } => Some(*decision),
            _ => None,
        };
        self.bindings
            .worker()
            .context("Missing decision worker")?
            .command_sender()
            .try_submit(
                CommandEnvelope {
                    operation,
                    command: RuntimeCommand::Agent(request),
                },
                k.owner.run.map(Target::Run).unwrap_or_default(),
                Some(auth),
                None,
            )?;
        #[cfg(feature = "acceptance")]
        if let Some(decision) = tool_decision {
            crate::acceptance::voxel(
                "broker_answer_submitted",
                (
                    k.owner.binding,
                    k.owner.operation.0,
                    operation.0,
                    automatic,
                    decision,
                ),
            );
        }
        review.answer = Some(Answer {
            operation,
            revoke,
            automatic,
        });
        Ok(())
    }

    pub(super) fn answer_refused(
        &mut self,
        operation: OperationId,
        reason: &str,
    ) -> anyhow::Result<bool> {
        let Some(r) = self
            .review
            .as_mut()
            .filter(|r| r.answer.as_ref().is_some_and(|a| a.operation == operation))
        else {
            return Ok(false);
        };
        let answer = r.answer.take().unwrap();
        if !answer.automatic {
            if r.key.kind == DecisionKind::Questions {
                r.visible = false;
            }
            self.broadcast(Update::Failure(reason.into()))?;
        } else if !answer.revoke.revoked()
            && matches!(&r.event,InteractionEvent::Approval{review:Some(details),..} if self.policy.broker().decide(details.automation.as_ref()).is_ok())
        {
            anyhow::bail!("Automatic decision could not be reconciled: {reason}");
        }
        Ok(true)
    }
}
