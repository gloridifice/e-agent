use super::*;
use crate::{content::links::documents::Document, ui::images::Picture};
use base::TextSelectionScopeId;
use std::{cell::Cell, rc::Weak};

const DELAY: Duration = Duration::from_millis(500);

#[derive(Default)]
struct Anchor {
    previewable: bool,
    base: Cell<Option<Point<Pixels>>>,
    held: Cell<bool>,
    document_top: Cell<Option<Pixels>>,
}

#[derive(Clone)]
pub(super) struct Target {
    pub(super) card: Rc<Card>,
    pub(super) draft: Option<Key>,
    pub(super) document: Option<Document>,
    anchor: Weak<Anchor>,
}

impl Target {
    pub(super) fn new(card: &Card, draft: Option<Key>, w: &mut Window) -> Self {
        // Deck positions can be reused by a different draft, including the same file number.
        w.with_element_namespace(("attachment-deck", draft.unwrap_or_default()), |w| {
            w.with_global_id(("peek-anchor", card.id).into(), |id, w| {
                w.with_element_state(id, |state: Option<(Rc<Card>, Rc<Anchor>)>, _| {
                    let (current, anchor) = state
                        .filter(|(old, _)| match (&old.file, &card.file) {
                            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                            (None, None) => old.path == card.path,
                            _ => false,
                        })
                        .unwrap_or_else(|| {
                            let previewable =
                                card.file.as_ref().is_some_and(|f| f.supports_preview());
                            (
                                Rc::new(card.clone()),
                                Rc::new(Anchor {
                                    previewable,
                                    ..Default::default()
                                }),
                            )
                        });
                    let target = Self {
                        card: current.clone(),
                        draft,
                        document: None,
                        anchor: Rc::downgrade(&anchor),
                    };
                    (target, (current, anchor))
                })
            })
        })
    }

    pub(super) fn previewable(&self) -> bool {
        self.anchor.upgrade().is_some_and(|a| a.previewable)
            && self
                .document
                .as_ref()
                .is_none_or(Document::within_preview_limit)
    }

    pub(super) fn measure(&self, bounds: Bounds<Pixels>, lift: Pixels, w: &Window) {
        if let Some(anchor) = self.anchor.upgrade() {
            let base = bounds
                .intersects(&w.content_mask().bounds)
                .then(|| point(bounds.center().x, bounds.top() + lift));
            if anchor.base.replace(base) != base && anchor.held.get() {
                w.request_animation_frame();
            }
        }
    }

    pub(super) fn measure_document(&self, bounds: Bounds<Pixels>, w: &Window) {
        self.measure(bounds, bounds.size.height, w);
        if let Some(anchor) = self.anchor.upgrade() {
            anchor.document_top.set(Some(bounds.top()));
        }
    }

    pub(super) fn held(&self) -> bool {
        self.anchor.upgrade().is_some_and(|a| a.held.get())
    }

    fn same(&self, other: &Self) -> bool {
        self.anchor.ptr_eq(&other.anchor)
    }
}

#[derive(Default)]
struct TextPage {
    blocks: Vec<SharedString>,
    offset: u64,
    loading: Option<Task<()>>,
    failed: bool,
    scroll: ScrollHandle,
}

impl TextPage {
    fn read_more(&mut self, file: Arc<File>, cx: &mut Context<Self>) {
        if self.loading.is_some() || self.failed || self.offset >= file.bytes {
            return;
        }
        let offset = self.offset;
        self.loading = Some(cx.spawn(async move |page, cx| {
            let chunk = cx
                .background_spawn(async move { file.text_chunk(offset) })
                .await;
            let _ = page.update(cx, |page, cx| {
                page.loading = None;
                if let Some(chunk) = chunk {
                    page.offset += chunk.len() as u64;
                    // Only the last block can end mid-line. Keep older layouts and strings stable.
                    if let Some(last) = page.blocks.last_mut() {
                        if let Some((end, rest)) = chunk.split_once('\n') {
                            *last = format!("{last}{end}").into();
                            page.blocks.push(rest.to_owned().into());
                        } else {
                            *last = format!("{last}{chunk}").into();
                        }
                    } else {
                        page.blocks.push(chunk.into());
                    }
                } else {
                    page.failed = true;
                }
                cx.notify();
            });
        }));
    }
}

#[derive(Clone)]
enum Body {
    Image(Entity<Picture>),
    Text(Entity<TextPage>),
}

#[derive(Clone)]
struct Panel {
    target: Target,
    body: Body,
    scope: TextSelectionScopeId,
}

#[derive(Default)]
pub(crate) struct AttachmentPeek {
    hot: Option<Target>,
    opening: Option<Task<()>>,
    closing: Option<Task<()>>,
    panel: Option<Panel>,
    inside: bool,
    bounds: Bounds<Pixels>,
}

impl AttachmentPeek {
    pub(in crate::ui) fn covers_other_pane(
        &self,
        pane: TextSelectionScopeId,
        p: Point<Pixels>,
    ) -> bool {
        self.panel
            .as_ref()
            .is_some_and(|panel| panel.scope != pane && self.bounds.contains(&p))
    }

    pub(super) fn removing(&mut self, k: Key, id: u64) {
        if self
            .panel
            .as_ref()
            .map(|p| &p.target)
            .or(self.hot.as_ref())
            .is_some_and(|t| t.draft == Some(k) && t.card.id == id)
        {
            self.dismiss();
        }
    }

    pub(in crate::ui) fn dismiss(&mut self) -> bool {
        let visible = self.panel.is_some();
        if let Some(panel) = &self.panel
            && let Some(anchor) = panel.target.anchor.upgrade()
        {
            anchor.held.set(false);
        }
        *self = Self::default();
        visible
    }
}

impl Desktop {
    pub(super) fn hover_attachment(
        &mut self,
        target: &Target,
        over: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let peek = &mut self.attachment_peek;
        if !over {
            if peek.hot.as_ref().is_some_and(|hot| hot.same(target)) {
                peek.hot = None;
                peek.opening = None;
                cx.notify();
            }
            return;
        }
        if !target.previewable() || self.context_menu.is_some() {
            return;
        }
        peek.hot = Some(target.clone());
        peek.closing = None;
        if peek.panel.is_some() {
            self.show_attachment(target, w, cx);
        } else {
            peek.opening = Some(cx.spawn_in(w, async move |view, cx| {
                cx.background_executor().timer(DELAY).await;
                let _ = view.update_in(cx, |s, w, cx| {
                    if let Some(target) = s.attachment_peek.hot.clone()
                        && s.context_menu.is_none()
                    {
                        s.show_attachment(&target, w, cx);
                    }
                });
            }));
        }
    }

    pub(super) fn show_attachment(&mut self, target: &Target, w: &mut Window, cx: &mut Cx) {
        if let Some(doc) = target.document.clone() {
            if self
                .attachment_peek
                .panel
                .as_ref()
                .is_some_and(|p| p.target.same(target))
            {
                return;
            }
            let mut target = target.clone();
            self.attachment_peek.opening = Some(cx.spawn_in(w, async move |view, cx| {
                let result = cx.background_spawn(async move { doc.read() }).await;
                let _ = view.update_in(cx, |s, w, cx| {
                    if target
                        .anchor
                        .upgrade()
                        .is_none_or(|a| a.base.get().is_none())
                    {
                        return;
                    }
                    if let Some(file) = result {
                        Rc::make_mut(&mut target.card).file = Some(file);
                        s.present_attachment(&target, w, cx);
                    }
                });
            }));
        } else {
            self.present_attachment(target, w, cx);
        }
    }

    fn present_attachment(&mut self, target: &Target, w: &mut Window, cx: &mut Cx) {
        let Some(file) = target.card.file.clone() else {
            return;
        };
        let Some(anchor) = target.anchor.upgrade() else {
            return;
        };
        let peek = &mut self.attachment_peek;
        if let Some(old) = &peek.panel {
            if old.target.same(target) {
                return;
            }
            if let Some(a) = old.target.anchor.upgrade() {
                a.held.set(false);
            }
        }
        anchor.held.set(true);
        let body = if file.image {
            let picture = Self::attachment_picture(file, w, cx);
            cx.observe(&picture, |_, _, cx| cx.notify()).detach();
            Body::Image(picture)
        } else {
            let text = cx.new(|cx| {
                let mut page = TextPage::default();
                page.read_more(file, cx);
                page
            });
            cx.observe(&text, |_, _, cx| cx.notify()).detach();
            Body::Text(text)
        };
        peek.panel = Some(Panel {
            target: target.clone(),
            body,
            scope: TextSelectionScopeId::new(),
        });
        cx.notify();
    }

    pub(super) fn peek_menu(&mut self, target: &Target, w: &mut Window, cx: &mut Cx) -> Vec<Entry> {
        let peek = &mut self.attachment_peek;
        peek.opening = None;
        peek.closing = None;
        if let Some(panel) = &peek.panel
            && panel.target.same(target)
        {
            let scope = panel.scope;
            return self.copy_selection(scope, w, cx);
        }
        peek.dismiss();
        if !target.previewable() {
            return vec![];
        }
        let icon = if target.card.file.as_ref().is_some_and(|f| f.image) {
            Glyph::Image
        } else {
            Glyph::FileText
        };
        let target = target.clone();
        vec![
            Entry::new(tr("预览附件", "Preview attachment"), move |s, w, cx| {
                s.show_attachment(&target, w, cx)
            })
            .icon(icon),
        ]
    }

    pub(in crate::ui) fn attachment_overlay(&mut self, w: &mut Window, cx: &mut Cx) -> Option<Div> {
        let peek = &mut self.attachment_peek;
        if self.menu.is_some()
            || self.viewer.is_some()
            || self.devices.open()
            || self.drag.is_some()
        {
            peek.dismiss();
            return None;
        }
        let live = peek
            .panel
            .as_ref()
            .and_then(|p| Some((p.clone(), p.target.anchor.upgrade()?.base.get()?)));
        if let Some((panel, _)) = &live {
            if peek.hot.is_some()
                || peek.inside
                || self.context_menu.is_some()
                || (self.selecting_text && self.selection_owner == Some(panel.scope))
            {
                peek.closing = None;
            } else if peek.closing.is_none() {
                peek.closing = Some(cx.spawn(async move |view, cx| {
                    cx.background_executor().timer(DELAY).await;
                    let _ = view.update(cx, |s, cx| {
                        s.attachment_peek.dismiss();
                        cx.notify();
                    });
                }));
            }
        } else if peek.panel.is_some() {
            peek.dismiss();
        }
        let ms = if live.is_some() { 180. } else { 150. };
        let ((panel, base), alpha, active) =
            effects::presence("attachment-panel", live, ms, w, cx)?;
        let layout = panel.layout(base, w, cx);
        // Use one interpolation for origin and extent: an unchanged near edge stays fixed.
        let goal = Rect {
            x: layout.left,
            y: layout.edge - if layout.below { 0. } else { layout.height },
            w: layout.width,
            h: layout.height,
        };
        let rect = w.with_global_id("peek-bounds".into(), |id, w| {
            w.with_element_state(id, |motion: Option<Transition<Rect>>, w| {
                let mut motion = motion.unwrap_or_else(|| Transition::new(goal));
                (motion.sample(goal, 220., !cx.reduce_motion(), w), motion)
            })
        });
        let top = rect.y + (1. - alpha) * 8.;
        peek.bounds = Bounds::new(point(px(rect.x), px(top)), size(px(rect.w), px(rect.h)));
        let id = match &panel.body {
            Body::Image(img) => img.entity_id(),
            Body::Text(text) => text.entity_id(),
        };
        let layers = effects::timed_slots(
            "peek-content",
            [(id, (panel.clone(), layout), true)],
            true,
            150.,
            0.,
            w,
            cx,
        );
        let mut shell = div()
            .absolute()
            .left(px(rect.x))
            .top(px(top))
            .w(px(rect.w))
            .h(px(rect.h))
            .shadow_lg()
            .raised(cx)
            .rounded(px(crate::theme::radius(cx).xl.into()))
            .overflow_hidden()
            .opacity(alpha);
        for slot in layers {
            let (layer, geometry) = slot.data;
            let interactive = active && slot.active;
            let content = layer.render(geometry, interactive, w, cx);
            let mut frame = div()
                .id(("peek-layer", slot.key))
                .absolute()
                .left(px((rect.w - geometry.width) / 2.))
                .when(layout.below, |v| v.top_0())
                .when(!layout.below, |v| v.bottom_0())
                .w(px(geometry.width))
                .h(px(geometry.height))
                .opacity(slot.opacity);
            if interactive && matches!(layer.body, Body::Text(_)) {
                let owner = self.selection_owner.filter(|_| self.selecting_text);
                frame = frame.child(conversation::selection_pane(
                    content,
                    layer.scope,
                    owner,
                    cx,
                ));
            } else {
                frame = frame.child(content);
            }
            shell = shell.child(frame);
        }
        if !active {
            return Some(shell);
        }
        let target = panel.target;
        Some(
            div().absolute().inset_0().child(
                shell
                    .id("attachment-peek")
                    .occlude()
                    .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
                    .on_hover(cx.listener(|s, over: &bool, _, cx| {
                        s.attachment_peek.inside = *over;
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |s, _, w, cx| {
                            cx.stop_propagation();
                            s.attachment_context(&target, w, cx);
                        }),
                    ),
            ),
        )
    }
}

#[derive(Clone, Copy)]
struct Layout {
    left: f32,
    edge: f32,
    below: bool,
    width: f32,
    height: f32,
    scale: f32,
}

impl Panel {
    fn layout(&self, base: Point<Pixels>, w: &mut Window, cx: &mut Cx) -> Layout {
        let scale = f32::from(w.rem_size()) / 16.;
        let viewport = w.viewport_size();
        let gap = 9. * scale;
        let top = self
            .target
            .anchor
            .upgrade()
            .and_then(|a| a.document_top.get());
        let above = top.map_or_else(
            || f32::from(base.y) - (HEIGHT + 7.) * scale.max(1.),
            f32::from,
        ) - gap;
        let under = f32::from(base.y) + gap;
        let space = f32::from(viewport.height) - under;
        let below = above < 400. * scale + gap && space > above;
        let max_h = ((if below { space } else { above }) - gap).max(50. * scale);
        let max_w = (f32::from(viewport.width) - 2. * gap)
            .max(1.)
            .min(480. * scale);
        let (width, height) = match &self.body {
            Body::Image(picture) => {
                if let Picture::Ready(image) = picture.read(cx) {
                    let s = image.size(0);
                    let (x, y) = (s.width.0 as f32, s.height.0 as f32);
                    let fit = ((max_w - 16. * scale) / x)
                        .min((max_h.min(400. * scale) - 50. * scale) / y)
                        .min(1.);
                    (
                        (x * fit + 16. * scale).max(204. * scale).min(max_w),
                        y * fit + 50. * scale,
                    )
                } else {
                    (max_w.min(280. * scale), 150. * scale)
                }
            }
            Body::Text(page) => {
                let page = page.read(cx);
                let text = page.blocks.first().cloned().unwrap_or_default();
                let max = 360. * scale;
                let height = if page.offset > 2048 || text.lines().take(14).count() >= 14 {
                    max
                } else {
                    let mut probe = text_style(cx).child(text).into_any_element();
                    let measured = probe.layout_as_root(
                        size(
                            AvailableSpace::Definite(px((max_w - 40. * scale).max(1.))),
                            AvailableSpace::MaxContent,
                        ),
                        w,
                        cx,
                    );
                    (f32::from(measured.height) + 72. * scale).clamp(98. * scale, max)
                };
                (max_w, height)
            }
        };
        let left = (f32::from(base.x) - width / 2.)
            .min(f32::from(viewport.width) - gap - width)
            .max(gap);
        Layout {
            left,
            edge: if below { under } else { above },
            below,
            width,
            height: height.min(max_h),
            scale,
        }
    }

    fn render(&self, layout: Layout, active: bool, w: &mut Window, cx: &Cx) -> Div {
        let file = self.target.card.file.as_ref().unwrap();
        let colors = crate::theme::colors(cx);
        let unit = |v| px(v * layout.scale);
        let mut detail = file_summary(file);
        let body = match &self.body {
            Body::Image(picture) => {
                let picture = picture.read(cx);
                if let Picture::Ready(image) = picture {
                    let s = image.size(0);
                    detail = format!("{} × {}", s.width.0, s.height.0);
                    let file = file.clone();
                    // The caption has a minimum width, but the bitmap must keep its fitted aspect.
                    let height = (px(layout.height) - unit(50.)).max(px(1.));
                    let width = (height * (s.width.0 as f32 / s.height.0 as f32))
                        .min(px(layout.width) - unit(16.));
                    row()
                        .size_full()
                        .justify_center()
                        .id("peek-photo")
                        .when(active, |v| {
                            v.cursor_pointer().on_click(click(cx, move |s, w, cx| {
                                s.open_attachment(file.clone(), w, cx)
                            }))
                        })
                        .child(
                            img(image.clone())
                                .object_fit(ObjectFit::Contain)
                                .w(width)
                                .h(height),
                        )
                        .into_any_element()
                } else {
                    picture.placeholder(cx).into_any_element()
                }
            }
            Body::Text(page) => {
                let state = page.read(cx);
                let scroll = state.scroll.clone();
                let page = page.clone();
                let file = file.clone();
                let mut view = text_style(cx)
                    .size_full()
                    .id("peek-text")
                    .px(unit(12.))
                    .py(unit(10.))
                    .bg(rgb(colors.panel))
                    .rounded(unit(9.))
                    .track_scroll(&scroll)
                    .overflow_hidden();
                if active {
                    view = view.overflow_y_scroll().on_scroll(move |event, w, cx| {
                        let dy = event.delta.pixel_delta(w.line_height()).y;
                        if dy < px(0.) && scroll.max_offset().y + scroll.offset().y + dy <= px(100.)
                        {
                            page.update(cx, |p, cx| p.read_more(file.clone(), cx));
                        }
                    });
                }
                let mut lines = column().w_full().flex_none();
                for (i, block) in state.blocks.iter().enumerate() {
                    lines = if active {
                        lines.child(
                            base::SelectableText::new(("attachment-text", i), block.clone())
                                .document_order(i as u64),
                        )
                    } else {
                        lines.child(block.clone())
                    };
                }
                if state.failed {
                    lines = lines.child(tr("无法预览文本", "Text unavailable"));
                } else if state.blocks.is_empty() {
                    lines = lines.child(if state.loading.is_some() {
                        tr("加载中…", "Loading…")
                    } else {
                        tr("空文件", "Empty file")
                    });
                }
                view.child(lines).into_any_element()
            }
        };
        let mut bar = row()
            .flex_none()
            .h(unit(42.))
            .px(unit(12.))
            .gap(unit(8.))
            .text_size(type_size(13.))
            .child(div().text_color(rgb(colors.accent)).child(glyph(
                if file.image {
                    Glyph::Image
                } else {
                    Glyph::FileText
                },
                16.,
            )))
            .child(
                div()
                    .id("peek-name")
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(name(file))
                    .when(active && self.target.document.is_some(), |label| {
                        label.tooltip(e_native_ui::components::tooltip(name(file)))
                    }),
            )
            .child(
                div()
                    .text_size(type_size(11.))
                    .text_color(rgb(colors.text_secondary))
                    .child(detail),
            );
        if active {
            let target = self.target.clone();
            bar = bar.child(
                tool(
                    w,
                    cx,
                    "peek-more",
                    Glyph::Ellipsis,
                    tr("更多操作", "More actions"),
                )
                .on_click(click(cx, move |s, w, cx| {
                    s.attachment_context(&target, w, cx)
                })),
            );
        }
        if !active {
            bar = bar.child(div().w(unit(22.)));
        }
        let content = div()
            .flex_1()
            .min_h_0()
            .mx(unit(8.))
            .overflow_hidden()
            .rounded(unit(9.))
            .child(body);
        let view = column().size_full().text_color(rgb(colors.text));
        if layout.below {
            view.pb(unit(8.)).child(bar).child(content)
        } else {
            view.pt(unit(8.)).child(content).child(bar)
        }
    }
}

fn text_style(cx: &App) -> Div {
    div()
        .font(mono_font(cx))
        .text_size(mono(cx, 13.))
        .line_height(type_size(22.))
}
