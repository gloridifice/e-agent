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
    pub timing: bool,
    pub asap: bool,
    pub files: Vec<File>,
    pub stopping: bool,
    pub mentions: mentions::Mentions,
    picking: Option<Task<()>>,
    editing: Option<queue::Edit>,
    review_generation: u64,
    answers: HashMap<(usize, usize), QuestionAnswer>,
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
        if !has_work(chat) {
            self.stopping = false;
            self.timing = false;
            self.asap = false;
        }
        if let Some(old) = previous
            && (old.review != chat.review || old.children != chat.children)
        {
            self.review_generation += 1;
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

    pub(super) fn attachments(&self, cx: &Context<Self>) -> impl IntoElement {
        let files = &self.reader.actions.files;
        let c = theme::colors(cx);
        let mut list = column()
            .id("attached-files")
            .overflow_y_scroll()
            .px(px(16.))
            .pb(px(16.))
            .child(
                group(cx)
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
                        option("paste", Glyph::ClipboardPaste, "Attach clipboard text", cx)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(text) =
                                    cx.read_from_clipboard().and_then(|item| item.text())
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
                            })),
                    ),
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

    pub(super) fn delivery(&self, cx: &Context<Self>) -> Div {
        let mut list = column().p(px(16.));
        for (asap, label) in [
            (false, "After the current turn"),
            (true, "As soon as possible"),
        ] {
            let selected = self.reader.actions.asap == asap;
            list = list.child(
                target(label, label, cx)
                    .aria_selected(selected)
                    .justify_between()
                    .child(label)
                    .when(selected, |v| {
                        v.child(glyph(Glyph::Check, 18.).text_color(rgb(theme::colors(cx).accent)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.reader.actions.asap = asap;
                        this.reader.actions.timing = false;
                        cx.notify();
                    })),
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
        if p.stopping && has_work(chat) {
            return area.child(self.stop_confirmation(cx));
        }
        if let Some(edit) = &p.editing {
            return area.child(self.edit_queued(edit, cx));
        }
        if p.mentions.open() {
            area = area.child(self.paths(limit, cx));
        } else if chat.review.is_some()
            || !chat.children.is_empty()
            || chat.queue.iter().any(|q| q.record.is_none())
        {
            let mut strip = column()
                .flex_none()
                .id(("conversation-requests", p.review_generation))
                .max_h(limit)
                .overflow_y_scroll()
                .px(px(16.))
                .border_t_1()
                .border_color(rgb(theme::colors(cx).surface));
            if let Some(review) = &chat.review {
                strip = strip.child(self.review(0, None, review, cx));
            }
            for (i, child) in chat.children.iter().enumerate() {
                strip =
                    strip.child(self.review(i + 1, Some(child.task.clone()), &child.review, cx));
            }
            area = area.child(strip.children(self.queued(chat, cx)));
        }
        area.child(self.composer(chat, cx))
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
