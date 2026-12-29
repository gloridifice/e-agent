use super::composer::Snapshot;
use super::images::deck::{CardArt, HEIGHT, Sheet, WIDTH};
use super::*;
use crate::{
    attachments::{self, Card, Draft, File},
    settings::AttachmentStyle,
};
use std::{rc::Rc, sync::Arc};
use yummy_gpui::kit::{
    base::ElementExt,
    component::input::{InlineToken, InputContent},
};

mod document;
mod peek;
pub(super) use document::status_file;
pub(crate) use peek::AttachmentPeek;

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
            self.input_error(
                k,
                format!(
                    "{} {}",
                    tr("附件数量上限：", "Attachment limit:"),
                    attachments::LIMIT
                ),
            );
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

    fn attachment_context(&mut self, target: &peek::Target, w: &mut Window, cx: &mut Cx) {
        let card = &target.card;
        let draft = target.draft;
        let mut rows = self.peek_menu(target, w, cx);
        let path = card.path.clone();
        if let Some(file) = &card.file
            && (target.document.is_none() || file.clipboard.is_some())
        {
            if file.image {
                let original = file.clone();
                rows.push(Entry::new(
                    tr("查看原图", "View image"),
                    move |s, w, cx| s.open_attachment(original.clone(), w, cx),
                ));
                for (label, save) in [
                    (tr("复制图片", "Copy image"), false),
                    (tr("保存图片…", "Save image…"), true),
                ] {
                    let image = file.clone();
                    rows.push(
                        Entry::new(label, move |s, _, cx| {
                            s.export_attachment(image.clone(), save, cx)
                        })
                        .icon(if save {
                            Glyph::Save
                        } else {
                            Glyph::Copy
                        }),
                    );
                }
            } else if file.text_candidate() {
                let file = file.clone();
                rows.push(Entry::new(
                    tr("复制文本内容", "Copy text contents"),
                    move |_, _, cx| {
                        let file = file.clone();
                        cx.spawn(async move |view, cx| {
                            let result = cx.background_spawn(async move { file.full_text() }).await;
                            let _ = view.update(cx, |s, cx| {
                                if let Some(text) = result {
                                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                                } else {
                                    s.local_error(tr("无法读取文本", "Could not read text"));
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                    },
                ));
            }
        }
        if let Some(name) = path.file_name() {
            rows.push(Entry::copy(
                tr("复制文件名", "Copy file name"),
                name.to_string_lossy().into_owned(),
            ));
        }
        if path.is_absolute() {
            rows.push(Entry::copy(
                tr("复制路径", "Copy path"),
                path.to_string_lossy().into_owned(),
            ));
            if card.file.is_some() {
                let document = target.document.clone();
                rows.push(Entry::new(
                    tr("在文件管理器中显示", "Show in file manager"),
                    move |_, _, cx| match &document {
                        Some(doc) => document::reveal(doc.clone(), cx),
                        None => cx.reveal_path(&path),
                    },
                ));
            }
        }
        if let Some(k) = draft
            && let Some(file) = card.file.clone()
        {
            let id = card.id;
            for (label, remove) in [
                (tr("插入引用", "Insert reference"), false),
                (tr("移除附件", "Remove attachment"), true),
            ] {
                let file = file.clone();
                let entry = Entry::new(label, move |s, w, cx| {
                    if s.chats
                        .get(&k)
                        .and_then(|c| c.composer.attachments.files.get(&id)?.as_ref())
                        .is_some_and(|f| Arc::ptr_eq(f, &file))
                    {
                        if remove {
                            s.remove_attachment(k, id, w, cx);
                        } else {
                            s.insert_reference(k, id, w, cx);
                        }
                    }
                });
                rows.push(if remove { entry.danger() } else { entry });
            }
        }
        self.open_context(rows, w, cx);
    }

    fn insert_reference(&mut self, k: Key, id: u64, w: &mut Window, cx: &mut Cx) -> bool {
        let Some(editor) = self.chats.get(&k).and_then(|c| c.input_editor()).cloned() else {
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
            self.input_error(
                k,
                tr(
                    "无法插入附件引用，请先完成输入",
                    "Finish composing before inserting an attachment.",
                ),
            );
        }
        cx.notify();
        inserted
    }

    pub(super) fn finish_attachment(
        &mut self,
        k: Key,
        (id, import): (u64, Rc<()>),
        result: Result<Arc<File>, String>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(c) = self.attachment_owner(k) else {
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
                Err(_) => {
                    snapshot.remove_file(id);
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
                self.remove_attachment(k, id, w, cx);
                self.input_error(k, error);
            }
        }
        cx.notify();
    }

    fn remove_attachment(&mut self, k: Key, id: u64, w: &mut Window, cx: &mut Cx) {
        self.attachment_peek.removing(k, id);
        let Some(c) = self.attachment_owner(k) else {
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
            self.input_error(k, tr("无法移除引用", "Cannot remove reference"));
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

const CARD_MOTION_MS: f32 = 225.;
pub(super) const HOVER_MS: f32 = 130.;
const BADGE_ABOVE_EDGE: f32 = 66.;
const INSET: f32 = 24.;
const MAX_STEP: f32 = WIDTH * 0.8;
const POSES: [(i32, f32); 6] = [
    (-4, 81.),
    (5, 72.),
    (-6, 87.),
    (7, 77.),
    (-5, 84.),
    (3, 74.),
];

#[derive(Default)]
struct DeckScroll {
    handle: ScrollHandle,
    last: Option<u64>,
    hover: Option<u64>,
}

impl DeckScroll {
    fn reveal(&mut self, draft: &attachments::Draft, left: Pixels, right: Pixels, width: Pixels) {
        let last = draft.files.keys().next_back().copied();
        let added = last > self.last;
        let changed = self.hover != draft.hover;
        self.last = last;
        self.hover = draft.hover;
        let offset = self.handle.offset().x;
        if added {
            self.handle
                .set_offset(point((width - right).min(px(0.)), px(0.)));
        } else if changed && draft.hover.is_some() {
            if right + offset <= px(0.) {
                self.handle.set_offset(point(-left, px(0.)));
            } else if left + offset >= width {
                self.handle.set_offset(point(width - right, px(0.)));
            }
        }
    }
}

pub(crate) struct Deck {
    pub bot: Option<super::bot::BotFrame>,
    pub width: f32,
    pub style: AttachmentStyle,
    pub images: CardImages,
}

#[derive(Clone)]
struct Prepared {
    card: Card,
    art: CardArt,
    peek: f32,
    over: f32,
}

type Slot = effects::SlotFrame<u64, Option<Prepared>>;

impl Deck {
    pub(crate) const BUBBLE_FRACTION: f32 = 0.88;

    fn prepare(&self, card: Card, w: &mut Window, cx: &mut Cx) -> Option<Prepared> {
        let (angle, peek) = POSES[card.id.saturating_sub(1) as usize % POSES.len()];
        let tilt = if self.style.rotate_attachments {
            angle
        } else {
            0
        };
        let art = CardArt::prepare(&self.images, &card, tilt, self.style.thumbnails, w, cx)?;
        Some(Prepared {
            card,
            art,
            peek,
            over: 0.,
        })
    }

    pub(super) fn draft(
        &self,
        k: Key,
        draft: &Draft,
        hover: &std::collections::BTreeMap<u64, f32>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Option<Stateful<Div>> {
        let mut live = Vec::with_capacity(draft.files.len());
        for (&id, file) in &draft.files {
            let card = file.as_ref().and_then(|file| {
                let mut prepared = self.prepare(
                    Card {
                        id,
                        path: file.path.clone(),
                        file: Some(file.clone()),
                    },
                    w,
                    cx,
                )?;
                prepared.over = hover[&id];
                Some(prepared)
            });
            let ready = card.is_some();
            live.push((id, card, ready));
        }
        let slots = effects::timed_slots(
            ("draft-files-motion", k),
            live,
            true,
            CARD_MOTION_MS,
            0.,
            w,
            cx,
        );
        (!slots.is_empty()).then(|| self.strip(slots, Some((k, draft)), w, cx))
    }

    pub(crate) fn sent_cards(&self, cards: &[Card], w: &mut Window, cx: &mut Cx) -> Stateful<Div> {
        self.card_strip(cards, true, w, cx)
    }

    pub(in crate::ui) fn card_strip(
        &self,
        cards: &[Card],
        interactive: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let slots = cards
            .iter()
            .map(|card| Slot {
                key: card.id,
                data: self.prepare(card.clone(), w, cx),
                active: interactive,
                opacity: 1.,
                extent: 1.,
            })
            .collect();
        self.strip(slots, None, w, cx)
    }

    fn strip(
        &self,
        slots: Vec<Slot>,
        draft: Option<(Key, &Draft)>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let colors = crate::theme::colors(cx);
        let radius = crate::theme::radius(cx);
        let scale = (f32::from(w.rem_size()) / 16.).max(1.);
        let unit = move |v| px(v * scale);
        let count = slots.iter().map(|s| s.extent).sum::<f32>();
        let width = if draft.is_some() {
            self.width
        } else {
            (self.width * Self::BUBBLE_FRACTION)
                .min((2. * INSET + WIDTH + (count - 1.) * MAX_STEP) * scale)
        }
        .max(1.);
        let step =
            ((width / scale - 2. * INSET - WIDTH) / (count - 1.).max(1.)).clamp(48., MAX_STEP);
        let height = (HEIGHT + 18.) * count.min(1.);
        let mut left = INSET;
        let last = slots.last().map(|s| s.key);
        let mut hover_left = None;
        let mut cards = Vec::new();
        for effects::SlotFrame {
            key: id,
            data: card,
            opacity,
            extent,
            active,
        } in slots
        {
            let Some(Prepared {
                card: item,
                art,
                peek,
                mut over,
            }) = card
            else {
                left += step * extent;
                continue;
            };
            let file = item.file.as_deref();
            let image = file.is_some_and(|f| f.image);
            let mut card = column().id(("attachment", id));
            let target = peek::Target::new(&item, draft.map(|(k, _)| k), w);
            let previewable = target.previewable();
            let held = active && target.held();
            if active {
                let menu = target.clone();
                card = card.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        s.attachment_context(&menu, w, cx);
                    }),
                );
            }
            let raised = if let Some((k, draft)) = draft {
                if active {
                    let hover = target.clone();
                    card = card
                        .cursor_pointer()
                        .on_hover(cx.listener(move |s, over: &bool, w, cx| {
                            s.hover_file(k, id, *over, cx);
                            s.hover_attachment(&hover, *over, w, cx);
                        }))
                        .on_click(click(cx, move |s, w, cx| {
                            if s.chats
                                .get(&k)
                                .is_some_and(|c| c.composer.attachments.files.contains_key(&id))
                            {
                                s.insert_reference(k, id, w, cx);
                            }
                        }));
                }
                if held {
                    over = 1.;
                }
                active && (held || draft.hover == Some(id))
            } else if !active {
                false
            } else {
                let (hovered, change) = effects::hover_state(&("sent-hover", id).into(), w);
                let hovered = hovered || held;
                over = effects::fade(("sent-lift", id), hovered, HOVER_MS, w, cx);
                let hover = target.clone();
                let listen = cx.listener(move |s, over: &bool, w, cx| {
                    s.hover_attachment(&hover, *over, w, cx)
                });
                card = card.on_hover(move |over, w, cx| {
                    change(over, w, cx);
                    listen(over, w, cx);
                });
                if image {
                    let path = item.path.clone();
                    card = card
                        .cursor_pointer()
                        .on_click(click(cx, move |s, w, cx| s.open_image(path.clone(), w, cx)));
                }
                hovered
            };
            if raised {
                hover_left = Some(left);
            }
            let sheet = art.sheet();
            let archive = matches!(sheet, Some(Sheet::Archive));
            let peek = if archive { peek.max(86.) } else { peek };
            let lift = peek + (HEIGHT + 7. - peek) * over;
            let top = height - lift * opacity;
            let badge_top = if self.style.align_attachment_badges {
                peek - BADGE_ABOVE_EDGE
            } else {
                12.
            };
            card = card
                .absolute()
                .top(unit(top))
                .left(unit(left))
                .h(unit(HEIGHT.max(lift)))
                .w(unit(WIDTH))
                .opacity(opacity)
                .when(active && previewable, |card| {
                    card.on_prepaint(move |bounds, w, _| {
                        target.measure(bounds, unit(lift * opacity), w);
                    })
                })
                .text_size(type_size(12.))
                .child(
                    div()
                        .absolute()
                        .top(unit(7.))
                        .left(unit(5.))
                        .right(unit(5.))
                        .h(unit(HEIGHT - 12.))
                        .rounded(px(9.))
                        .shadow_md(),
                )
                .when(active, |card| card.block_mouse_except_scroll());
            card = card.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(unit(HEIGHT))
                    .child(art),
            );
            if sheet.is_some() {
                let visible = if raised || Some(id) == last {
                    WIDTH
                } else {
                    step
                };
                let title = file.map(name).unwrap_or_else(|| {
                    item.path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                });
                let summary = file
                    .map(file_summary)
                    .unwrap_or_else(|| tr("文件不可用", "Unavailable").into());
                let tip = format!("{title} · {summary}");
                card = card
                    .when(active && !previewable, |card| {
                        card.tooltip(e_native_ui::components::tooltip(tip))
                    })
                    .child(
                        column()
                            .absolute()
                            .top(unit((badge_top + 22.).max(if archive { 48. } else { 34. })))
                            .left(unit(10.))
                            .right(unit(WIDTH - visible + 8.))
                            .text_color(rgb(if archive { 0x533314 } else { 0x28374e }))
                            .line_height(type_size(16.))
                            .child(div().truncate().child(title))
                            .child(
                                div()
                                    .text_size(type_size(11.))
                                    .opacity(0.8)
                                    .truncate()
                                    .child(summary),
                            ),
                    );
            }
            if let Some((k, _)) = draft
                && let Some(file) = item.file.clone().filter(|f| f.image)
                && raised
                && over > 0.5
            {
                let (view, highlight) =
                    w.with_element_namespace(k, |w| interactive(("view-image", id), w, cx));
                card = card.child(
                    view.absolute()
                        .opacity(over)
                        .top(unit(70.))
                        .right(px(5.))
                        .text_color(mix(colors.text_secondary, colors.accent, highlight))
                        .rounded(px(radius.sm.into()))
                        .bg(rgb(colors.panel).opacity(0.88))
                        .size(px(20.))
                        .justify_center()
                        .aria_label(tr("查看原图", "View image"))
                        .child(glyph(Glyph::Maximize, 13.))
                        .on_click(click(cx, move |s, w, cx| {
                            s.open_attachment(file.clone(), w, cx)
                        })),
                );
            }
            if let Some((k, _)) = draft
                && raised
                && over > 0.5
            {
                let (remove, highlight) =
                    w.with_element_namespace(k, |w| interactive(("remove-file", id), w, cx));
                card = card.child(
                    remove
                        .absolute()
                        .opacity(over)
                        .top(px(5.))
                        .right(px(5.))
                        .rounded(px(radius.sm.into()))
                        .bg(rgb(colors.panel).opacity(0.88))
                        .size(px(20.))
                        .justify_center()
                        .text_color(mix(colors.text_secondary, colors.error, highlight))
                        .aria_label(tr("移除附件", "Remove attachment"))
                        .child(glyph(Glyph::Close, 12.))
                        .on_click(click(cx, move |s, w, cx| s.remove_attachment(k, id, w, cx))),
                );
            }
            let tag = e_native_ui::components::feedback::badge(format!("#{id}"), cx)
                .absolute()
                .top(unit(badge_top))
                .left(unit(8.))
                .when(raised, |tag| {
                    tag.bg(rgb(colors.accent)).text_color(rgb(colors.panel))
                });
            cards.push((raised, card.child(tag)));
            left += step * extent;
        }
        cards.sort_by_key(|(raised, _)| *raised);
        let container = if let Some((k, draft)) = draft {
            let scroll = w.with_global_id(("deck-scroll", k).into(), |key, w| {
                w.with_element_state(key, |state: Option<DeckScroll>, _| {
                    let mut scroll = state.unwrap_or_default();
                    let target = hover_left.unwrap_or(left - step);
                    scroll.reveal(
                        draft,
                        unit(target - INSET),
                        unit(target + WIDTH + INSET),
                        px(width),
                    );
                    (scroll.handle.clone(), scroll)
                })
            });
            div().id(("draft-files", k)).w_full().track_scroll(&scroll)
        } else {
            div().id("sent-files").w(px(width)).max_w_full()
        };
        container
            .flex_none()
            .h(unit(height))
            .overflow_hidden()
            .overflow_x_scroll()
            .child(
                div()
                    .relative()
                    .flex_none()
                    .h_full()
                    .w(unit(left - step + WIDTH + INSET))
                    .children(cards.into_iter().map(|(_, card)| card)),
            )
    }
}
