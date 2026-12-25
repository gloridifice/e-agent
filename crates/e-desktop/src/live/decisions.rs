use anyhow::{Context, Result, ensure};
use e_runtime::{
    ApprovalDecision, ApprovalKey, ApprovalReview, BackendId, Binding, QuestionAnswer,
    agent::{InteractionEvent, Question},
    shared_session::{
        Action, ChildDecision, ChildResponse, ChildReview, WorkspaceTrustKey, WorkspaceTrustReview,
    },
};

use crate::i18n::tr;
use crate::port::{DecisionReview, QuestionPrompt, ReviewText, ToolReview};

struct Approval {
    key: ApprovalKey,
    text: ReviewText,
    confirmation_session: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
struct QuestionTarget {
    task: Option<String>,
    request_id: String,
    session_id: String,
}

#[derive(Default)]
pub(super) struct Decisions {
    pub session: Option<String>,
    pub changed: bool,
    pub questions_changed: bool,
    pub question_reopened: bool,
    approval: Option<Approval>,
    question: Option<(QuestionTarget, Vec<Question>)>,
    shown_question: Option<(QuestionTarget, QuestionPrompt)>,
    children: Vec<ChildDecision>,
    recovery: Option<(u64, String)>,
    workspace_trust: Option<WorkspaceTrustReview>,
    nonce: u64,
    shown: Option<u64>,
}

fn details(label: &str, reason: &str, review: &ApprovalReview, source: String) -> ReviewText {
    let mut lines = Vec::new();
    if let Some(policy) = review.policy_reason {
        lines.push(tr(policy.explanation(true), policy.explanation(false)).into());
    }
    if !reason.is_empty() {
        lines.push(reason.into());
    }
    if let Some(extra) = &review.reason
        && extra != reason
    {
        lines.push(extra.clone());
    }
    ReviewText {
        heading: label.into(),
        details: lines.join("\n"),
        tool: Some(ToolReview {
            source,
            action: review.action,
            scope: review.scope,
            fields: review.fields.clone(),
        }),
    }
}

fn subtask(task: &str) -> String {
    format!("{} · {task}", tr("子任务", "Subtask"))
}

impl Decisions {
    pub fn retire(&mut self) {
        *self = Self {
            nonce: self.nonce,
            changed: true,
            questions_changed: true,
            ..Self::default()
        };
    }

    pub fn control_changed(&mut self) {
        self.recovery = None;
        self.workspace_trust = None;
        self.shown_question = None;
        self.changed = true;
        self.questions_changed = true;
    }

    pub fn recovery(&mut self, id: u64, text: &str) {
        self.recovery = Some((
            id,
            format!(
                "{}\n\n{text}",
                tr(
                    "先前的输入可能已经执行，结果未知，不会重试。是否新建原生会话并继续处理队列和以下消息？",
                    "The previous input may have run. Its outcome is unknown and it won't be retried. Start a new native session and continue with the queue and the message below?"
                )
            ),
        ));
        self.changed = true;
    }

    pub fn workspace_trust(&mut self, review: WorkspaceTrustReview) {
        self.workspace_trust = Some(review);
        self.changed = true;
    }

    pub fn withdraw_workspace_trust(&mut self, key: WorkspaceTrustKey) {
        if self
            .workspace_trust
            .as_ref()
            .is_some_and(|review| review.key == key)
        {
            self.workspace_trust = None;
            self.changed = true;
        }
    }

    pub fn waiting_for(&self, task: &str) -> bool {
        self.children.iter().any(|child| child.task == task)
    }

    pub fn children(&mut self, children: Vec<ChildDecision>) {
        if self.children != children {
            let approval =
                |child: &&ChildDecision| matches!(child.review, ChildReview::Approval { .. });
            self.changed |= self
                .children
                .iter()
                .filter(approval)
                .ne(children.iter().filter(approval));
            self.questions_changed = true;
            self.children = children;
        }
    }

    pub fn observe(
        &mut self,
        event: InteractionEvent,
        binding: Option<Binding>,
        backend: BackendId,
    ) -> Result<()> {
        match event {
            InteractionEvent::Approval {
                id,
                label,
                reason,
                review,
                ..
            } => {
                let binding =
                    binding.context(tr("审批请求没有绑定", "Approval request has no binding"))?;
                self.approval = Some(if let Some(review) = review {
                    ensure!(
                        review.key.binding == binding && review.is_reviewable(&label),
                        tr(
                            "审批内容无法完整展示",
                            "Cannot display the full approval request"
                        )
                    );
                    Approval {
                        text: details(
                            &label,
                            &reason,
                            &review,
                            review
                                .child_task
                                .as_deref()
                                .map_or_else(|| backend.display_name().to_owned(), subtask),
                        ),
                        key: review.key,
                        confirmation_session: None,
                    }
                } else {
                    ensure!(
                        backend == BackendId::Pi,
                        tr("缺少审批详情", "Missing approval details")
                    );
                    Approval {
                        text: ReviewText {
                            heading: tr("Pi 扩展确认", "Pi extension confirmation").into(),
                            details: format!("{label}\n{reason}"),
                            tool: None,
                        },
                        key: ApprovalKey {
                            binding,
                            request_id: id,
                        },
                        confirmation_session: Some(
                            self.session
                                .clone()
                                .context(tr("缺少 Pi 会话", "Missing Pi session"))?,
                        ),
                    }
                });
            }
            InteractionEvent::ApprovalWithdrawn { key }
                if self
                    .approval
                    .as_ref()
                    .is_some_and(|approval| approval.key == key) =>
            {
                self.approval = None
            }
            InteractionEvent::Question {
                request_id,
                session_id,
                questions,
                ..
            } => {
                let question = (
                    QuestionTarget {
                        task: None,
                        request_id,
                        session_id,
                    },
                    questions,
                );
                self.question_reopened = self.question.as_ref() == Some(&question);
                self.question = Some(question);
                self.questions_changed = true;
                return Ok(());
            }
            InteractionEvent::QuestionResolved { request_id, .. }
                if self
                    .question
                    .as_ref()
                    .is_some_and(|(target, _)| target.request_id == request_id) =>
            {
                self.question = None;
                self.questions_changed = true;
                return Ok(());
            }
            _ => return Ok(()),
        }
        self.changed = true;
        Ok(())
    }

    pub fn blocked(&self) -> bool {
        self.recovery.is_some()
            || self.workspace_trust.is_some()
            || self.approval.is_some()
            || self.question.is_some()
            || !self.children.is_empty()
    }

    pub fn publish_questions(
        &mut self,
        controller: bool,
        tasks: &[e_runtime::shared_session::ChildTaskStatus],
    ) -> Option<QuestionPrompt> {
        let next = controller
            .then(|| {
                self.question.clone().or_else(|| {
                    self.children.iter().find_map(|child| {
                        let ChildReview::Questions {
                            request_id,
                            session_id,
                            questions,
                        } = &child.review
                        else {
                            return None;
                        };
                        Some((
                            QuestionTarget {
                                task: Some(child.task.clone()),
                                request_id: request_id.clone(),
                                session_id: session_id.clone(),
                            },
                            questions.clone(),
                        ))
                    })
                })
            })
            .flatten();
        let Some((target, questions)) = next else {
            self.shown_question = None;
            return None;
        };
        let source = target.task.as_deref().map(|task| {
            subtask(
                tasks
                    .iter()
                    .find(|row| row.task == task)
                    .map_or(task, |row| row.label.as_str()),
            )
        });
        let nonce = if let Some((old, prompt)) = &self.shown_question
            && *old == target
            && prompt.questions == questions
        {
            prompt.nonce
        } else {
            self.nonce = self.nonce.checked_add(1)?;
            self.nonce
        };
        let prompt = QuestionPrompt {
            nonce,
            source,
            questions,
            cancellable: true,
        };
        self.shown_question = Some((target, prompt.clone()));
        Some(prompt)
    }

    pub fn answer_questions(
        &self,
        nonce: u64,
        answers: Option<Vec<QuestionAnswer>>,
    ) -> Option<Action> {
        let (target, _) = self
            .shown_question
            .as_ref()
            .filter(|(_, p)| p.nonce == nonce)?;
        let request_id = target.request_id.clone();
        let session_id = target.session_id.clone();
        Some(match (target.task.as_ref(), answers) {
            (None, Some(answers)) => Action::AnswerQuestions {
                session_id,
                request_id,
                answers,
            },
            (None, None) => Action::CancelQuestions {
                session_id,
                request_id,
            },
            (Some(task), answers) => Action::RespondToChild {
                task: task.clone(),
                response: match answers {
                    Some(answers) => ChildResponse::Answers {
                        request_id,
                        answers,
                    },
                    None => ChildResponse::CancelQuestions { request_id },
                },
            },
        })
    }

    fn child(&self) -> Option<usize> {
        self.children
            .iter()
            .position(|child| matches!(child.review, ChildReview::Approval { .. }))
    }

    pub fn publish(&mut self, controller: bool) -> Option<(u64, DecisionReview)> {
        self.changed = false;
        self.shown = None;
        if !controller {
            return None;
        }
        let review = if let Some(review) = &self.workspace_trust {
            DecisionReview::WorkspaceTrust {
                workspace: review.workspace.clone(),
            }
        } else if let Some((_, text)) = &self.recovery {
            DecisionReview::Recovery(text.as_str().into())
        } else if let Some(approval) = &self.approval {
            DecisionReview::Standard(approval.text.clone())
        } else {
            let child = &self.children[self.child()?];
            let ChildReview::Approval {
                label,
                reason,
                review,
            } = &child.review
            else {
                return None;
            };
            if !review.is_reviewable(label) {
                return None;
            }
            DecisionReview::Standard(details(label, reason, review, subtask(&child.task)))
        };
        self.nonce = self.nonce.checked_add(1)?;
        self.shown = Some(self.nonce);
        Some((self.nonce, review))
    }

    pub fn sent(&mut self) {
        self.shown = None;
        if self.recovery.take().is_some() {
            self.changed = true;
        }
    }

    pub fn answer(&self, nonce: u64, allow: bool) -> Option<Action> {
        if self.changed || self.shown != Some(nonce) {
            return None;
        }
        let decision = if allow {
            ApprovalDecision::Approve
        } else {
            ApprovalDecision::Deny
        };
        Some(if let Some(review) = self.workspace_trust.as_ref() {
            Action::DecideWorkspaceTrust {
                key: review.key,
                trust: allow,
            }
        } else if let Some((request, _)) = &self.recovery {
            Action::ConfirmRecovery {
                request: *request,
                proceed: allow,
            }
        } else if let Some(approval) = &self.approval {
            if let Some(session_id) = &approval.confirmation_session {
                Action::AnswerConfirmation {
                    session_id: session_id.clone(),
                    request_id: approval.key.request_id.clone(),
                    allow,
                }
            } else {
                Action::DecideApproval {
                    key: approval.key.clone(),
                    decision,
                }
            }
        } else {
            let child = &self.children[self.child()?];
            let ChildReview::Approval { review, .. } = &child.review else {
                return None;
            };
            Action::RespondToChild {
                task: child.task.clone(),
                response: ChildResponse::Approval {
                    key: review.key.clone(),
                    decision,
                },
            }
        })
    }
}
