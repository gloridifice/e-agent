use super::*;
use e_runtime::shared_session::{SubmissionPhase, WithdrawalReview};

pub(super) struct Edit {
    submission: u64,
    original: String,
    editor: Entity<TextareaState>,
}

impl Edit {
    pub(super) fn current(&self, chat: &Chat) -> bool {
        chat.queue
            .iter()
            .any(|q| q.id == self.submission && q.editable() && q.text == self.original)
    }
}

impl Mobile {
    pub(super) fn queued(&self, chat: &Chat, w: &Window, cx: &mut Context<Self>) -> Vec<Div> {
        let mut rows = vec![];
        for entry in chat.queue.iter().filter(|q| q.record.is_none()) {
            let phase = match entry.phase {
                SubmissionPhase::Queued => "Queued",
                SubmissionPhase::Waiting => "Waiting",
                SubmissionPhase::Interrupting => "Interrupting",
                SubmissionPhase::Preparing => "Preparing",
                SubmissionPhase::Configuring => "Configuring",
                SubmissionPhase::Steering => "Steering",
                SubmissionPhase::CancellingSteer => "Canceling steering",
                SubmissionPhase::Dispatched => "Dispatched",
                SubmissionPhase::Failed => "Failed",
                SubmissionPhase::Uncertain => "Delivery unknown",
            };
            let timing = if entry.delivery == PromptDelivery::Asap {
                "Steering"
            } else {
                "After turn"
            };
            let submission = entry.id;
            let c = theme::colors(cx);
            let label = if phase == timing {
                timing.to_owned()
            } else {
                format!("{timing} · {phase}")
            };
            let mut header = row().gap(px(4.)).child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(caption(label, cx).text_size(px(13.)).when(
                        matches!(
                            entry.phase,
                            SubmissionPhase::Failed | SubmissionPhase::Uncertain
                        ),
                        |v| v.text_color(rgb(c.warning)),
                    ))
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(21.))
                            .child(entry.text.clone()),
                    ),
            );
            if entry.editable() {
                let original = entry.text.clone();
                header = header.child(
                    icon(
                        ("edit", submission),
                        "Edit queued message",
                        Glyph::Pencil,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        let editor = cx.new(|cx| {
                            TextareaState::new(w, cx)
                                .auto_grow(2, 5)
                                .submit_on_enter(false)
                        });
                        editor.update(cx, |s, cx| {
                            s.set_value(original.clone(), w, cx);
                            s.focus(w, cx);
                        });
                        w.request_virtual_keyboard();
                        this.reader.actions.editing = Some(Edit {
                            submission,
                            original: original.clone(),
                            editor,
                        });
                        cx.notify();
                    })),
                );
            }
            if !matches!(
                entry.phase,
                SubmissionPhase::Configuring
                    | SubmissionPhase::Dispatched
                    | SubmissionPhase::Uncertain
                    | SubmissionPhase::CancellingSteer
            ) {
                header = header.child(
                    action(("withdraw", submission), "Withdraw", cx)
                        .text_size(px(14.))
                        .text_color(rgb(c.error))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(entry) = this
                                .reader
                                .chat
                                .as_ref()
                                .and_then(|chat| chat.queue.iter().find(|q| q.id == submission))
                            {
                                this.act(entry.withdrawal(), cx);
                            }
                        })),
                );
            }
            let t = self.reader.motion.queue(submission, w, cx);
            rows.push(
                group(cx)
                    .relative()
                    .top(px(8. * (1. - t)))
                    .opacity(t)
                    .child(header),
            );
        }
        rows
    }

    pub(in crate::app::reader) fn confirm_withdrawal(
        &mut self,
        review: WithdrawalReview,
        cx: &mut Context<Self>,
    ) {
        self.act(
            Action::WithdrawAsap {
                submission: review.submission,
                confirmation: Some(review.token),
            },
            cx,
        );
    }

    pub(super) fn withdrawal_review(&self, review: WithdrawalReview, cx: &Context<Self>) -> Div {
        column().flex_none().p(px(16.)).gap(px(10.))
            .child(heading(format!("Withdraw all {} Steering messages?", review.count)))
            .child(format!("{} can only withdraw these messages together. After turn messages will stay queued.", review.agent.display_name()))
            .child(row().justify_between()
                .child(button("keep-steering", "Keep queued", cx).on_click(cx.listener(|this, _, _, cx| {
                    this.reader.actions.withdrawal = None;
                    cx.notify();
                })))
                .child(danger("withdraw-all", "Withdraw all", cx).on_click(cx.listener(move |this, _, _, cx| {
                    if this.reader.actions.withdrawal.take() == Some(review) {
                        this.confirm_withdrawal(review, cx);
                    }
                }))))
    }

    pub(super) fn edit_queued(&self, edit: &Edit, cx: &mut Context<Self>) -> Div {
        column()
            .flex_none()
            .p(px(12.))
            .gap(px(8.))
            .child(heading("Edit queued message"))
            .child(
                input::multiline(&edit.editor, cx).child(
                    input::embedded_textarea(&edit.editor)
                        .aria_label("Edit queued prompt")
                        .min_h(px(64.)),
                ),
            )
            .child(
                row()
                    .gap(px(10.))
                    .justify_end()
                    .child(button("cancel-edit", "Cancel", cx).on_click(cx.listener(
                        |this, _, w, cx| {
                            dismiss(w, cx);
                            this.reader.actions.editing = None;
                            cx.notify();
                        },
                    )))
                    .child(
                        primary("save", "Save", cx).on_click(cx.listener(|this, _, w, cx| {
                            let Some(edit) = &this.reader.actions.editing else {
                                return;
                            };
                            let text = edit.editor.read(cx).text().to_string();
                            if text.trim().is_empty() {
                                this.notice = Some("Enter a message or remove it from the queue.");
                                cx.notify();
                                return;
                            }
                            dismiss(w, cx);
                            if text == edit.original {
                                this.reader.actions.editing = None;
                                cx.notify();
                            } else {
                                this.act(
                                    Action::EditQueuedPrompt {
                                        submission: edit.submission,
                                        expected: edit.original.clone(),
                                        text,
                                    },
                                    cx,
                                );
                            }
                        })),
                    ),
            )
    }
}
