use anyhow::{Context, Result, ensure};
use e_runtime::{
    ApprovalAction, ApprovalDecision, ApprovalKey, ApprovalReview, ApprovalScope, BackendId,
    Binding,
    agent::{InteractionEvent, Question},
    shared_session::{Action, ChildDecision, ChildResponse, ChildReview},
};

use crate::port::Item;

struct Approval {
    key: ApprovalKey,
    text: String,
    confirmation_session: Option<String>,
}

#[derive(Default)]
pub(super) struct Decisions {
    pub session: Option<String>,
    pub changed: bool,
    approval: Option<Approval>,
    question: Option<(String, String)>,
    children: Vec<ChildDecision>,
    recovery: Option<(u64, String)>,
    nonce: u64,
    shown: Option<u64>,
}

fn details(label: &str, reason: &str, review: &ApprovalReview) -> String {
    let scope = match review.scope {
        ApprovalScope::Once => "仅此次",
        ApprovalScope::Turn => "当前回合",
    };
    let action = match review.action {
        ApprovalAction::Command => "执行命令",
        ApprovalAction::FileChange => "修改文件",
        ApprovalAction::Permission => "授予权限",
    };
    let mut lines = vec![format!("{label} · {action} · {scope}")];
    if let Some(task) = &review.child_task {
        lines.push(format!("子任务：{task}"));
    }
    if !reason.is_empty() {
        lines.push(reason.into());
    }
    if let Some(extra) = &review.reason
        && extra != reason
    {
        lines.push(extra.clone());
    }
    lines.extend(
        review
            .fields
            .iter()
            .map(|field| format!("{}：{}", field.label, field.value)),
    );
    lines.join("\n")
}

fn question_text(questions: &[Question]) -> String {
    let mut lines = vec!["请在终端用 e -r 打开此会话并接管回答：".to_owned()];
    for q in questions {
        if let Some(header) = &q.header {
            lines.push(header.clone());
        }
        lines.push(q.question.clone());
        for option in q.options.iter().flatten() {
            lines.push(format!(
                "• {} {}",
                option.label,
                option.description.as_deref().unwrap_or_default()
            ));
        }
    }
    lines.join("\n")
}

impl Decisions {
    pub fn retire(&mut self) {
        *self = Self {
            nonce: self.nonce,
            changed: true,
            ..Self::default()
        };
    }

    pub fn control_changed(&mut self) {
        self.recovery = None;
        self.changed = true;
    }

    pub fn recovery(&mut self, id: u64, text: &str) {
        self.recovery = Some((
            id,
            format!(
                "先前的输入可能已经执行，结果未知，不会重试。是否新建原生会话并继续处理队列和以下消息？\n\n{text}"
            ),
        ));
        self.changed = true;
    }

    pub fn children(&mut self, children: Vec<ChildDecision>) {
        if self.children != children {
            self.children = children;
            self.changed = true;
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
                let binding = binding.context("审批请求没有绑定")?;
                self.approval = Some(if let Some(review) = review {
                    ensure!(
                        review.key.binding == binding && review.is_reviewable(&label),
                        "审批内容无法完整展示"
                    );
                    Approval {
                        text: details(&label, &reason, &review),
                        key: review.key,
                        confirmation_session: None,
                    }
                } else {
                    ensure!(backend == BackendId::Pi, "缺少审批详情");
                    Approval {
                        text: format!("Pi 扩展确认 · {label}\n{reason}"),
                        key: ApprovalKey {
                            binding,
                            request_id: id,
                        },
                        confirmation_session: Some(self.session.clone().context("缺少 Pi 会话")?),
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
                questions,
                ..
            } => self.question = Some((request_id, question_text(&questions))),
            InteractionEvent::QuestionResolved { request_id, .. }
                if self
                    .question
                    .as_ref()
                    .is_some_and(|(id, _)| id == &request_id) =>
            {
                self.question = None
            }
            _ => return Ok(()),
        }
        self.changed = true;
        Ok(())
    }

    pub fn blocked(&self) -> bool {
        self.recovery.is_some()
            || self.approval.is_some()
            || self.question.is_some()
            || !self.children.is_empty()
    }

    pub fn questions(&self, items: &mut Vec<Item>) {
        if let Some((_, text)) = &self.question {
            items.push(Item::Notice(text.clone()));
        }
        for child in &self.children {
            if let ChildReview::Questions { questions, .. } = &child.review {
                items.push(Item::Notice(format!(
                    "子任务 {}\n{}",
                    child.task,
                    question_text(questions)
                )));
            }
        }
    }

    fn child(&self) -> Option<usize> {
        self.children
            .iter()
            .position(|child| matches!(child.review, ChildReview::Approval { .. }))
    }

    pub fn publish(&mut self, controller: bool) -> Option<(u64, String)> {
        self.changed = false;
        self.shown = None;
        if !controller {
            return None;
        }
        let text = if let Some((_, text)) = &self.recovery {
            text.clone()
        } else if let Some(approval) = &self.approval {
            approval.text.clone()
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
            format!("子任务 {}\n{}", child.task, details(label, reason, review))
        };
        self.nonce = self.nonce.checked_add(1)?;
        self.shown = Some(self.nonce);
        Some((self.nonce, text))
    }

    pub fn answer(&mut self, nonce: u64, allow: bool) -> Option<Action> {
        if self.changed || self.shown != Some(nonce) {
            return None;
        }
        self.shown = None;
        self.changed = true;
        let decision = if allow {
            ApprovalDecision::Approve
        } else {
            ApprovalDecision::Deny
        };
        Some(if let Some((request, _)) = self.recovery.take() {
            Action::ConfirmRecovery {
                request,
                proceed: allow,
            }
        } else if let Some(approval) = self.approval.take() {
            if let Some(session_id) = approval.confirmation_session {
                Action::AnswerConfirmation {
                    session_id,
                    request_id: approval.key.request_id,
                    allow,
                }
            } else {
                Action::DecideApproval {
                    key: approval.key,
                    decision,
                }
            }
        } else {
            let child = self.children.remove(self.child()?);
            let ChildReview::Approval { review, .. } = child.review else {
                return None;
            };
            Action::RespondToChild {
                task: child.task,
                response: ChildResponse::Approval {
                    key: review.key,
                    decision,
                },
            }
        })
    }
}
