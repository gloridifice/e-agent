use super::*;
use crate::port::Item;
use e_native_ui::content::rich::BlockView;
use e_runtime::reply_citations::{self as quotes, Citation, Reference};
use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::Instant,
};
use yummy_gpui::kit::{
    base::{ElementExt, RangeHighlight, RenderedText, TextSelection, TextViewState},
    component::input::{InlineToken, InputContent, TextareaState},
};

pub(super) const TOKEN: &str = "reply-citation:v1:";

pub(crate) fn token_quote(token: &InlineToken) -> Option<Citation> {
    let data = token.id().strip_prefix(TOKEN)?;
    if data.len() > quotes::MAX_METADATA_BYTES || token.text().as_str() != quotes::MARK {
        return None;
    }
    let quote: Citation = serde_json::from_str(data).ok()?;
    quote.valid().then_some(quote)
}

fn token(quote: &Citation) -> InlineToken {
    InlineToken::new(
        format!("{TOKEN}{}", serde_json::to_string(quote).expect("citation")),
        quotes::MARK,
    )
    .with_label(quote.label())
}

pub(crate) fn submitted(content: &InputContent, conversation: &str) -> Option<String> {
    encode_content(content, content.text(), "", conversation)
}

pub(crate) fn submitted_queued(
    content: &InputContent,
    conversation: &str,
    previous: &str,
) -> Option<String> {
    if let Some(decoded) = quotes::decode(previous)
        && !decoded.attachment_suffix.is_empty()
        && let Some(body) = content.text().strip_suffix(decoded.attachment_suffix)
    {
        return encode_content(content, body, decoded.attachment_suffix, conversation);
    }
    submitted(content, conversation)
}

fn encode_content(
    content: &InputContent,
    body: &str,
    suffix: &str,
    conversation: &str,
) -> Option<String> {
    let mut encoded = quotes::encode(body, &references(content, conversation))?;
    encoded.push_str(suffix);
    Some(encoded)
}

fn references(content: &InputContent, conversation: &str) -> Vec<Reference> {
    content
        .tokens()
        .iter()
        .filter_map(|span| {
            let quote = token_quote(span.token())?;
            (quote.conversation == conversation).then(|| Reference {
                at: span.range().start,
                quote,
            })
        })
        .collect()
}

pub(crate) fn editable(text: &str, conversation: &str) -> InputContent {
    let Some(decoded) = quotes::decode(text) else {
        return InputContent::new(text.to_owned());
    };
    let mut content = InputContent::new(format!("{}{}", decoded.body, decoded.attachment_suffix));
    for reference in decoded.references {
        if reference.quote.conversation == conversation {
            content = content
                .with_token(reference.range(), token(&reference.quote))
                .expect("checked reference span");
        }
    }
    content
}

#[derive(Clone, Default)]
pub(crate) struct VisibleReplies(Rc<RefCell<Vec<VisibleReply>>>);

#[derive(Clone)]
struct VisibleReply {
    token: usize,
    block: Option<usize>,
    view: BlockView,
    clip: Bounds<Pixels>,
}

impl VisibleReplies {
    pub(crate) fn begin(&self) {
        self.0.borrow_mut().clear();
    }

    pub(crate) fn painted(
        &self,
        token: usize,
        view: &Entity<TextViewState>,
        blocks: Option<Entity<crate::content::ReplyBlocks>>,
        clip: Bounds<Pixels>,
        cx: &App,
    ) {
        let mut replies = self.0.borrow_mut();
        replies.push(VisibleReply {
            token,
            view: BlockView::Text(view.clone()),
            block: None,
            clip,
        });
        if let Some(blocks) = blocks {
            // Decorations can move source offsets. Persist document order, not those offsets.
            for (index, view) in blocks.read(cx).views.values().enumerate() {
                replies.push(VisibleReply {
                    token,
                    view: view.clone(),
                    block: Some(index),
                    clip,
                });
            }
        }
    }
}

impl VisibleReply {
    fn locator(&self, id: &str) -> String {
        let Some(index) = self.block else {
            return id.to_owned();
        };
        let kind = match self.view {
            BlockView::Code(_) => "code",
            BlockView::Text(_) => "table",
        };
        format!("{id}/{kind}/{index}")
    }

    fn has_selection(&self, cx: &App) -> bool {
        match &self.view {
            BlockView::Text(view) => !view.read(cx).selected_text().trim().is_empty(),
            BlockView::Code(code) => {
                let code = code.read(cx);
                code.selected_range()
                    .and_then(|r| code.text().get(r))
                    .is_some_and(|s| !s.trim().is_empty())
            }
        }
    }

    fn snapshot(&self, conversation: String, id: &str, cx: &App) -> Option<Citation> {
        let reply = self.locator(id);
        match &self.view {
            BlockView::Text(view) => {
                let view = view.read(cx);
                snapshot(
                    &view.rendered_text(),
                    view.selected_source_range()?,
                    conversation,
                    reply,
                )
            }
            BlockView::Code(code) => {
                let code = code.read(cx);
                Citation::snapshot(
                    conversation,
                    reply,
                    code.text(),
                    code.selected_range()?,
                    true,
                )
            }
        }
    }
}

const TRUNCATED: &str = "\n[truncated by application transcript]";

fn record_id(quote: &Citation) -> &str {
    quote
        .reply
        .split_once('/')
        .map_or(&quote.reply, |(id, _)| id)
}

fn locate(view: &BlockView, quote: &Citation, cx: &App) -> Option<Range<usize>> {
    match view {
        BlockView::Text(view) => quote.locate(view.read(cx).rendered_text().as_str()),
        BlockView::Code(code) => quote.locate(code.read(cx).text()),
    }
}

fn clear_highlight(view: BlockView, cx: &mut App) {
    match view {
        BlockView::Text(view) => view.update(cx, |v, cx| v.clear_range_highlights(cx)),
        BlockView::Code(code) => code.update(cx, |v, cx| v.clear_highlight(cx)),
    }
}

fn context_block(node: &markdown::mdast::Node, offset: usize) -> Option<(Range<usize>, bool)> {
    use markdown::mdast::Node::*;
    let pos = node.position()?;
    let range = pos.start.offset..pos.end.offset;
    if !range.contains(&offset) {
        return None;
    }
    match node {
        Paragraph(_) | Heading(_) | TableCell(_) => Some((range, false)),
        Code(_) => Some((range, true)),
        _ => node
            .children()?
            .iter()
            .find_map(|child| context_block(child, offset)),
    }
}

fn snapshot(
    rendered: &RenderedText,
    source: Range<usize>,
    conversation: String,
    reply: String,
) -> Option<Citation> {
    let selected = rendered.range_for_source(source.clone())?;
    let mut bounds = selected.clone();
    let mut code = false;
    if let Ok(doc) = markdown::to_mdast(rendered.source(), &markdown::ParseOptions::gfm()) {
        let first = context_block(&doc, source.start);
        let last = context_block(&doc, source.end.checked_sub(1)?);
        code = first.as_ref().is_some_and(|(_, code)| *code) && first == last;
        if let Some(range) = first.and_then(|(r, _)| rendered.range_for_source(r)) {
            bounds.start = range.start.min(selected.start);
        }
        if let Some(range) = last.and_then(|(r, _)| rendered.range_for_source(r)) {
            bounds.end = range.end.max(selected.end);
        }
    }
    let local = (selected.start - bounds.start)..(selected.end - bounds.start);
    let mut quote = Citation::snapshot(
        conversation,
        reply,
        rendered.as_str().get(bounds)?,
        local,
        code,
    )?;
    quote.start = selected.start;
    Some(quote)
}

fn identity(chat: &crate::desktop::Chat, at: usize, mock: bool) -> Option<String> {
    let Item::Answer(answer) = chat.transcript.items.get(at)? else {
        return None;
    };
    if answer.unfinished {
        return None;
    }
    answer
        .saved_sequence
        .map(|id| id.to_string())
        .or_else(|| mock.then(|| format!("fixture-{}", chat.transcript.index.token(at))))
}

struct Offer {
    key: Key,
    source: crate::port::transcript::Source,
    view: BlockView,
    editor: Entity<TextareaState>,
    quote: Citation,
    caret: usize,
    at: Point<Pixels>,
    viewport: Size<Pixels>,
    scroll: (Option<ListOffset>, Point<Pixels>),
}

fn scroll_position(chat: &crate::desktop::Chat) -> (Option<ListOffset>, Point<Pixels>) {
    (
        chat.viewport
            .list
            .as_ref()
            .map(ListState::logical_scroll_top),
        chat.viewport.scroll.offset(),
    )
}

#[derive(Clone, PartialEq, Eq)]
struct Owner {
    key: Key,
    item: ElementId,
}

#[derive(Clone)]
struct Target {
    owner: Owner,
    quote: Citation,
    bounds: Bounds<Pixels>,
    remove: Option<(Entity<TextareaState>, Range<usize>)>,
}

struct Jump {
    key: Key,
    quote: Citation,
    deadline: Instant,
}

#[derive(Default)]
pub(crate) struct CitationUi {
    pub(super) pending_selection: Option<Point<Pixels>>,
    offer: Option<Offer>,
    offer_focus: Option<FocusHandle>,
    offer_hit: Option<Bounds<Pixels>>,
    hot: Option<Owner>,
    panel: Option<Target>,
    panel_hit: Option<Bounds<Pixels>>,
    inside: bool,
    excerpt_scroll: Option<(Owner, ScrollHandle, Rc<Cell<bool>>)>,
    opening: Option<Task<()>>,
    closing: Option<Task<()>>,
    jump: Option<Jump>,
    highlights: Vec<BlockView>,
    highlight_timer: Option<Task<()>>,
}

impl CitationUi {
    fn clear_peek(&mut self) -> bool {
        let changed = self.panel.take().is_some();
        self.hot = None;
        self.opening = None;
        self.closing = None;
        self.inside = false;
        self.panel_hit = None;
        changed
    }

    pub(super) fn dismiss(&mut self) -> bool {
        self.pending_selection = None;
        self.offer_hit = None;
        self.offer.take().is_some() | self.clear_peek()
    }

    pub(super) fn press(&mut self, at: Point<Pixels>) -> bool {
        self.pending_selection = None;
        if self.offer_hit.is_some_and(|bounds| bounds.contains(&at))
            || self.panel_hit.is_some_and(|bounds| bounds.contains(&at))
        {
            return false;
        }
        let changed = self.offer.take().is_some();
        self.offer_hit = None;
        changed | self.clear_peek()
    }

    pub(super) fn peek_at(&self, point: Point<Pixels>) -> bool {
        self.panel_hit.is_some_and(|bounds| bounds.contains(&point))
    }

    pub(super) fn overlay_at(&self, p: Point<Pixels>) -> bool {
        self.offer_hit.is_some_and(|b| b.contains(&p))
            || self.panel_hit.is_some_and(|b| b.contains(&p))
    }
}

impl Desktop {
    fn capture_citation(&mut self, p: Point<Pixels>, w: &mut Window, cx: &mut Cx) {
        let Some(pane) = self.selection_owner else {
            return;
        };
        let Some((&key, _)) = self
            .chats
            .iter()
            .find(|(_, chat)| chat.viewport.transcript_scope == pane)
        else {
            return;
        };
        // Plain runs project the released endpoint during paint, after frame callbacks.
        cx.defer_in(w, move |s, w, cx| {
            if s.selection_owner != Some(pane)
                || s.selecting_text
                || s.drag.is_some()
                || s.menu.is_some()
            {
                return;
            }
            let Some(chat) = s.chats.get(&key) else {
                return;
            };
            let Some(editor) = chat.input_editor().cloned() else {
                return;
            };
            let replies = chat.transcript.citation_replies.0.borrow();
            let mut selected = replies.iter().filter(|r| r.has_selection(cx));
            let Some(reply) = selected.next() else { return };
            if selected.next().is_some() || !reply.clip.contains(&p) {
                return;
            }
            let Some(at) = chat.transcript.index.resolve(reply.token) else {
                return;
            };
            let Some(id) = identity(chat, at, s.demo) else {
                return;
            };
            let Some(quote) = reply.snapshot(chat.session.info.id.clone(), &id, cx) else {
                return;
            };
            if quote.selected.trim() != TextSelection::selected_text(w, cx).trim() {
                return;
            }
            let caret = editor.read(cx).cursor();
            s.citations.offer = Some(Offer {
                key,
                source: chat.transcript.index.source(at),
                view: reply.view.clone(),
                editor,
                quote,
                caret,
                at: p,
                viewport: w.viewport_size(),
                scroll: scroll_position(chat),
            });
            s.citations
                .offer_focus
                .get_or_insert_with(|| cx.focus_handle());
            if w.focused(cx).is_none() {
                w.focus(&s.focus, cx);
            }
            cx.notify();
        });
    }

    fn insert_citation(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(offer) = self.citations.offer.take() else {
            return;
        };
        self.citations.offer_hit = None;
        let Some(chat) = self.chats.get(&offer.key) else {
            return;
        };
        if chat.input_editor() != Some(&offer.editor)
            || chat.session.info.id != offer.quote.conversation
            || chat.transcript.index.current(offer.source).is_none()
            || locate(&offer.view, &offer.quote, cx).is_none()
        {
            return;
        }
        self.place_citation(offer.key, offer.editor, offer.caret, offer.quote, w, cx);
    }

    pub(crate) fn quote_reply(
        &mut self,
        key: Key,
        source: crate::port::transcript::Source,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let Some(chat) = self.chats.get(&key) else {
            return false;
        };
        let Some(at) = chat.transcript.index.current(source) else {
            return false;
        };
        let Some(editor) = chat.input_editor().cloned() else {
            return false;
        };
        let Item::Answer(answer) = &chat.transcript.items[at] else {
            return false;
        };
        let text = &answer.text;
        let Some(id) = identity(chat, at, self.demo).filter(|_| !text.ends_with(TRUNCATED)) else {
            self.input_error(key, tr("完整回复不可用", "Full reply unavailable"));
            cx.notify();
            return false;
        };
        let Some(quote) = Citation::snapshot(
            chat.session.info.id.clone(),
            format!("{id}/whole"),
            text,
            0..text.len(),
            false,
        ) else {
            self.input_error(
                key,
                tr(
                    "回复过长，请选择部分文字引用",
                    "Reply too long. Select a passage to quote instead.",
                ),
            );
            cx.notify();
            return false;
        };
        let caret = editor.read(cx).cursor();
        self.place_citation(key, editor, caret, quote, w, cx)
    }

    fn place_citation(
        &mut self,
        key: Key,
        editor: Entity<TextareaState>,
        pos: usize,
        quote: Citation,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let field = editor.read(cx);
        if field.cursor() != pos {
            return false;
        }
        let content = field.content();
        let mut refs = references(&content, &quote.conversation);
        if refs.len() >= quotes::LIMIT {
            self.input_error(key, tr("引用数量已达上限", "Reply reference limit reached"));
            cx.notify();
            return false;
        }
        let index = refs.partition_point(|r| r.at < pos);
        for r in &mut refs[index..] {
            r.at += quotes::MARK.len();
        }
        let chip = token(&quote);
        refs.insert(index, Reference { at: pos, quote });
        let mut body = content.text().to_string();
        body.insert_str(pos, quotes::MARK);
        if quotes::encode(&body, &refs).is_none() {
            self.input_error(
                key,
                tr(
                    "引用总长度已达上限",
                    "Reply references exceed the size limit",
                ),
            );
            cx.notify();
            return false;
        }
        let inserted = editor.update(cx, |field, cx| {
            if field
                .replace_range_with_token(pos..pos, chip, w, cx)
                .is_err()
            {
                return false;
            }
            field.focus(w, cx);
            true
        });
        if inserted {
            TextSelection::clear(w, cx);
            self.dismiss_completion(key, cx);
        }
        cx.notify();
        inserted
    }

    pub(super) fn citation_key(
        &mut self,
        key: &Keystroke,
        held: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        if key.modifiers.modified() || held {
            return false;
        }
        let focus = self.citations.offer_focus.as_ref();
        let focused = focus.is_some_and(|f| f.is_focused(w));
        match key.key.as_str() {
            "escape" => {
                let restore = if focused {
                    self.citations.offer.as_ref().map(|o| o.editor.clone())
                } else {
                    None
                };
                let dismissed = self.citations.dismiss();
                if let Some(editor) = restore {
                    cx.focus_view(&editor, w);
                }
                if dismissed {
                    cx.notify();
                }
                dismissed
            }
            "tab" if self.citations.offer.is_some() && !focused => {
                if let Some(focus) = focus {
                    w.focus(focus, cx);
                }
                true
            }
            "enter" | "space" if focused && self.citations.offer.is_some() => {
                self.insert_citation(w, cx);
                true
            }
            _ => false,
        }
    }

    pub(super) fn citation_overlays(
        &mut self,
        w: &mut Window,
        cx: &mut Cx,
    ) -> impl Iterator<Item = Div> + use<> {
        let blocked = self.menu.is_some()
            || self.viewer.is_some()
            || self.devices.open()
            || self.drag.is_some()
            || self.context_menu.is_some();
        if blocked {
            self.citations.dismiss();
        } else if let Some(p) = self.citations.pending_selection.take() {
            self.capture_citation(p, w, cx);
        }
        if self.citations.offer.as_ref().is_some_and(|o| {
            o.viewport != w.viewport_size()
                || self
                    .chats
                    .get(&o.key)
                    .is_none_or(|chat| scroll_position(chat) != o.scroll)
                || !self
                    .layout
                    .docks()
                    .iter()
                    .any(|d| d.active == o.key && d.folded.is_none())
        }) {
            self.citations.offer = None;
        }
        let colors = crate::theme::colors(cx);
        let toolbar = self.citations.offer.as_ref().map(|offer| {
            let x = (offer.at.x - px(23.))
                .clamp(px(6.), (w.viewport_size().width - px(35.)).max(px(6.)));
            let y = if offer.at.y < px(125.) {
                offer.at.y + px(14.)
            } else {
                offer.at.y - px(40.)
            };
            let y = y.clamp(px(6.), (w.viewport_size().height - px(32.)).max(px(6.)));
            self.citations.offer_hit = Some(Bounds::new(point(x, y), size(px(30.), px(26.))));
            let action = div()
                .id("reply-quote")
                .keep_text_selection("keep-reply-selection")
                .occlude()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .bg(rgb(colors.surface))
                .text_color(rgb(colors.text_secondary))
                .border_1()
                .border_color(rgb(colors.text).opacity(0.13))
                .hover(|d| d.bg(rgb(colors.hover)).text_color(rgb(colors.text)))
                .aria_label(tr("引用选中文字", "Quote selected text"))
                .when(
                    self.citations
                        .offer_focus
                        .as_ref()
                        .is_some_and(|f| f.is_focused(w)),
                    |d| d.border_color(rgb(colors.accent).opacity(0.55)),
                )
                .child(glyph(Glyph::Quote, 15.))
                .on_click(click(cx, |s, w, cx| s.insert_citation(w, cx)))
                .when_some(self.citations.offer_focus.as_ref(), |d, f| d.track_focus(f));
            div()
                .absolute()
                .left(x)
                .top(y)
                .w(px(30.))
                .h(px(26.))
                .child(action)
        });
        if toolbar.is_none() {
            self.citations.offer_hit = None;
        }
        let panel = self.citation_panel(w, cx);
        toolbar.into_iter().chain(panel)
    }

    fn hover_reference(&mut self, target: Target, over: bool, cx: &mut Cx) {
        if !over {
            if self.citations.hot.as_ref() == Some(&target.owner) {
                self.citations.hot = None;
                self.citations.opening = None;
                self.close_citation_later(cx);
            }
            return;
        }
        if self.citations.hot.as_ref() == Some(&target.owner) {
            return;
        }
        self.citations.hot = Some(target.owner.clone());
        self.citations.closing = None;
        if self
            .citations
            .panel
            .as_ref()
            .is_some_and(|p| p.owner == target.owner)
        {
            return;
        }
        self.citations.panel = None;
        self.citations.opening = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let _ = view.update(cx, |s, cx| {
                if s.citations.hot.as_ref() == Some(&target.owner) && s.target_current(&target, cx)
                {
                    s.citations.panel = Some(target);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn target_current(&self, target: &Target, cx: &App) -> bool {
        let key = target.owner.key;
        self.layout
            .docks()
            .iter()
            .any(|d| d.active == key && d.folded.is_none())
            && self.chats.get(&key).is_some_and(|c| {
                c.session.info.id == target.quote.conversation
                    && target.remove.as_ref().is_none_or(|(editor, range)| {
                        (c.input_editor() == Some(editor)
                            || c.composer
                                .queue_edit
                                .as_ref()
                                .is_some_and(|e| &e.editor == editor))
                            && editor.read(cx).content().tokens().iter().any(|span| {
                                span.range() == *range
                                    && token_quote(span.token()).as_ref() == Some(&target.quote)
                            })
                    })
            })
    }

    fn close_citation_later(&mut self, cx: &mut Cx) {
        if self.citations.inside || self.citations.hot.is_some() || self.citations.panel.is_none() {
            return;
        }
        self.citations.closing = Some(cx.spawn(async |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = view.update(cx, |s, cx| {
                if !s.citations.inside && s.citations.hot.is_none() {
                    s.citations.clear_peek();
                    cx.notify();
                }
            });
        }));
    }

    fn citation_panel(&mut self, w: &mut Window, cx: &mut Cx) -> Option<Div> {
        if self
            .citations
            .panel
            .as_ref()
            .is_some_and(|t| !self.target_current(t, cx))
        {
            self.citations.clear_peek();
        }
        let live = self.citations.panel.clone();
        let duration = if live.is_some() { 180. } else { 145. };
        let Some((target, alpha, active)) =
            effects::presence("reply-citation-preview", live, duration, w, cx)
        else {
            self.citations.excerpt_scroll = None;
            return None;
        };
        let colors = crate::theme::colors(cx);
        let width = px(402.).min((w.viewport_size().width - px(12.)).max(px(1.)));
        let height = px(182.).min((w.viewport_size().height - px(12.)).max(px(1.)));
        let below = target.bounds.top() < height + px(12.);
        let x = (target.bounds.center().x - width / 2.).clamp(
            px(6.),
            (w.viewport_size().width - width - px(6.)).max(px(6.)),
        );
        let y = if below {
            target.bounds.bottom() + px(6.)
        } else {
            target.bounds.top() - height - px(6.)
        };
        let y = y.clamp(
            px(6.),
            (w.viewport_size().height - height - px(6.)).max(px(6.)),
        );
        let y = y + px(if below { -5. } else { 5. }) * (1. - alpha);
        self.citations.panel_hit = active.then(|| Bounds::new(point(x, y), size(width, height)));
        let available = self.source_index(target.owner.key, &target.quote).is_some();
        let mut header = row()
            .gap(px(6.))
            .flex_none()
            .text_size(px(12.))
            .child(glyph(Glyph::Quote, 14.).text_color(rgb(colors.accent)))
            .child(tr("助手回复", "Assistant reply"))
            .child(div().flex_1());
        if available {
            let quote = target.quote.clone();
            let key = target.owner.key;
            header = header.child(
                div()
                    .id("citation-jump")
                    .px(px(4.))
                    .cursor_pointer()
                    .text_color(rgb(colors.accent))
                    .child(tr("定位原文 ↗", "Go to source ↗"))
                    .on_click(click(cx, move |s, w, cx| {
                        s.jump_to_citation(key, quote.clone(), w, cx)
                    })),
            );
        } else {
            header = header.child(
                div()
                    .text_color(rgb(colors.text_secondary))
                    .child(tr("未加载原文", "Source unavailable")),
            );
        }
        if let Some((editor, range)) = target.remove.clone() {
            let quote = target.quote.clone();
            header = header.child(
                div()
                    .id("citation-remove")
                    .px(px(4.))
                    .cursor_pointer()
                    .aria_label(tr("移除引用", "Remove reference"))
                    .child(glyph(Glyph::Close, 13.))
                    .on_click(click(cx, move |s, w, cx| {
                        s.remove_citation(&editor, range.clone(), &quote, w, cx)
                    })),
            );
        }
        let quote = &target.quote;
        let start = quote.before.len();
        let excerpt = format!("{}{}{}", quote.before, quote.selected, quote.after);
        let text = StyledText::new(excerpt).with_highlights([(
            start..start + quote.selected.len(),
            HighlightStyle {
                color: Some(rgb(colors.text).into()),
                background_color: Some(mix(colors.surface, colors.accent, 0.26).into()),
                ..Default::default()
            },
        )]);
        if self
            .citations
            .excerpt_scroll
            .as_ref()
            .is_some_and(|(owner, _, _)| owner != &target.owner)
        {
            self.citations.excerpt_scroll = None;
        }
        let (_, scroll, positioned) = self.citations.excerpt_scroll.get_or_insert_with(|| {
            (
                target.owner.clone(),
                ScrollHandle::new(),
                Rc::new(Cell::new(false)),
            )
        });
        let layout = text.layout().clone();
        let scroll = scroll.clone();
        let handle = scroll.clone();
        let positioned = positioned.clone();
        let shell = column()
            .absolute()
            .left(x)
            .top(y)
            .w(width)
            .h(height)
            .p(px(12.))
            .gap(px(8.))
            .rounded(px(crate::theme::radius(cx).lg.into()))
            .raised(cx)
            .shadow_lg()
            .opacity(alpha)
            .child(header)
            .child(
                div()
                    .on_children_prepainted(move |_, w, _| {
                        if !positioned.replace(true)
                            && let Some(point) = layout.position_for_index(start)
                            && point.y + px(20.) > handle.bounds().bottom()
                        {
                            let delta = (point.y - handle.bounds().top() - px(32.)).max(px(0.));
                            handle
                                .set_offset(gpui::point(px(0.), -delta.min(handle.max_offset().y)));
                            w.request_animation_frame();
                        }
                    })
                    .id("citation-excerpt")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .text_size(px(14.))
                    .text_color(rgb(colors.text_secondary))
                    .child(text),
            );
        Some(if active {
            div().absolute().inset_0().child(
                shell
                    .id("citation-peek")
                    .occlude()
                    .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
                    .on_hover(cx.listener(|s, over: &bool, _, cx| {
                        s.citations.inside = *over;
                        if *over {
                            s.citations.closing = None;
                        } else {
                            s.close_citation_later(cx);
                        }
                    })),
            )
        } else {
            shell
        })
    }

    fn remove_citation(
        &mut self,
        editor: &Entity<TextareaState>,
        range: Range<usize>,
        quote: &Citation,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        editor.update(cx, |field, cx| {
            if !field.content().tokens().iter().any(|span| {
                span.range() == range && token_quote(span.token()).as_ref() == Some(quote)
            }) {
                return;
            }
            let old = field.selected_range();
            let shift = |pos: usize| pos - pos.saturating_sub(range.start).min(range.len());
            field.set_selected_range(range.clone(), cx);
            gpui::EntityInputHandler::replace_text_in_range(field, None, "", w, cx);
            field.set_selected_range(shift(old.start)..shift(old.end), cx);
            field.focus(w, cx);
        });
        self.citations.clear_peek();
        cx.notify();
    }

    fn source_index(&self, k: Key, quote: &Citation) -> Option<usize> {
        let chat = self.chats.get(&k)?;
        if chat.session.info.id != quote.conversation {
            return None;
        }
        let record = record_id(quote);
        chat.transcript
            .items
            .iter()
            .enumerate()
            .find_map(|(at, item)| {
                let Item::Answer(answer) = item else {
                    return None;
                };
                if answer.text.ends_with(TRUNCATED)
                    || (quote.reply.ends_with("/whole") && answer.text != quote.selected)
                {
                    return None;
                }
                (identity(chat, at, self.demo)?.as_str() == record).then_some(at)
            })
    }

    fn jump_to_citation(&mut self, k: Key, quote: Citation, w: &mut Window, cx: &mut Cx) {
        if self.source_index(k, &quote).is_none() {
            return;
        }
        self.citations.dismiss();
        TextSelection::clear(w, cx);
        self.citations.jump = Some(Jump {
            key: k,
            quote,
            deadline: Instant::now() + Duration::from_secs(1),
        });
        self.advance_citation_jump(w, cx);
        cx.notify();
    }

    fn advance_citation_jump(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(jump) = self.citations.jump.take() else {
            return;
        };
        let Some(at) = self.source_index(jump.key, &jump.quote) else {
            return;
        };
        if jump.deadline <= Instant::now()
            || !self
                .layout
                .docks()
                .iter()
                .any(|d| d.active == jump.key && d.folded.is_none())
        {
            return;
        }
        let chat = &mut self.chats.get_mut(&jump.key).expect("source owner");
        let token = chat.transcript.index.token(at);
        let whole = jump.quote.reply.ends_with("/whole");
        let visible = chat
            .transcript
            .citation_replies
            .0
            .borrow()
            .iter()
            .filter(|r| r.token == token)
            .filter_map(|r| {
                let range = if whole {
                    let len = match &r.view {
                        BlockView::Text(v) => v.read(cx).rendered_text().as_str().len(),
                        BlockView::Code(v) => v.read(cx).text().len(),
                    };
                    (len > 0).then_some(0..len)?
                } else {
                    if r.locator(record_id(&jump.quote)) != jump.quote.reply {
                        return None;
                    }
                    locate(&r.view, &jump.quote, cx)?
                };
                Some((r.view.clone(), range))
            })
            .collect::<Vec<_>>();
        if !visible.is_empty() {
            for old in self.citations.highlights.drain(..) {
                clear_highlight(old, cx);
            }
            self.citations.highlight_timer = Some(cx.spawn(async |desktop, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = desktop.update(cx, |s, cx| {
                    for view in s.citations.highlights.drain(..) {
                        clear_highlight(view, cx);
                    }
                    cx.notify();
                });
            }));
            let color = rgb(crate::theme::colors(cx).accent).opacity(0.38);
            for (view, range) in visible {
                let reveal = self.citations.highlights.is_empty();
                self.citations.highlights.push(view.clone());
                match view {
                    BlockView::Text(view) => view.update(cx, |v, cx| {
                        let _ =
                            v.set_range_highlights([RangeHighlight::new(range.clone(), color)], cx);
                        if reveal {
                            let _ = v.reveal_range(range, cx);
                        }
                    }),
                    BlockView::Code(code) => {
                        let scroll = chat
                            .viewport
                            .list
                            .is_none()
                            .then(|| chat.viewport.scroll.clone());
                        code.update(cx, |v, cx| {
                            v.highlight(
                                range,
                                color.into(),
                                Box::new(move |line, w, _| {
                                    if reveal {
                                        crate::content::reveal_line(scroll.as_ref(), line, w)
                                    }
                                }),
                                cx,
                            )
                        });
                    }
                }
            }
            cx.notify();
            return;
        }
        if let Some(list) = &chat.viewport.list
            && let Some(row) = chat
                .transcript
                .rows
                .iter()
                .position(|row| row.items.contains(&at))
        {
            list.set_follow_mode(FollowMode::Normal);
            list.scroll_to_reveal_item(row);
        }
        chat.viewport.manual_scroll = true;
        chat.motion.return_to_bottom = None;
        self.citations.jump = Some(jump);
        cx.on_next_frame(w, Self::advance_citation_jump);
    }
}

pub(super) fn token_hover(
    k: Key,
    editor: Entity<TextareaState>,
    cx: &Cx,
) -> impl Fn(&base::input::InlineTokenHoverEvent, &mut Window, &mut App) + 'static + use<> {
    let desktop = cx.weak_entity();
    move |e, _, cx| {
        let _ = desktop.update(cx, |s, cx| {
            if let Some(quote) = token_quote(e.token()) {
                let owner = Owner {
                    key: k,
                    item: format!("{}:{}", editor.entity_id().as_u64(), e.range().start).into(),
                };
                s.hover_reference(
                    Target {
                        owner,
                        quote,
                        bounds: e.bounds(),
                        remove: Some((editor.clone(), e.range())),
                    },
                    e.is_hovered(),
                    cx,
                );
            } else if let Some(id) = super::files::reference(e.token()) {
                s.hover_file(k, id, e.is_hovered(), cx);
            }
        });
    }
}

pub(super) fn token_click(
    k: Key,
    editor: Entity<TextareaState>,
    cx: &Cx,
) -> impl Fn(&base::input::InlineTokenClickEvent, &mut Window, &mut App) + 'static + use<> {
    let desktop = cx.weak_entity();
    move |e, w, cx| {
        let _ = desktop.update(cx, |s, cx| {
            if let Some(quote) = token_quote(e.token()) {
                if matches!(e.click(), ClickEvent::Mouse(_))
                    && e.click().position().x >= e.bounds().right() - px(19.)
                {
                    s.remove_citation(&editor, e.range(), &quote, w, cx);
                } else if s.source_index(k, &quote).is_some() {
                    s.jump_to_citation(k, quote, w, cx);
                } else {
                    s.citations.panel = Some(Target {
                        owner: Owner {
                            key: k,
                            item: format!("{}:{}", editor.entity_id().as_u64(), e.range().start)
                                .into(),
                        },
                        quote,
                        bounds: e.bounds(),
                        remove: Some((editor.clone(), e.range())),
                    });
                    cx.notify();
                }
            }
        });
    }
}

pub(super) fn chip(
    label: SharedString,
    height: Pixels,
    width: Pixels,
    selected: bool,
    editable: bool,
    cx: &App,
) -> Div {
    let colors = crate::theme::colors(cx);
    row()
        .items_center()
        .gap(px(4.))
        .px(px(5.))
        .h(height)
        .max_w(width.min(px(240.)))
        .rounded(px(crate::theme::radius(cx).sm.into()))
        .cursor_pointer()
        .bg(mix(
            colors.surface,
            colors.accent,
            if selected { 0.29 } else { 0.13 },
        ))
        .text_color(rgb(colors.accent))
        .child(div().flex_none().child(glyph(Glyph::Quote, 12.)))
        .child(div().truncate().child(label))
        .when(editable, |d| {
            d.child(div().flex_none().child(glyph(Glyph::Close, 12.)))
        })
}

#[derive(Clone)]
struct Sent {
    key: Key,
    row: usize,
    refs: Arc<[Reference]>,
    desktop: WeakEntity<Desktop>,
}

impl base::MarkdownPlugin for Sent {
    fn name(&self) -> &str {
        "sent-reply-reference"
    }

    fn parse(
        &self,
        node: &markdown::mdast::Node,
        _: &base::MarkdownParseContext<'_>,
    ) -> Option<base::MarkdownNode> {
        let markdown::mdast::Node::Image(image) = node else {
            return None;
        };
        image.url.strip_prefix("e:reply-reference-")?;
        Some(base::MarkdownNode::new(self.name(), image.url.clone()).text(image.alt.clone()))
    }

    fn render_inline(
        &self,
        node: &base::MarkdownNode,
        context: &base::InlineRenderContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<base::InlineElement> {
        let id = node
            .data::<String>()?
            .strip_prefix("e:reply-reference-")?
            .parse::<usize>()
            .ok()?;
        let quote = self.refs.get(id)?.quote.clone();
        let owner = Owner {
            key: self.key,
            item: format!("sent:{}:{id}", self.row).into(),
        };
        let bounds = Rc::new(std::cell::Cell::new(Bounds::default()));
        let measured = bounds.clone();
        let desktop = self.desktop.clone();
        let jump = self.desktop.clone();
        let key = self.key;
        let selected = quote.clone();
        let view = chip(
            quote.label().into(),
            context.line_height(),
            px(240.),
            false,
            false,
            cx,
        )
        .id(owner.item.clone())
        .aria_label(quote.label())
        .on_prepaint(move |rect, _, _| measured.set(rect))
        .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
        .on_hover(move |over, _, cx| {
            let _ = desktop.update(cx, |s, cx| {
                s.hover_reference(
                    Target {
                        owner: owner.clone(),
                        quote: quote.clone(),
                        bounds: bounds.get(),
                        remove: None,
                    },
                    *over,
                    cx,
                )
            });
        })
        .on_click(move |_, w, cx| {
            let _ = jump.update(cx, |s, cx| s.jump_to_citation(key, selected.clone(), w, cx));
        });
        Some(base::InlineElement::new(view))
    }
}

pub(crate) fn sent(
    k: Key,
    row: usize,
    message: &str,
    conversation: &str,
    cx: &Cx,
) -> Option<base::TextView> {
    use std::fmt::Write as _;
    let decoded = quotes::decode(message)?;
    if decoded
        .references
        .iter()
        .any(|r| r.quote.conversation != conversation)
    {
        return None;
    }
    let mut display = String::new();
    let mut cursor = 0;
    let plain = |output: &mut String, text: &str| {
        for ch in text.chars() {
            if ch == '\n' {
                output.push_str("\\\n");
            } else if ch.is_ascii_punctuation() || ch.is_whitespace() {
                let _ = write!(output, "&#{};", ch as u32);
            } else {
                output.push(ch);
            }
        }
    };
    for (id, reference) in decoded.references.iter().enumerate() {
        plain(&mut display, &decoded.body[cursor..reference.at]);
        let _ = write!(&mut display, "![quote](e:reply-reference-{id})");
        cursor = reference.range().end;
    }
    plain(&mut display, &decoded.body[cursor..]);
    plain(&mut display, decoded.attachment_suffix);
    Some(
        base::TextView::markdown(("sent-citations", row), display)
            .selectable(true)
            .markdown_extensions(base::MarkdownExtensions::default().plugin(Sent {
                key: k,
                row,
                refs: decoded.references.into(),
                desktop: cx.weak_entity(),
            })),
    )
}
