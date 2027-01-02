use super::*;
use crate::picker::{self, File};
use e_runtime::{
    QuestionAnswer,
    remote_resources::{MAX_RESOURCE_BYTES, MAX_UPLOADS, UploadKind},
};

mod mentions;
mod queue;
mod review;

#[derive(Default)]
pub(super) struct Panel {
    pub visible: bool,
    pub files: Vec<File>,
    pub stopping: bool,
    pub send_menu: Option<Point<Pixels>>,
    pub withdrawal: Option<e_runtime::shared_session::WithdrawalReview>,
    discard: Option<String>,
    pub mentions: mentions::Mentions,
    picking: Option<Task<()>>,
    editing: Option<queue::Edit>,
    review_generation: u64,
    reviewing: Option<usize>,
    collapsed: std::collections::HashSet<usize>,
    answers: HashMap<(usize, usize), Vec<String>>,
    custom: HashMap<(usize, usize), Entity<TextareaState>>,
}

impl Panel {
    pub fn retire(&mut self) {
        self.mentions.close();
        *self = Self {
            mentions: std::mem::take(&mut self.mentions),
            files: std::mem::take(&mut self.files),
            ..Self::default()
        };
    }

    pub fn reconcile(&mut self, previous: Option<&Chat>, chat: &Chat) {
        if !chat.controller {
            self.retire();
            return;
        }
        if let Some(review) = self.withdrawal {
            fn steering(chat: &Chat) -> impl Iterator<Item = u64> + '_ {
                chat.queue
                    .iter()
                    .filter(|q| q.delivery == PromptDelivery::Asap)
                    .map(|q| q.id)
            }
            if steering(chat).count() != review.count
                || !steering(chat).any(|id| id == review.submission)
                || previous.is_some_and(|old| !steering(old).eq(steering(chat)))
            {
                self.withdrawal = None;
            }
        }
        if self
            .discard
            .as_ref()
            .is_some_and(|id| !chat.tasks.iter().any(|t| &t.task == id && t.returning()))
        {
            self.discard = None;
        }
        if !has_work(chat) || approving(chat) {
            self.stopping = false;
            self.send_menu = None;
        }
        if approving(chat) {
            self.mentions.close();
            self.visible = false;
        }
        if let Some(old) = previous
            && (old.review != chat.review || old.children != chat.children)
        {
            self.review_generation += 1;
            self.reviewing = None;
            self.collapsed.clear();
            let remap = |(idx, q): (usize, usize)| {
                if idx == 0 {
                    return (old.review == chat.review).then_some((idx, q));
                }
                let child = old.children.get(idx - 1)?;
                chat.children
                    .iter()
                    .position(|c| c == child)
                    .map(|i| (i + 1, q))
            };
            self.answers = std::mem::take(&mut self.answers)
                .into_iter()
                .filter_map(|(k, answer)| Some((remap(k)?, answer)))
                .collect();
            self.custom = std::mem::take(&mut self.custom)
                .into_iter()
                .filter_map(|(k, editor)| Some((remap(k)?, editor)))
                .collect();
        }
        if let Some(edit) = &self.editing
            && !edit.current(chat)
        {
            self.editing = None;
        }
    }
}

pub(super) fn approving(chat: &Chat) -> bool {
    use e_runtime::shared_session::ChildReview;
    matches!(chat.review, Some(ChildReview::Approval { .. }))
        || chat
            .children
            .iter()
            .any(|child| matches!(child.review, ChildReview::Approval { .. }))
}

fn group(cx: &App) -> Div {
    column()
        .flex_none()
        .py(px(10.))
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

    fn choose_file(&mut self, source: picker::Source, cx: &mut Context<Self>) {
        let selected = picker::pick(source);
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

    pub(super) fn attachments(&self, cx: &Context<Self>) -> impl IntoElement {
        let files = &self.reader.actions.files;
        let c = theme::colors(cx);
        use e_native_ui::components::surface::Surface;
        use picker::Source;
        let mut choices = row().items_start().mt(px(12.));
        for (source, symbol, label) in [
            (Source::Photo, Glyph::Image, "Image"),
            (Source::Clipboard, Glyph::ClipboardPaste, "Clipboard image"),
            (Source::File, Glyph::Paperclip, "File"),
        ] {
            choices = choices.child(
                target(label, label, cx)
                    .flex_1()
                    .min_w_0()
                    .flex_col()
                    .items_center()
                    .text_center()
                    .text_size(px(14.))
                    .text_color(rgb(c.text))
                    .active(move |s| s.text_color(rgb(c.accent)))
                    .child(
                        row()
                            .size(px(72.))
                            .rounded(px(20.))
                            .justify_center()
                            .raised(cx)
                            .child(glyph(symbol, 30.).text_color(rgb(c.accent))),
                    )
                    .child(div().max_w_full().child(label))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_file(source, cx))),
            );
        }
        let mut list = column()
            .id("attached-files")
            .overflow_y_scroll()
            .px(px(16.))
            .pb(px(16.))
            .child(
                group(cx)
                    .child(caption("Files upload only when you send the message.", cx))
                    .border_b_0()
                    .child(choices),
            );
        if !files.is_empty() {
            list = list.child(form::section("Attached to this draft", cx).mt(px(16.)));
        }
        for (i, file) in files.iter().enumerate() {
            let (symbol, kind) = match file.kind {
                UploadKind::File => (Glyph::File, "File"),
                UploadKind::Text => (Glyph::ClipboardPaste, "Text"),
                UploadKind::Image => (Glyph::Image, "Image"),
            };
            let name = format!("{kind} #{}", i + 1);
            list = list.child(
                row()
                    .flex_none()
                    .gap(px(10.))
                    .mt(px(8.))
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
        list
    }

    fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        if self
            .reader
            .chat
            .as_ref()
            .is_some_and(|chat| chat.controller)
        {
            self.write(Intent::Act(action), None, cx);
        }
    }

    pub(super) fn compose_area(&self, chat: &Chat, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = &self.reader.actions;
        let inset = w.insets().effective();
        let available = w.viewport_size().height - inset.top - inset.bottom - px(50.);
        let limit = (available * 0.42).clamp(px(104.), px(340.));
        let mut area = column().flex_none();
        if let Some(review) = p.withdrawal {
            return area.child(self.withdrawal_review(review, cx));
        }
        if p.stopping && has_work(chat) {
            return area.child(self.stop_confirmation(cx));
        }
        if let Some(edit) = &p.editing {
            return area.child(self.edit_queued(edit, cx));
        }
        let approval = approving(chat);
        if !approval && p.mentions.open() {
            area = area.child(self.paths(limit, cx));
        } else if chat.review.is_some()
            || !chat.children.is_empty()
            || !chat.tasks.is_empty()
            || chat.queue.iter().any(|q| q.record.is_none())
        {
            let mut strip = column()
                .flex_none()
                .id(("conversation-requests", p.review_generation))
                .max_h(if approval {
                    (available * 0.85).max(px(104.))
                } else {
                    limit
                })
                .overflow_y_scroll()
                .px(px(16.))
                .when(!approval, |v| {
                    v.border_t_1().border_color(rgb(theme::colors(cx).surface))
                });
            if let Some(review) = &chat.review {
                strip = strip.child(self.review(0, None, review, cx));
            }
            for (i, child) in chat.children.iter().enumerate() {
                strip =
                    strip.child(self.review(i + 1, Some(child.task.clone()), &child.review, cx));
            }
            area = area.child(
                strip
                    .children(self.queued(chat, w, cx))
                    .children(self.task_rows(chat, cx)),
            );
        }
        area.when(!approval, |v| v.child(self.composer(chat, cx)))
    }

    fn task_rows(&self, chat: &Chat, cx: &Context<Self>) -> Vec<Div> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        chat.tasks
            .iter()
            .enumerate()
            .map(|(i, task)| {
                let kind = if task.command { "Command" } else { "Task" };
                let state = if task.returning() {
                    if chat.callbacks_paused {
                        "Return paused"
                    } else {
                        "Return queued"
                    }
                } else if task.retrying {
                    "Retrying"
                } else {
                    "Running"
                };
                let elapsed = e_runtime::format_duration_ms(
                    task.finished_unix_ms
                        .unwrap_or(now)
                        .saturating_sub(task.started_unix_ms),
                );
                let mut line = row()
                    .flex_none()
                    .gap(px(8.))
                    .min_h(px(44.))
                    .child(glyph(
                        if task.command {
                            Glyph::Terminal
                        } else {
                            Glyph::Workflow
                        },
                        16.,
                    ))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .truncate()
                                    .child(task_name(kind, &task.task)),
                            )
                            .child(caption(format!("{state} · {elapsed}"), cx).text_size(px(13.))),
                    );
                if task.returning() {
                    let id = task.task.clone();
                    let confirm = self.reader.actions.discard.as_ref() == Some(&id);
                    if confirm {
                        line = line.child(action(("keep-result", i), "Keep", cx).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.reader.actions.discard = None;
                                cx.notify();
                            }),
                        ));
                    }
                    let discard = if confirm {
                        danger(("confirm-discard", i), "Discard", cx)
                    } else {
                        action(("discard-result", i), "Discard", cx)
                            .text_color(rgb(theme::colors(cx).error))
                    };
                    line = line.child(discard.on_click(cx.listener(move |this, _, _, cx| {
                        if confirm && this.reader.actions.discard.as_ref() == Some(&id) {
                            this.reader.actions.discard = None;
                            this.act(Action::DiscardCallback { task: id.clone() }, cx);
                        } else {
                            this.reader.actions.discard = Some(id.clone());
                            cx.notify();
                        }
                    })));
                }
                if self.reader.actions.discard.as_ref() == Some(&task.task) {
                    group(cx)
                        .child(caption(
                            "Discard this result without sending it to the agent?",
                            cx,
                        ))
                        .child(line)
                } else {
                    line
                }
            })
            .collect()
    }

    fn stop_confirmation(&self, cx: &mut Context<Self>) -> Div {
        column()
            .flex_none()
            .p(px(16.))
            .gap(px(10.))
            .child(heading("Stop this conversation?"))
            .child("Interrupt the current task and its subtasks, and cancel queued messages.")
            .child(
                row()
                    .gap(px(10.))
                    .justify_between()
                    .child(danger("stop-all", "Stop all", cx).on_click(cx.listener(
                        |this, _, _, cx| {
                            if std::mem::take(&mut this.reader.actions.stopping)
                                && this.reader.chat.as_ref().is_some_and(has_work)
                            {
                                this.act(Action::StopAll, cx);
                            }
                        },
                    )))
                    .child(
                        button("keep-running", "Keep running", cx).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.reader.actions.stopping = false;
                                cx.notify();
                            },
                        )),
                    ),
            )
    }
}
