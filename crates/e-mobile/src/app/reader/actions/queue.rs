use super::*;
use e_runtime::shared_session::{SubmissionPhase, cancellable_submission};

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
    pub(super) fn queued(&self, chat: &Chat, cx: &mut Context<Self>) -> Vec<Div> {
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
            let mut header = row()
                .gap(px(6.))
                .child(caption(format!("{phase} · {timing}"), cx).flex_1());
            if entry.editable() {
                let expected = entry.text.clone();
                let original = expected.clone();
                header = header
                    .child(
                        button(("edit", submission), "Edit", cx).on_click(cx.listener(
                            move |this, _, w, cx| {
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
                            },
                        )),
                    )
                    .child(
                        danger(("remove", submission), "Remove", cx).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.act(
                                    Action::RemoveQueuedPrompt {
                                        submission,
                                        expected: expected.clone(),
                                    },
                                    cx,
                                );
                            },
                        )),
                    );
            } else if cancellable_submission(&chat.queue) == Some(submission) {
                header = header.child(
                    danger(("cancel-queued", submission), "Cancel", cx).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.act(Action::CancelQueuedPrompt { submission }, cx);
                        },
                    )),
                );
            }
            rows.push(group(cx).child(header).child(entry.text.clone()));
        }
        rows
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
