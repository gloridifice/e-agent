use super::*;
use std::time::Duration;

mod fragment;
use fragment::Fragment;

#[derive(Default)]
pub(in crate::app::reader) struct Mentions {
    generation: u64,
    active: Option<Fragment>,
    dismissed: Option<Fragment>,
    debounce: Option<Task<()>>,
    rows: Vec<String>,
    status: Option<&'static str>,
}

impl Mentions {
    pub(super) fn open(&self) -> bool {
        self.active.is_some()
    }

    pub(in crate::app::reader) fn close(&mut self) {
        self.dismissed = self.active.take();
        self.clear_results();
    }

    fn clear_results(&mut self) {
        self.debounce = None;
        self.rows.clear();
    }

    pub(in crate::app::reader) fn receive(&mut self, id: u64, rows: Option<Vec<String>>) {
        if id != self.generation || !self.open() {
            return;
        }
        self.status = match &rows {
            None => Some("Project files unavailable."),
            Some(rows) if rows.is_empty() => Some("No matching files or folders."),
            _ => None,
        };
        self.rows = rows.unwrap_or_default();
    }
}

fn fragment(
    editor: &Entity<TextareaState>,
    w: &mut Window,
    cx: &mut Context<Mobile>,
) -> Option<Fragment> {
    editor.update(cx, |s, cx| {
        if !s.selected_range().is_empty() || s.marked_text_range(w, cx).is_some() {
            return None;
        }
        Fragment::at(&s.value(), s.cursor())
    })
}

impl Mobile {
    pub(in crate::app::reader) fn composer_changed(
        &mut self,
        editor: Entity<TextareaState>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = &mut self.reader;
        if r.composer != editor || !r.chat.as_ref().is_some_and(|chat| chat.controller) {
            return;
        }
        cx.notify();
        if !editor.read(cx).focus_handle(cx).is_focused(w)
            || r.pending.is_some()
            || r.actions.visible
            || r.choosing.is_some()
        {
            return;
        }
        let query = fragment(&editor, w, cx);
        let mentions = &mut r.actions.mentions;
        if mentions.dismissed.is_some() && mentions.dismissed == query {
            return;
        }
        mentions.dismissed = None;
        if mentions.active == query {
            return;
        }
        mentions.clear_results();
        mentions.active = query;
        let Some(query) = &mentions.active else {
            return;
        };
        let Some(tx) = r.ops.clone() else {
            return;
        };
        mentions.generation += 1;
        let id = mentions.generation;
        let needle = query.needle.clone();
        mentions.status = Some("Searching…");
        mentions.debounce = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(130))
                .await;
            let _ = tx.send(Op::Complete(id, needle)).await;
        }));
    }

    pub(super) fn paths(&self, limit: Pixels, cx: &mut Context<Self>) -> Div {
        let r = &self.reader;
        let m = &r.actions.mentions;
        let id = m.generation;
        let mut list = column()
            .id(("paths", id))
            .flex_none()
            .max_h(limit - px(44.))
            .overflow_y_scroll();
        if let Some(status) = m.status {
            list = list.child(caption(status, cx).py(px(10.)));
        }
        for (i, path) in m.rows.iter().enumerate() {
            let path = path.clone();
            let symbol = if path.ends_with('/') {
                Glyph::FolderOpen
            } else {
                Glyph::File
            };
            list = list.child(
                option(("path", i), symbol, path.clone(), cx).on_click(cx.listener(
                    move |this, _, w, cx| {
                        let r = &mut this.reader;
                        let m = &mut r.actions.mentions;
                        if m.generation != id || !r.chat.as_ref().is_some_and(|c| c.controller) {
                            return;
                        }
                        let Some(query) =
                            fragment(&r.composer, w, cx).filter(|q| m.active.as_ref() == Some(q))
                        else {
                            return;
                        };
                        m.close();
                        r.composer.update(cx, |s, cx| {
                            let (value, cursor) = query.replacement(&s.value(), &path);
                            s.set_selected_range(query.range, cx);
                            s.replace(value, w, cx);
                            s.set_selected_range(cursor..cursor, cx);
                            s.focus(w, cx);
                        });
                        w.request_virtual_keyboard();
                        cx.notify();
                    },
                )),
            );
        }
        column()
            .flex_none()
            .mx(px(16.))
            .child(
                row()
                    .child(
                        caption(
                            format!("Project files · {}", r.project.as_ref().unwrap().label),
                            cx,
                        )
                        .flex_1()
                        .truncate(),
                    )
                    .child(
                        icon("close-paths", "Close suggestions", Glyph::Close, cx).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.reader.actions.mentions.close();
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(list)
    }
}
