use super::*;
use e_runtime::{
    ApprovalAction, ApprovalDecision, ApprovalScope,
    shared_session::{ChildResponse, ChildReview},
};

impl Mobile {
    pub(super) fn review(
        &self,
        idx: usize,
        task: Option<String>,
        review: &ChildReview,
        cx: &mut Context<Self>,
    ) -> Div {
        let owner = task.as_ref().map_or_else(
            || "Main agent".to_owned(),
            |task| format!("Subtask · {task}"),
        );
        let mut card = group(cx).gap(px(8.));
        match review {
            ChildReview::Approval {
                label,
                reason,
                review,
            } => {
                card = card.child(caption(format!("Approval · {owner}"), cx));
                if review.scope != ApprovalScope::Once || !review.is_reviewable(label) {
                    return card.child("Review on the host.");
                }
                card = card
                    .child(heading(label.clone()))
                    .when(!reason.trim().is_empty(), |v| v.child(reason.clone()))
                    .child(caption(
                        match review.action {
                            ApprovalAction::Command => "Command · Once",
                            ApprovalAction::FileChange => "File change · Once",
                            ApprovalAction::Permission => "Permission · Once",
                        },
                        cx,
                    ))
                    .when_some(review.reason.clone(), |p, r| p.child(caption(r, cx)));
                for field in &review.fields {
                    card = card.child(
                        column()
                            .flex_none()
                            .child(caption(field.label.clone(), cx))
                            .child(field.value.clone()),
                    );
                }
                let mut buttons = row().flex_none().justify_end().gap(px(10.));
                for (name, decision) in [
                    ("Deny", ApprovalDecision::Deny),
                    ("Allow once", ApprovalDecision::Approve),
                ] {
                    let key = review.key.clone();
                    let task = task.clone();
                    let choice = if decision == ApprovalDecision::Deny {
                        danger((name, idx), name, cx)
                    } else {
                        primary((name, idx), name, cx)
                    };
                    buttons = buttons.child(choice.on_click(cx.listener(move |this, _, w, cx| {
                        dismiss(w, cx);
                        let key = key.clone();
                        this.act(
                            match task.clone() {
                                Some(task) => Action::RespondToChild {
                                    task,
                                    response: ChildResponse::Approval { key, decision },
                                },
                                None => Action::DecideApproval { key, decision },
                            },
                            cx,
                        );
                    })));
                }
                card.child(buttons)
            }
            ChildReview::Questions {
                request_id,
                session_id,
                questions,
            } => {
                card = card.child(caption(format!("Questions · {owner}"), cx));
                let mut answers = Vec::new();
                for (q, question) in questions.iter().enumerate() {
                    card = card.child(heading(question.question.clone()));
                    let key = (idx, q);
                    let multi = question.multi_select;
                    let id = question.id.clone();
                    let panel = &self.reader.actions;
                    let answer = panel.answers.get(&key);
                    if multi {
                        card = card.child(caption("Select all that apply", cx));
                    }
                    for (j, item) in question.options.iter().flatten().enumerate() {
                        let label = item.label.clone();
                        let id = id.clone();
                        let selected = answer.is_some_and(|a| a.selected.contains(&label));
                        let symbol = if selected {
                            Glyph::CircleCheck
                        } else {
                            Glyph::Square
                        };
                        card = card
                            .child(
                                option(
                                    SharedString::from(format!("answer-{idx}-{q}-{j}")),
                                    symbol,
                                    label.clone(),
                                    cx,
                                )
                                .on_click(cx.listener(
                                    move |this, _, w, cx| {
                                        dismiss(w, cx);
                                        let panel = &mut this.reader.actions;
                                        panel.custom.remove(&key);
                                        let answer =
                                            panel.answers.entry(key).or_insert_with(|| {
                                                QuestionAnswer {
                                                    id: id.clone(),
                                                    selected: vec![],
                                                    custom: None,
                                                }
                                            });
                                        if !multi {
                                            answer.selected.clear();
                                        }
                                        if selected {
                                            answer.selected.retain(|v| *v != label);
                                        } else {
                                            answer.selected.push(label.clone());
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                            .when_some(item.description.clone(), |p, d| {
                                p.child(caption(d, cx).pl(px(30.)))
                            });
                    }
                    if let Some(editor) = panel.custom.get(&key) {
                        card = card.child(
                            input::multiline(editor, cx).child(
                                input::embedded_textarea(editor)
                                    .aria_label("Your answer")
                                    .min_h(px(44.)),
                            ),
                        );
                        let text = editor.read(cx).text().to_string();
                        if !text.trim().is_empty() {
                            answers.push(QuestionAnswer {
                                id,
                                selected: vec![],
                                custom: Some(text),
                            });
                        }
                    } else {
                        if let Some(answer) = answer.filter(|a| !a.selected.is_empty()) {
                            answers.push(answer.clone());
                        }
                        card = card.child(
                            action(
                                SharedString::from(format!("custom-{idx}-{q}")),
                                "Write an answer",
                                cx,
                            )
                            .on_click(cx.listener(
                                move |this, _, w, cx| {
                                    let editor = cx.new(|cx| {
                                        TextareaState::new(w, cx)
                                            .auto_grow(1, 4)
                                            .submit_on_enter(false)
                                    });
                                    cx.observe(&editor, |_, _, cx| cx.notify()).detach();
                                    editor.update(cx, |s, cx| s.focus(w, cx));
                                    w.request_virtual_keyboard();
                                    this.reader.actions.answers.remove(&key);
                                    this.reader.actions.custom.insert(key, editor);
                                    cx.notify();
                                },
                            )),
                        );
                    }
                }
                for cancel in [false, true] {
                    if !cancel && answers.len() != questions.len() {
                        continue;
                    }
                    let (task, request_id, session_id, answers) = (
                        task.clone(),
                        request_id.clone(),
                        session_id.clone(),
                        answers.clone(),
                    );
                    let choice = if cancel {
                        danger(("cancel-questions", idx), "Cancel questions", cx)
                    } else {
                        primary(("send-answers", idx), "Send answers", cx)
                    };
                    card = card.child(choice.on_click(cx.listener(move |this, _, w, cx| {
                        dismiss(w, cx);
                        let (request_id, session_id, answers) =
                            (request_id.clone(), session_id.clone(), answers.clone());
                        this.act(
                            match task.clone() {
                                Some(task) => Action::RespondToChild {
                                    task,
                                    response: if cancel {
                                        ChildResponse::CancelQuestions { request_id }
                                    } else {
                                        ChildResponse::Answers {
                                            request_id,
                                            answers,
                                        }
                                    },
                                },
                                None if cancel => Action::CancelQuestions {
                                    request_id,
                                    session_id,
                                },
                                None => Action::AnswerQuestions {
                                    request_id,
                                    session_id,
                                    answers,
                                },
                            },
                            cx,
                        );
                    })));
                }
                card
            }
        }
    }
}
