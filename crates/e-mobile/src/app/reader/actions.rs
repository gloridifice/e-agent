use super::*;
use crate::picker::{self, File};
use e_runtime::{
    ApprovalAction, ApprovalDecision, ApprovalScope, QuestionAnswer,
    prompt_queue::SubmissionPhase,
    remote_resources::{MAX_RESOURCE_BYTES, MAX_UPLOADS, UploadKind},
    shared_session::{ChildResponse, ChildReview},
};

pub(super) struct Panel {
    pub visible: bool,
    pub asap: bool,
    pub files: Vec<File>,
    pub query: Entity<InputState>,
    pub suggestions: Vec<String>,
    picking: Option<Task<()>>,
    editor: Entity<TextareaState>,
    editing: Option<(u64, String)>,
    answers: HashMap<(usize, usize), QuestionAnswer>,
}

impl Panel {
    pub fn new(w: &mut Window, cx: &mut Context<Mobile>) -> Self {
        Self {
            visible: false,
            asap: false,
            files: vec![],
            query: cx.new(|cx| InputState::new(w, cx)),
            suggestions: vec![],
            picking: None,
            editor: cx.new(|cx| {
                TextareaState::new(w, cx)
                    .auto_grow(2, 5)
                    .submit_on_enter(false)
            }),
            editing: None,
            answers: HashMap::new(),
        }
    }
    pub fn retire(&mut self) {
        self.visible = false;
        self.suggestions.clear();
        self.editing = None;
        self.answers.clear();
        self.picking = None;
    }
    pub fn reconcile(&mut self, previous: Option<&Chat>, chat: &Chat) {
        if previous.is_none_or(|p| p.review != chat.review || p.children != chat.children) {
            self.answers.clear();
        }
    }
}

fn group(cx: &App) -> Div {
    column()
        .flex_shrink_0()
        .py(px(16.))
        .gap(px(6.))
        .border_b_1()
        .border_color(rgb(theme::colors(cx).surface))
}

fn option(
    id: impl Into<ElementId>,
    symbol: Glyph,
    name: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let name = name.into();
    target(id, name.clone(), cx)
        .gap(px(12.))
        .child(glyph(symbol, 18.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(rgb(theme::colors(cx).text))
                .child(name),
        )
}

impl Mobile {
    fn add_file(&mut self, file: File, cx: &mut Context<Self>) {
        let files = &mut self.reader.actions.files;
        let total = files.iter().map(|f| f.bytes.len()).sum::<usize>() + file.bytes.len();
        if files.len() >= MAX_UPLOADS || total > MAX_RESOURCE_BYTES as usize {
            self.notice = Some("Draft attachment limit reached.");
        } else {
            files.push(file);
            self.notice = None;
        }
        cx.notify();
    }

    fn choose_file(&mut self, clipboard: bool, cx: &mut Context<Self>) {
        let selected = picker::pick(clipboard);
        self.reader.actions.picking = Some(cx.spawn(async move |this, cx| {
            let Ok(result) = selected.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Some(file)) => this.add_file(file, cx),
                    Ok(None) => (),
                    Err(error) => this.notice = Some(error),
                }
                cx.notify();
            });
        }));
    }

    fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        self.reader.actions.visible = false;
        self.write(Intent::Act(action), None, cx);
    }

    pub(super) fn actions(&self, chat: &Chat, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = &self.reader.actions;
        let c = theme::colors(cx);
        let mut list = column()
            .id("session-actions")
            .flex_1()
            .overflow_y_scroll()
            .px(px(16.))
            .pb(px(16.));
        if let Some(review) = &chat.review {
            list = list.child(self.review(0, None, review, cx));
        }
        for (i, child) in chat.children.iter().enumerate() {
            list = list.child(self.review(i + 1, Some(child.task.clone()), &child.review, cx));
        }
        if chat.queue.iter().any(|entry| entry.record.is_none()) {
            list = list.child(form::section("Queue", cx).mt(px(16.)));
        }
        for (i, entry) in chat.queue.iter().enumerate() {
            if entry.record.is_some() {
                continue;
            }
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
            let mut card = group(cx).child(caption(phase, cx));
            let submission = entry.id;
            let expected = entry.text.clone();
            if entry.editable() {
                if let Some((id, original)) = &panel.editing
                    && *id == submission
                    && *original == entry.text
                {
                    let expected = original.clone();
                    card = card
                        .child(
                            input::textarea(&panel.editor)
                                .aria_label("Edit queued prompt")
                                .min_h(px(64.)),
                        )
                        .child(
                            row()
                                .justify_end()
                                .gap(px(10.))
                                .child(button("cancel-edit", "Cancel", cx).on_click(cx.listener(
                                    |this, _, w, cx| {
                                        dismiss(w, cx);
                                        this.reader.actions.editing = None;
                                        cx.notify();
                                    },
                                )))
                                .child(primary("save", "Save", cx).on_click(cx.listener(
                                    move |this, _, w, cx| {
                                        dismiss(w, cx);
                                        let text =
                                            this.reader.actions.editor.read(cx).text().to_string();
                                        this.act(
                                            Action::EditQueuedPrompt {
                                                submission,
                                                expected: expected.clone(),
                                                text,
                                            },
                                            cx,
                                        );
                                    },
                                ))),
                        );
                    list = list.child(card);
                    continue;
                }
                let body = expected.clone();
                card = card.child(entry.text.clone()).child(
                    row()
                        .gap(px(8.))
                        .child(button(("edit", i), "Edit", cx).on_click(cx.listener(
                            move |this, _, w, cx| {
                                let p = &mut this.reader.actions;
                                p.editing = Some((submission, body.clone()));
                                p.editor
                                    .update(cx, |s, cx| s.set_value(body.clone(), w, cx));
                                cx.notify();
                            },
                        )))
                        .child(danger(("delete", i), "Remove", cx).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.act(
                                    Action::RemoveQueuedPrompt {
                                        submission,
                                        expected: expected.clone(),
                                    },
                                    cx,
                                )
                            },
                        ))),
                );
            } else {
                card = card.child(entry.text.clone());
                if e_runtime::shared_session::cancellable_submission(&chat.queue)
                    == Some(submission)
                {
                    card = card.child(
                        action(("cancel-queued", i), "Cancel queued prompt", cx)
                            .text_color(rgb(c.error))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.act(Action::CancelQueuedPrompt { submission }, cx)
                            })),
                    );
                }
            }
            list = list.child(card);
        }
        let timing = if panel.asap {
            "As soon as possible"
        } else {
            "After turn"
        };
        list = list.child(
            target("delivery", format!("Delivery: {timing}"), cx)
                .my(px(6.))
                .child(div().text_color(rgb(c.text)).child("Delivery"))
                .child(div().flex_1())
                .child(div().text_size(px(14.)).child(timing))
                .child(glyph(Glyph::RefreshCw, 14.))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reader.actions.asap = !this.reader.actions.asap;
                    cx.notify();
                })),
        );
        let mut attachments = group(cx)
            .child(form::section("Attachments", cx))
            .child(caption("Files upload only when you send the message.", cx))
            .child(
                option("file", Glyph::FolderOpen, "Choose file or image", cx)
                    .on_click(cx.listener(|this, _, _, cx| this.choose_file(false, cx))),
            )
            .child(
                option("paste-image", Glyph::Image, "Attach clipboard image", cx)
                    .on_click(cx.listener(|this, _, _, cx| this.choose_file(true, cx))),
            )
            .child(
                option("paste", Glyph::ClipboardPaste, "Attach clipboard text", cx).on_click(
                    cx.listener(|this, _, _, cx| {
                        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
                            && !text.is_empty()
                        {
                            this.add_file(
                                File {
                                    kind: UploadKind::Text,
                                    bytes: text.into_bytes().into(),
                                },
                                cx,
                            );
                        }
                    }),
                ),
            );
        for (i, file) in panel.files.iter().enumerate() {
            let (symbol, kind) = match file.kind {
                UploadKind::File => (Glyph::File, "File"),
                UploadKind::Text => (Glyph::ClipboardPaste, "Text"),
                UploadKind::Image => (Glyph::Image, "Image"),
            };
            let name = format!("{kind} #{}", i + 1);
            attachments = attachments.child(
                row()
                    .flex_none()
                    .gap(px(10.))
                    .child(glyph(symbol, 18.).text_color(rgb(c.text_secondary)))
                    .child(caption(format!("{name} · {} B", file.bytes.len()), cx).flex_1())
                    .child(
                        danger(("drop-file", i), "Remove", cx)
                            .aria_label(format!("Remove {name}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.reader.actions.files.remove(i);
                                cx.notify();
                            })),
                    ),
            );
        }
        let mut paths = group(cx)
            .child(form::section("Host files", cx))
            .child(caption(
                "Select a result to mention it in your message.",
                cx,
            ))
            .child(search(&panel.query, "Host file name", cx).mt(px(6.)))
            .child(button("find-files", "Find files", cx).on_click(cx.listener(
                |this, _, w, cx| {
                    w.blur(cx);
                    w.dismiss_virtual_keyboard();
                    let query = this.reader.actions.query.read(cx).value().to_string();
                    this.reader.actions.suggestions.clear();
                    this.op(Op::Complete(query), cx);
                },
            )));
        for (i, path) in panel.suggestions.iter().enumerate() {
            let path = path.clone();
            paths = paths.child(
                option(("host-file", i), Glyph::File, path.clone(), cx).on_click(cx.listener(
                    move |this, _, w, cx| {
                        dismiss(w, cx);
                        let draft = this.reader.composer.read(cx).text().to_string();
                        this.reader
                            .composer
                            .update(cx, |s, cx| s.set_value(format!("{draft} @{path} "), w, cx));
                        this.reader.actions.visible = false;
                        cx.notify();
                    },
                )),
            );
        }
        list.child(attachments).child(paths).when(chat.busy, |v| {
            v.child(row().justify_end().mt(px(8.)).child(
                danger("stop-session", "Stop", cx).on_click(cx.listener(|this, _, w, cx| {
                    dismiss(w, cx);
                    this.act(Action::StopAll, cx);
                })),
            ))
        })
    }

    fn review(
        &self,
        idx: usize,
        task: Option<String>,
        review: &ChildReview,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut card = group(cx).gap(px(10.)).when_some(task.clone(), |p, t| {
            p.child(caption(format!("Task · {t}"), cx))
        });
        match review {
            ChildReview::Approval {
                label,
                reason,
                review,
            } => {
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
                            .flex_shrink_0()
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
                    buttons = buttons.child(choice.on_click(cx.listener(move |this, _, _, cx| {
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
                card = card.child(buttons);
            }
            ChildReview::Questions {
                request_id,
                session_id,
                questions,
            } => {
                for (q, question) in questions.iter().enumerate() {
                    card = card.child(heading(question.question.clone()));
                    let key = (idx, q);
                    let multi = question.multi_select;
                    let id = question.id.clone();
                    for (j, answer_option) in question.options.iter().flatten().enumerate() {
                        let label = answer_option.label.clone();
                        let id = id.clone();
                        let selected = self
                            .reader
                            .actions
                            .answers
                            .get(&key)
                            .is_some_and(|a| a.selected.contains(&label));
                        card = card
                            .child(
                                option(
                                    SharedString::from(format!("answer-{idx}-{q}-{j}")),
                                    if selected {
                                        Glyph::CircleCheck
                                    } else {
                                        Glyph::Square
                                    },
                                    label.clone(),
                                    cx,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let answer =
                                            this.reader.actions.answers.entry(key).or_insert_with(
                                                || QuestionAnswer {
                                                    id: id.clone(),
                                                    selected: vec![],
                                                    custom: None,
                                                },
                                            );
                                        if !multi {
                                            answer.selected.clear();
                                        }
                                        answer.custom = None;
                                        if selected {
                                            answer.selected.retain(|v| *v != label);
                                        } else {
                                            answer.selected.push(label.clone());
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                            .when_some(answer_option.description.clone(), |p, d| {
                                p.child(caption(d, cx))
                            });
                    }
                    card = card
                        .child(
                            action(
                                SharedString::from(format!("custom-{idx}-{q}")),
                                "Use composer text as answer",
                                cx,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let text = this.reader.composer.read(cx).text().to_string();
                                    if !text.trim().is_empty() {
                                        this.reader.actions.answers.insert(
                                            key,
                                            QuestionAnswer {
                                                id: id.clone(),
                                                selected: vec![],
                                                custom: Some(text),
                                            },
                                        );
                                        cx.notify();
                                    }
                                },
                            )),
                        )
                        .when_some(
                            self.reader
                                .actions
                                .answers
                                .get(&key)
                                .and_then(|a| a.custom.clone()),
                            |p, t| p.child(t),
                        );
                }
                let answers: Vec<_> = (0..questions.len())
                    .filter_map(|q| self.reader.actions.answers.get(&(idx, q)).cloned())
                    .filter(|a| !a.selected.is_empty() || a.custom.is_some())
                    .collect();
                for cancel in [false, true] {
                    if !cancel && answers.len() != questions.len() {
                        continue;
                    }
                    let name = if cancel {
                        "Cancel questions"
                    } else {
                        "Send answers"
                    };
                    let (task, request_id, session_id, answers) = (
                        task.clone(),
                        request_id.clone(),
                        session_id.clone(),
                        answers.clone(),
                    );
                    let choice = if cancel {
                        danger((name, idx), name, cx)
                    } else {
                        primary((name, idx), name, cx)
                    };
                    card = card.child(choice.on_click(cx.listener(move |this, _, _, cx| {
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
            }
        }
        card
    }
}
