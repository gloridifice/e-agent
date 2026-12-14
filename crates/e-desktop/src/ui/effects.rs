use super::*;
use std::{cell::Cell, rc::Rc};

// Keep transient animation state only while its control is on screen.
fn frame<S: 'static, R>(
    id: impl Into<ElementId>,
    w: &mut Window,
    draw: impl FnOnce(Option<S>, &mut Window) -> (R, S),
) -> R {
    w.with_global_id(id.into(), |key, w| w.with_element_state(key, draw))
}

pub(super) fn mix(from: u32, to: u32, t: f32) -> Rgba {
    rgb(from).blend(rgb(to).opacity(t))
}

pub(super) fn fade(
    id: impl Into<ElementId>,
    selected: bool,
    ms: f32,
    w: &mut Window,
    cx: &App,
) -> f32 {
    let target = f32::from(selected);
    frame(id, w, |state, w| {
        let mut value = state.unwrap_or_else(|| Transition::new(target));
        (value.sample(target, ms, !cx.reduce_motion(), w), value)
    })
}

pub(super) fn hover(
    id: &ElementId,
    w: &mut Window,
    cx: &App,
) -> (f32, impl Fn(&bool, &mut Window, &mut App) + use<>) {
    let (over, change) = hover_state(id, w);
    let amount = w.with_element_namespace("hover", |w| fade(id.clone(), over, 100., w, cx));
    (amount, change)
}

fn hover_state(
    id: &ElementId,
    w: &mut Window,
) -> (bool, impl Fn(&bool, &mut Window, &mut App) + use<>) {
    let over = frame(id.clone(), w, |state: Option<Rc<Cell<bool>>>, _| {
        let over = state.unwrap_or_default();
        (over.clone(), over)
    });
    (over.get(), move |over_now, w, _| {
        if over.replace(*over_now) != *over_now {
            w.refresh();
        }
    })
}

pub(super) struct Handle {
    pub hit: Stateful<Div>,
    pub color: Rgba,
    pub growth: f32,
}

impl Handle {
    pub fn new(id: impl Into<ElementId>, hit: Div, held: bool, w: &mut Window, cx: &App) -> Self {
        let colors = crate::theme::colors(cx);
        let id = id.into();
        let (over, change) = hover_state(&id, w);
        let highlight = fade(id.clone(), over || held, 140., w, cx);
        let press =
            w.with_element_namespace("handle-press", |w| fade(id.clone(), held, 100., w, cx));
        Self {
            hit: hit.id(id).on_hover(change),
            color: mix(colors.activity, colors.accent, highlight).opacity(0.7 + 0.3 * highlight),
            growth: 2. * press,
        }
    }

    pub fn bar(self, vertical: bool) -> Stateful<Div> {
        let thickness = px(3. + self.growth);
        let length = px(48.);
        self.hit
            .flex()
            .items_center()
            .justify_center()
            .cursor(if vertical {
                CursorStyle::ResizeLeftRight
            } else {
                CursorStyle::ResizeUpDown
            })
            .child(
                div()
                    .rounded_full()
                    .w(if vertical { thickness } else { length })
                    .h(if vertical { length } else { thickness })
                    .bg(self.color),
            )
    }
}

pub(super) fn interactive(
    id: impl Into<ElementId>,
    w: &mut Window,
    cx: &App,
) -> (Stateful<Div>, f32) {
    let id = id.into();
    let (amount, change) = hover(&id, w, cx);
    (row().id(id).on_hover(change), amount)
}

struct Switch<T> {
    from: T,
    to: T,
    progress: Transition<f32>,
    forward: bool,
}

// Reverse an in-flight switch from its current opacity rather than restarting it.
pub(super) fn switch<T: Copy + PartialEq + 'static>(
    id: impl Into<ElementId>,
    target: T,
    ms: f32,
    w: &mut Window,
    cx: &App,
) -> (T, f32) {
    frame(id, w, |state: Option<Switch<T>>, w| {
        let mut s = state.unwrap_or(Switch {
            from: target,
            to: target,
            progress: Transition::new(1.),
            forward: true,
        });
        if target != s.to {
            if target == s.from {
                std::mem::swap(&mut s.from, &mut s.to);
                s.forward = !s.forward;
            } else {
                s.from = s.to;
                s.to = target;
                s.forward = true;
                s.progress = Transition::new(0.);
            }
        }
        let t = s
            .progress
            .sample(f32::from(s.forward), ms, !cx.reduce_motion(), w);
        let t = if s.forward { t } else { 1. - t };
        ((s.from, t), s)
    })
}

pub(super) fn row_height(w: &Window) -> f32 {
    (f32::from(w.rem_size()) * 1.35 + 6.).max(30.)
}

#[derive(Default)]
pub(crate) struct TabMotion {
    entering: std::collections::HashMap<Key, Instant>,
    leaving: Vec<Exit>,
}
struct Exit {
    dock: Id,
    index: usize,
    title: String,
    width: Pixels,
    started: Instant,
}

const TAB_SECONDS: f32 = 0.16;
fn remaining(at: Instant) -> f32 {
    (1. - at.elapsed().as_secs_f32() / TAB_SECONDS)
        .max(0.)
        .powi(3)
}

impl TabMotion {
    pub(crate) fn open(&mut self, key: Key) {
        self.entering.insert(key, Instant::now());
    }
    pub(crate) fn close(&mut self, dock: Id, index: usize, title: String, width: Pixels) {
        self.leaving.push(Exit {
            dock,
            index,
            title,
            width,
            started: Instant::now(),
        });
    }
    pub(super) fn tick(&mut self, animate: bool, w: &Window) {
        self.entering.retain(|_, at| animate && remaining(*at) > 0.);
        self.leaving
            .retain(|exit| animate && remaining(exit.started) > 0.);
        if !self.entering.is_empty() || !self.leaving.is_empty() {
            w.request_animation_frame();
        }
    }
    // One scroll child per live tab, even while a neighbour is shrinking away.
    pub(super) fn slot(&self, dock: &Dock, index: usize, tab: Stateful<Div>, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        let radius = crate::theme::radius(cx);
        let mut slot = row().flex_shrink_0();
        let ghost = |exit: &Exit| {
            let a = remaining(exit.started);
            div().w(exit.width * a).opacity(a).overflow_hidden().child(
                row()
                    .w(exit.width)
                    .h(px(33.))
                    .rounded(px(radius.md.into()))
                    .pl(px(31.))
                    .bg(rgb(colors.hover).opacity(0.55))
                    .child(div().truncate().child(exit.title.clone())),
            )
        };
        let leaving = || self.leaving.iter().filter(|exit| exit.dock == dock.id);
        for exit in leaving().filter(|exit| exit.index == index) {
            slot = slot.child(ghost(exit));
        }
        let key = dock.tabs[index];
        if let Some(at) = self.entering.get(&key) {
            let t = 1. - remaining(*at);
            slot = slot.child(
                div()
                    .max_w(px(238. * t))
                    .overflow_hidden()
                    .opacity(t)
                    .child(tab),
            );
        } else {
            slot = slot.child(tab);
        }
        if index + 1 == dock.tabs.len() {
            for exit in leaving().filter(|exit| exit.index > index) {
                slot = slot.child(ghost(exit));
            }
        }
        slot
    }
    pub(super) fn opening(&self, key: Key) -> bool {
        self.entering.contains_key(&key)
    }
}

pub(super) fn marker(
    mut rows: Div,
    project: usize,
    active: Option<usize>,
    w: &mut Window,
    cx: &App,
) -> Div {
    let colors = crate::theme::colors(cx);
    let (old, progress) = switch(("marker", project), active, 200., w, cx);
    let height = row_height(w);
    let bar = |index: f32, alpha: f32| {
        div()
            .absolute()
            .left_0()
            .top(px(index * height + (height - 17.) * 0.5))
            .w(px(3.))
            .h(px(16.))
            .rounded_full()
            .bg(rgb(colors.accent).opacity(alpha))
    };
    if let Some(b) = active {
        let nearby = old.is_some_and(|a| a.abs_diff(b) <= 3);
        let position = frame(("marker-position", project), w, |state, w| {
            let mut y = state.unwrap_or_else(|| Transition::new(b as f32));
            (
                y.sample(b as f32, 200., nearby && !cx.reduce_motion(), w),
                y,
            )
        });
        if nearby {
            return rows.child(bar(position, 1.));
        }
    }
    if let Some(i) = old
        && progress < 1.
    {
        rows = rows.child(bar(i as f32, 1. - progress));
    }
    if let Some(i) = active {
        rows = rows.child(bar(i as f32, progress));
    }
    rows
}

pub(super) fn status(id: impl Into<ElementId>, state: Status, w: &mut Window, cx: &App) -> Div {
    let (old, t) = switch(id, state, 140., w, cx);
    let layer = |state, alpha| {
        super::status_icon(state, cx)
            .absolute()
            .inset_0()
            .opacity(alpha)
    };
    row()
        .relative()
        .size(px(14.))
        .flex_shrink_0()
        .when(t < 1., |d| d.child(layer(old, 1. - t)))
        .child(layer(state, t))
}
