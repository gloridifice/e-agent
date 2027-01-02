use super::*;
use e_native_ui::components::surface::Surface;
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
            |task| task_name("Subtask", task),
        );
        let mut card = group(cx).gap(px(8.));
        match review {
            ChildReview::Approval {
                label,
                reason,
                review,
            } => {
                card = column()
                    .flex_none()
                    .composer(cx)
                    .p(px(14.))
                    .my(px(6.))
                    .gap(px(8.))
                    .child(caption(format!("Approval · {owner}"), cx));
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
                    buttons = buttons.child(choice.flex_1().on_click(cx.listener(
                        move |this, _, w, cx| {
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
                        },
                    )));
                }
                card.child(buttons)
            }
            ChildReview::Questions {
                request_id,
                session_id,
                questions,
            } => {
                let panel = &self.reader.actions;
                let reviewing = panel.reviewing == Some(idx);
                let collapsed = panel.collapsed.contains(&idx);
                card = card.child(
                    row()
                        .justify_between()
                        .child(caption(format!("Questions · {owner}"), cx).flex_1())
                        .child(
                            action(
                                ("toggle-questions", idx),
                                if collapsed { "Expand" } else { "Collapse" },
                                cx,
                            )
                            .on_click(cx.listener(
                                move |this, _, w, cx| {
                                    dismiss(w, cx);
                                    let collapsed = &mut this.reader.actions.collapsed;
                                    if !collapsed.remove(&idx) {
                                        collapsed.insert(idx);
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                );
                if collapsed {
                    return card;
                }
                if idx == 0 && self.reader.chat.as_ref().is_some_and(|chat| chat.follow_up) {
                    card = card.child(caption("Your answers will be sent as a follow-up.", cx));
                }
                let mut answers = Vec::new();
                for (q, question) in questions.iter().enumerate() {
                    card = card.child(heading(question.question.clone()));
                    let key = (idx, q);
                    let multi = question.multi_select;
                    let answer = panel.answers.get(&key);
                    let custom = panel
                        .custom
                        .get(&key)
                        .map(|editor| editor.read(cx).text().to_string())
                        .filter(|s| !s.trim().is_empty());
                    let selected = answer.cloned().unwrap_or_default();
                    if !selected.is_empty() || custom.is_some() {
                        if reviewing {
                            let summary = selected
                                .iter()
                                .chain(custom.iter())
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(" · ");
                            card = card.child(caption(summary, cx));
                        }
                        answers.push(QuestionAnswer {
                            id: question.id.clone(),
                            selected,
                            custom,
                        });
                    }
                    if reviewing {
                        continue;
                    }
                    if multi {
                        card = card.child(caption("Select all that apply", cx));
                    }
                    for (j, item) in question.options.iter().flatten().enumerate() {
                        let label = item.label.clone();
                        let selected = answer.is_some_and(|a| a.contains(&label));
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
                                    if item.recommended {
                                        format!("{label} · Recommended")
                                    } else {
                                        label.clone()
                                    },
                                    cx,
                                )
                                .on_click(cx.listener(
                                    move |this, _, w, cx| {
                                        dismiss(w, cx);
                                        let panel = &mut this.reader.actions;
                                        let answer = panel.answers.entry(key).or_default();
                                        if selected {
                                            answer.retain(|v| *v != label);
                                        } else {
                                            if !multi {
                                                answer.clear();
                                            }
                                            answer.push(label.clone());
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
                    } else if question.allow_other
                        || question.options.as_ref().is_none_or(Vec::is_empty)
                    {
                        card = card.child(
                            action(
                                SharedString::from(format!("custom-{idx}-{q}")),
                                if question.options.as_ref().is_some_and(|v| !v.is_empty()) {
                                    "Other / Note"
                                } else {
                                    "Write an answer"
                                },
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
                                    this.reader.actions.custom.insert(key, editor);
                                    cx.notify();
                                },
                            )),
                        );
                    }
                }
                let complete = !questions.is_empty() && answers.len() == questions.len();
                if questions.len() > 1 && complete {
                    card = card.child(
                        button(
                            ("review-answers", idx),
                            if reviewing {
                                "Edit answers"
                            } else {
                                "Review answers"
                            },
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, w, cx| {
                            dismiss(w, cx);
                            this.reader.actions.reviewing = (!reviewing).then_some(idx);
                            cx.notify();
                        })),
                    );
                }
                let mut controls = row().flex_none().justify_end().gap(px(12.));
                for cancel in [true, false] {
                    if !cancel && (!complete || (questions.len() > 1 && !reviewing)) {
                        continue;
                    }
                    let (task, request_id, session_id, answers) = (
                        task.clone(),
                        request_id.clone(),
                        session_id.clone(),
                        answers.clone(),
                    );
                    let choice = if cancel {
                        action(("cancel-questions", idx), "Cancel", cx)
                            .aria_label("Cancel questions")
                            .text_color(rgb(theme::colors(cx).text_secondary))
                    } else {
                        primary(("send-answers", idx), "Send answers", cx)
                    };
                    controls =
                        controls.child(choice.on_click(cx.listener(move |this, _, w, cx| {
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
                card.child(controls)
            }
        }
    }
}
