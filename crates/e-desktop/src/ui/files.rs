use super::composer::Snapshot;
use super::*;
use crate::{
    attachments::{self, File},
    desktop::Chat,
};
use std::rc::Rc;
use yummy_gpui::kit::component::input::{InlineToken, InputContent};

pub(super) fn reference(token: &InlineToken) -> Option<u64> {
    token.id().strip_prefix("attachment:")?.parse().ok()
}

impl Desktop {
    pub(super) fn reserve_attachment(
        &mut self,
        k: Key,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Option<(u64, Rc<()>)> {
        let c = self.chats.get_mut(&k)?;
        if c.composer.attachments.files.len() >= attachments::LIMIT {
            c.session.error = Some(format!(
                "{} {}",
                tr("附件数量上限：", "Attachment limit:"),
                attachments::LIMIT
            ));
            cx.notify();
            return None;
        }
        c.composer.attachments.next += 1;
        let id = c.composer.attachments.next;
        if !self.insert_reference(k, id, w, cx) {
            return None;
        }
        let draft = &mut self.chats.get_mut(&k)?.composer.attachments;
        let import = Rc::new(());
        draft.imports.insert(id, import.clone());
        draft.files.insert(id, None);
        Some((id, import))
    }

    fn insert_reference(&mut self, k: Key, id: u64, w: &mut Window, cx: &mut Cx) -> bool {
        let Some(editor) = self.chats.get(&k).and_then(|c| c.composer.editor.clone()) else {
            return false;
        };
        let inserted = editor.update(cx, |field, cx| {
            let pos = field.cursor();
            let token = InlineToken::new(format!("attachment:{id}"), format!("[#{id}]"));
            if field
                .replace_range_with_token(pos..pos, token, w, cx)
                .is_err()
            {
                return false;
            }
            field.focus(w, cx);
            true
        });
        if !inserted {
            self.error = Some(
                tr(
                    "无法插入附件引用，请先完成输入",
                    "Finish composing before inserting an attachment.",
                )
                .into(),
            );
        }
        cx.notify();
        inserted
    }

    pub(super) fn finish_attachment(
        &mut self,
        k: Key,
        (id, import): (u64, Rc<()>),
        result: Result<File, String>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(c) = self.chats.get_mut(&k) else {
            return;
        };
        // Separate drafts reuse attachment numbers; only update copies of this import.
        let matches = |draft: &attachments::Draft| {
            draft
                .imports
                .get(&id)
                .is_some_and(|pending| Rc::ptr_eq(pending, &import))
        };
        for snapshot in c
            .composer
            .input_history
            .snapshots()
            .filter(|s| matches(&s.attachments))
        {
            match &result {
                Ok(file) => {
                    snapshot.attachments.imports.remove(&id);
                    snapshot.attachments.files.insert(id, Some(file.clone()));
                }
                Err(error) => {
                    snapshot.remove_file(id);
                    c.session.error = Some(error.clone());
                }
            }
        }
        if !matches(&c.composer.attachments) {
            cx.notify();
            return;
        }
        c.composer.attachments.imports.remove(&id);
        match result {
            Ok(file) => {
                c.composer.attachments.files.insert(id, Some(file));
            }
            Err(error) => {
                c.session.error = Some(error);
                self.remove_attachment(k, id, w, cx);
            }
        }
        cx.notify();
    }

    fn remove_attachment(&mut self, k: Key, id: u64, w: &mut Window, cx: &mut Cx) {
        let Some(c) = self.chats.get_mut(&k) else {
            return;
        };
        let Some(editor) = c.composer.editor.clone() else {
            return;
        };
        let mut snapshot = Snapshot::capture(editor.read(cx), &c.composer.attachments);
        if snapshot.remove_file(id) {
            c.composer.input_history.navigation = Default::default();
            snapshot.restore(c, w, cx);
            self.refresh_completion(k, &editor, w, cx);
        } else {
            self.error = Some(tr("无法移除引用", "Cannot remove reference").into());
        }
        cx.notify();
    }
}

impl Snapshot {
    fn remove_file(&mut self, id: u64) -> bool {
        let mut text = self.content.text().to_string();
        let spans = self.content.tokens();
        let mut selection = self.selection.clone();
        let mut kept = Vec::new();
        let mut shift = 0;
        for span in spans {
            let range = span.range();
            let start = range.start - shift;
            if reference(span.token()) == Some(id) {
                text.replace_range(start..start + range.len(), "");
                for pos in [&mut selection.start, &mut selection.end] {
                    *pos -= pos.saturating_sub(start).min(range.len());
                }
                shift += range.len();
            } else {
                kept.push((start..start + range.len(), span.token().clone()));
            }
        }
        {
            // Even if all references were backspaced, undo could restore them without their card.
            let mut content = InputContent::new(text);
            for (range, token) in kept {
                let Ok(next) = content.with_token(range, token) else {
                    return false;
                };
                content = next;
            }
            self.content = content;
            self.selection = selection;
        }
        self.attachments.files.remove(&id);
        self.attachments.imports.remove(&id);
        true
    }
}

impl Desktop {
    pub(super) fn hover_file(&mut self, k: Key, id: u64, over: bool, cx: &mut Cx) {
        if let Some(c) = self.chats.get_mut(&k) {
            let hover = &mut c.composer.attachments.hover;
            if over || *hover == Some(id) {
                *hover = over.then_some(id);
                cx.notify();
            }
        }
    }
}

fn file_summary(file: &File) -> String {
    let size = if file.bytes < 1024 {
        format!("{} B", file.bytes)
    } else if file.bytes < 1024 * 1024 {
        format!("{:.1} KB", file.bytes as f64 / 1024.)
    } else {
        format!("{:.1} MB", file.bytes as f64 / 1048576.)
    };
    match file.lines {
        Some(n) => format!("{n} {} · {size}", tr("行", "lines")),
        None => size,
    }
}

fn name(file: &File) -> String {
    if file.lines.is_some() {
        return tr("粘贴文本.txt", "Pasted text.txt").into();
    }
    file.path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn badge(id: u64, cx: &Cx) -> Div {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    div()
        .px(px(5.))
        .rounded(px(radius.sm.into()))
        .bg(rgb(colors.panel).opacity(0.88))
        .text_size(type_size(12.))
        .line_height(type_size(19.))
        .text_color(rgb(colors.accent))
        .child(format!("#{id}"))
}

pub(super) fn strip(
    k: Key,
    c: &Chat,
    thumbnails: bool,
    hover: &std::collections::BTreeMap<u64, f32>,
    w: &mut Window,
    cx: &Cx,
) -> Option<Stateful<Div>> {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    let card_radius = px(f32::from(radius.xxl) / 2.);
    let mut list = row()
        .id(("draft-files", k))
        .max_h(px(144.))
        .w_full()
        .flex_wrap()
        .gap(px(7.))
        .overflow_y_scroll();
    let slots = effects::slots(
        ("draft-files-motion", k),
        c.composer
            .attachments
            .files
            .iter()
            .map(|(&id, f)| (id, f.clone())),
        true,
        w,
        cx,
    );
    if slots.is_empty() {
        return None;
    }
    for effects::SlotFrame {
        key: id,
        data: file,
        opacity,
        extent,
        active,
    } in slots
    {
        let over = hover.get(&id).copied().unwrap_or_default();
        let width = if thumbnails && file.as_ref().is_some_and(|file| file.image) {
            98.
        } else {
            156.
        };
        let mut card = column()
            .id(("attachment", id))
            .relative()
            .h(px(66.))
            .w(px(width))
            .flex_shrink_0()
            .overflow_hidden()
            .rounded(card_radius)
            .border_1()
            .border_color(mix(colors.activity, colors.accent, over))
            .bg(rgb(colors.panel))
            .text_size(type_size(12.))
            .when(active, |card| {
                card.cursor_pointer()
                    .on_hover(
                        cx.listener(move |s, over: &bool, _, cx| s.hover_file(k, id, *over, cx)),
                    )
                    .on_click(click(cx, move |s, w, cx| {
                        if s.chats
                            .get(&k)
                            .is_some_and(|c| c.composer.attachments.files.contains_key(&id))
                        {
                            s.insert_reference(k, id, w, cx);
                        }
                    }))
            });
        if let Some(file) = &file {
            if file.image && thumbnails {
                card = card.child(images::thumbnail(&file.path));
            } else {
                card = card.child(
                    column()
                        .pt(px(24.))
                        .px(px(8.))
                        .child(div().truncate().child(name(file)))
                        .child(
                            div()
                                .text_color(rgb(colors.text_secondary))
                                .truncate()
                                .child(file_summary(file)),
                        ),
                );
            }
            if file.image && active {
                let path = file.path.clone();
                let (view, over) =
                    w.with_element_namespace(k, |w| interactive(("view-image", id), w, cx));
                card = card.child(
                    view.absolute()
                        .bottom(px(3.))
                        .right(px(3.))
                        .text_color(mix(colors.text_secondary, colors.accent, over))
                        .rounded(px(radius.sm.into()))
                        .bg(rgb(colors.panel).opacity(0.88))
                        .size(px(20.))
                        .justify_center()
                        .aria_label(tr("查看原图", "View image"))
                        .child(glyph(Glyph::Maximize, 13.))
                        .on_click(click(cx, move |s, w, cx| s.open_image(path.clone(), w, cx))),
                );
            }
            if active {
                let (remove, over) =
                    w.with_element_namespace(k, |w| interactive(("remove-file", id), w, cx));
                card = card.child(
                    remove
                        .absolute()
                        .top(px(3.))
                        .right(px(3.))
                        .rounded(px(radius.sm.into()))
                        .bg(rgb(colors.panel).opacity(0.88))
                        .size(px(20.))
                        .justify_center()
                        .text_color(mix(colors.text_secondary, colors.error, over))
                        .aria_label(tr("移除附件", "Remove attachment"))
                        .child(glyph(Glyph::Close, 12.))
                        .on_click(click(cx, move |s, w, cx| s.remove_attachment(k, id, w, cx))),
                );
            }
        } else {
            card = card
                .justify_center()
                .items_center()
                .child(tr("正在添加…", "Importing…"));
        }
        list = list.child(
            div()
                .flex_none()
                .w(px(width * extent))
                .h(px(66. * extent))
                .overflow_hidden()
                .opacity(opacity)
                .child(card.child(badge(id, cx).absolute().top(px(3.)).left(px(4.)))),
        );
    }
    Some(list)
}

pub(crate) fn sent_cards(
    cards: &[attachments::Card],
    thumbnails: bool,
    w: &mut Window,
    cx: &Cx,
) -> Div {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    let mut list = row()
        .flex_wrap()
        .gap(px(6.))
        .text_size(type_size(12.))
        .line_height(type_size(20.));
    for card in cards {
        let (item, hover) = interactive(("sent-file", card.id), w, cx);
        let mut item = item
            .rounded(px(radius.md.into()))
            .max_w_full()
            .bg(rgb(colors.panel))
            .gap(px(5.))
            .p(px(4.))
            .child(badge(card.id, cx));
        if let Some(file) = &card.file {
            if file.image {
                let path = file.path.clone();
                item = item
                    .cursor_pointer()
                    .bg(mix(colors.panel, colors.activity, hover))
                    .on_click(click(cx, move |s, w, cx| s.open_image(path.clone(), w, cx)));
            }
            if file.image && thumbnails {
                item = item.child(
                    div()
                        .w(px(72.))
                        .h(px(48.))
                        .rounded(px(radius.sm.into()))
                        .overflow_hidden()
                        .child(images::thumbnail(&file.path)),
                );
            } else {
                item = item.child(div().max_w(px(150.)).truncate().child(name(file)));
            }
        } else {
            let name = card.path.file_name().unwrap_or_default().to_string_lossy();
            item = item.child(
                div()
                    .max_w(px(190.))
                    .truncate()
                    .text_color(rgb(colors.text_secondary))
                    .child(format!("{} · {name}", tr("文件不可用", "Unavailable"))),
            );
        }
        list = list.child(item);
    }
    list
}
