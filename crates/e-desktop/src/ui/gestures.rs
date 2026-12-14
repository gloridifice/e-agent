use super::*;
use crate::{layout::Grip, settings::Preview};

pub enum Drag {
    Tabs {
        from: Id,
        tab: Option<Key>,
        clicks: usize,
        start: Point<Pixels>,
        at: Option<Point<Pixels>>,
        target: Option<DropTarget>,
    },
    Grip {
        grip: Grip,
        original: Layout,
    },
    Fold {
        dock: Id,
        edge: Edge,
        restored_grip: Option<Id>,
        start: Point<Pixels>,
        original: Layout,
    },
    Detail {
        key: Key,
        rect: Rect,
        start: Pixels,
        start_width: f32,
        moved: bool,
        original: Preview,
        auto: bool,
        show_empty: bool,
    },
}

impl Desktop {
    pub(super) fn corner_handle(
        &self,
        id: Id,
        rect: Rect,
        w: &mut Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        const BLEED: Pixels = px(3.);
        let held = matches!(self.drag, Some(Drag::Tabs { from, tab: None, .. }) if from == id);
        let effects::Handle { hit, color, growth } =
            effects::Handle::new(("dock-corner", id), div(), held, w, cx);
        hit.absolute()
            .left(px(rect.x + rect.w) - ACTION_INSET)
            .top(px(rect.y) - BLEED)
            .w(ACTION_INSET + BLEED)
            .h(px(28.) + BLEED)
            .cursor(if cfg!(windows) {
                // GPUI's Windows backend maps OpenHand and ClosedHand to the arrow.
                CursorStyle::PointingHand
            } else if held {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e, _, cx| s.begin_tabs(id, None, e, cx)),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        let line_width = 4. + growth;
                        let r = DOCK_RADIUS;
                        let x = bounds.right() - BLEED - r;
                        let y = bounds.top() + BLEED + r;
                        let inset = (90_f32 - 64.) / 2.;
                        let (sin, cos) = inset.to_radians().sin_cos();
                        let mut path =
                            PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                                line_width,
                                line_cap: LineCap::Round,
                                ..Default::default()
                            }));
                        path.move_to(point(x + r * sin, y - r * cos));
                        path.arc_to(
                            point(r, r),
                            px(0.),
                            false,
                            true,
                            point(x + r * cos, y - r * sin),
                        );
                        if let Ok(path) = path.build() {
                            w.paint_path(path, color);
                        }
                    },
                )
                .size_full(),
            )
    }
    pub(super) fn split_bar(&self, g: Grip, w: &mut Window, cx: &Cx) -> impl IntoElement {
        let held = match &self.drag {
            Some(Drag::Grip { grip, .. }) => grip.id == g.id,
            Some(Drag::Fold { restored_grip, .. }) => *restored_grip == Some(g.id),
            _ => false,
        };
        effects::Handle::new(("split", g.id), place(g.rect), held, w, cx)
            .bar(g.vertical)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, _, cx| {
                    s.drag = Some(Drag::Grip {
                        grip: g,
                        original: s.layout.clone(),
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }
    pub(super) fn folded(
        &self,
        id: Id,
        edge: Edge,
        r: Rect,
        w: &mut Window,
        cx: &Cx,
    ) -> impl IntoElement {
        let held = matches!(&self.drag, Some(Drag::Fold { dock, .. }) if *dock == id);
        effects::Handle::new(("folded", id), place(r), held, w, cx)
            .bar(matches!(edge, Edge::Left | Edge::Right))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    s.drag = Some(Drag::Fold {
                        dock: id,
                        edge,
                        restored_grip: None,
                        start: e.position,
                        original: s.layout.clone(),
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }
    pub(super) fn begin_tabs(
        &mut self,
        from: Id,
        tab: Option<Key>,
        e: &MouseDownEvent,
        cx: &mut Cx,
    ) {
        self.layout.focus(from);
        self.drag = Some(Drag::Tabs {
            from,
            tab,
            clicks: e.click_count,
            start: e.position,
            at: None,
            target: None,
        });
        cx.stop_propagation();
        cx.notify();
    }
    fn drop_target(&self, p: Point<Pixels>, from: Id, tab: Option<Key>) -> Option<DropTarget> {
        let x = f32::from(p.x);
        let y = f32::from(p.y);
        let mut dest = self.layout.target(self.viewport, x, y)?;
        let all = tab.is_none() || self.layout.dock(from)?.tabs.len() == 1;
        if all && self.layout.docks().len() == 1 {
            return None;
        }
        if let Some(id) = dest.dock {
            if all && from == id {
                return None;
            }
            let list = self.tab_scroll.get(&id)?;
            let bounds = list.bounds();
            if p.y > bounds.top() - px(8.) && p.y < bounds.bottom() + px(8.) {
                let mut offset = list.offset();
                if p.x < bounds.left() + px(14.) {
                    offset.x = (offset.x + px(15.)).min(px(0.));
                }
                if p.x > bounds.right() - px(14.) {
                    offset.x = (offset.x - px(15.)).max(-list.max_offset().x);
                }
                list.set_offset(offset);
                let mut line = bounds.left();
                let mut index = 0;
                for i in 0..self.layout.dock(id)?.tabs.len() {
                    let b = list.bounds_for_item(i)?;
                    if p.x < b.center().x + offset.x {
                        break;
                    }
                    index = i + 1;
                    line = b.right() + offset.x;
                }
                dest.zone = Zone::Insert(index);
                dest.hint = Rect {
                    x: line.clamp(bounds.left(), bounds.right()).into(),
                    y: bounds.top().into(),
                    w: 3.,
                    h: bounds.size.height.into(),
                };
            }
        }
        Some(dest)
    }
    pub(super) fn drag_to(&mut self, p: Point<Pixels>, cx: &mut Cx) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        let x = f32::from(p.x);
        let y = f32::from(p.y);
        match &mut drag {
            Drag::Tabs {
                from,
                tab,
                start,
                at,
                target,
                ..
            } => {
                if at.is_some() || (p.x - start.x).abs() + (p.y - start.y).abs() > px(5.) {
                    *at = Some(p);
                    *target = self.drop_target(p, *from, *tab);
                }
            }
            Drag::Grip { grip, .. } => self.layout.resize(grip.id, self.viewport, x, y),
            Drag::Fold {
                dock,
                edge,
                restored_grip,
                start,
                original,
            } => {
                let dx = p.x - start.x;
                let dy = p.y - start.y;
                let delta = match edge {
                    Edge::Left => dx,
                    Edge::Right => -dx,
                    Edge::Top => dy,
                    Edge::Bottom => -dy,
                };
                if delta > px(6.) {
                    self.layout = original.clone();
                    self.layout.toggle_fold(*dock);
                    let geo = self.layout.geometry(self.viewport);
                    if let Some((_, r)) = geo.docks.iter().find(|(id, _)| id == dock) {
                        let edge_at = match edge {
                            Edge::Left => r.x + r.w,
                            Edge::Right => r.x,
                            Edge::Top => r.y + r.h,
                            Edge::Bottom => r.y,
                        };
                        if let Some(g) = geo.grips.iter().find(|g| {
                            g.vertical == matches!(edge, Edge::Left | Edge::Right)
                                && if g.vertical {
                                    (g.rect.x - edge_at).abs() <= 8.5
                                        && r.y >= g.rect.y
                                        && r.y < g.rect.y + g.rect.h
                                } else {
                                    (g.rect.y - edge_at).abs() <= 8.5
                                        && r.x >= g.rect.x
                                        && r.x < g.rect.x + g.rect.w
                                }
                        }) {
                            *restored_grip = Some(g.id);
                            self.layout.resize(g.id, self.viewport, x, y);
                        }
                    }
                }
            }
            Drag::Detail {
                key,
                rect,
                moved,
                start,
                start_width,
                original,
                ..
            } => {
                let delta = f32::from(*start - p.x);
                let click_slop = if *start_width == 0. { 3. } else { 0. };
                if delta.abs() > click_slop || *moved {
                    *moved = true;
                    let c = self.chats.get_mut(key).unwrap();
                    let width = if *start_width > 0. {
                        *start_width + delta
                    } else {
                        rect.x + rect.w - x
                    }
                    .min(rect.w - CHAT_MIN);
                    c.prefs.hidden = width < PREVIEW_MIN;
                    c.auto_hidden = false;
                    c.show_empty = true;
                    c.prefs.fraction = if c.prefs.hidden {
                        original.fraction
                    } else {
                        width / rect.w
                    };
                }
            }
        }
        self.drag = Some(drag);
        cx.notify();
    }
    pub(super) fn release(&mut self, e: &MouseUpEvent, w: &mut Window, cx: &mut Cx) {
        if matches!(self.drag, Some(Drag::Detail { .. })) {
            self.drag_to(e.position, cx);
        }
        let Some(drag) = self.drag.take() else { return };
        match drag {
            Drag::Tabs {
                from,
                tab,
                clicks,
                at,
                target,
                ..
            } => {
                if at.is_none() {
                    if let Some(k) = tab {
                        self.activate(k, Some(from), w, cx);
                    }
                    if clicks == 2 {
                        self.layout.toggle_max(from);
                    }
                } else if let Some(dest) = target {
                    self.layout.move_tabs(from, tab, dest);
                    self.sync_current();
                }
            }
            Drag::Grip { grip, original } => {
                let p = e.position;
                for (id, r) in original.geometry(self.viewport).docks {
                    let near = if grip.vertical {
                        (r.x + r.w - grip.rect.x).abs() < 1. && f32::from(p.x) < r.x + 100.
                            || (r.x - grip.rect.x - grip.rect.w).abs() < 1.
                                && f32::from(p.x) > r.x + r.w - 100.
                    } else {
                        (r.y + r.h - grip.rect.y).abs() < 1. && f32::from(p.y) < r.y + 80.
                            || (r.y - grip.rect.y - grip.rect.h).abs() < 1.
                                && f32::from(p.y) > r.y + r.h - 80.
                    };
                    if near {
                        let mut folded = original.clone();
                        folded.toggle_fold(id);
                        if folded.dock(id).is_some_and(|d| d.folded.is_some()) {
                            self.layout = folded;
                            break;
                        }
                    }
                }
            }
            Drag::Fold { dock, .. } => {
                if self.layout.dock(dock).is_some_and(|d| d.folded.is_some()) {
                    self.layout.toggle_fold(dock);
                }
                self.sync_current();
            }
            Drag::Detail { key, moved, .. } => {
                if !moved {
                    self.chats.get_mut(&key).unwrap().toggle();
                }
            }
        }
        cx.notify();
    }
    pub(crate) fn cancel(&mut self) {
        match self.drag.take() {
            Some(Drag::Grip { original, .. } | Drag::Fold { original, .. }) => {
                self.layout = original
            }
            Some(Drag::Detail {
                key,
                original,
                auto,
                show_empty,
                ..
            }) => {
                if let Some(c) = self.chats.get_mut(&key) {
                    c.prefs = original;
                    c.auto_hidden = auto;
                    c.show_empty = show_empty;
                }
            }
            _ => {}
        }
    }
    pub(super) fn paint_drag(
        &mut self,
        mut root: Stateful<Div>,
        w: &mut Window,
        animate: bool,
    ) -> Stateful<Div> {
        if !matches!(
            self.drag,
            Some(Drag::Tabs {
                target: Some(_),
                ..
            })
        ) {
            self.hint = None;
        }
        if let Some(Drag::Tabs {
            from,
            tab,
            at: Some(p),
            target,
            ..
        }) = &self.drag
        {
            if let Some(dest) = target {
                root = root.child(
                    place(
                        self.hint
                            .get_or_insert_with(|| Transition::new(dest.hint))
                            .sample(dest.hint, 110., animate && dest.hint.w > 3., w),
                    )
                    .rounded(px(12.))
                    .bg(rgba(if dest.hint.w == 3. {
                        0xffbc96ff
                    } else {
                        0xffbc9626
                    }))
                    .border_1()
                    .border_color(rgba(0xffbc9699)),
                );
            }
            let name = tab.map_or_else(
                || {
                    format!(
                        "Dock · {} 个标签页",
                        self.layout.dock(*from).unwrap().tabs.len()
                    )
                },
                |k| self.title(k),
            );
            root = root.child(
                div()
                    .absolute()
                    .left(p.x + px(12.))
                    .top(p.y + px(10.))
                    .cursor(CursorStyle::ClosedHand)
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(9.))
                    .bg(rgb(0x423b41))
                    .child(name),
            );
        }
        root
    }
}
