use super::*;
pub(crate) use e_native_ui::components::motion::entrance;
pub(super) use e_native_ui::components::motion::{
    Handle, SlotFrame, changed, fade, hover_state, interactive, mix, presence, scalar, slots,
    timed_slots,
};
use e_native_ui::components::motion::{scalar_when, switch};

pub(super) fn row_height(w: &Window) -> f32 {
    (f32::from(w.rem_size()) * 1.35 + 6.).max(30.)
}

pub(super) fn agent_row_height(w: &Window) -> f32 {
    (f32::from(w.rem_size()) * 1.25).max(20.)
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
    active: Option<f32>,
    w: &mut Window,
    cx: &App,
) -> Div {
    let colors = crate::theme::colors(cx);
    let (old, progress) = switch(("marker", project), active, 200., w, cx);
    let height = row_height(w);
    let bar = |top: f32, alpha: f32| {
        div()
            .absolute()
            .left_0()
            .top(px(top + (height - 17.) * 0.5))
            .w(px(3.))
            .h(px(16.))
            .rounded_full()
            .bg(rgb(colors.accent).opacity(alpha))
    };
    if let Some(b) = active {
        let nearby = old.is_some_and(|a| (a - b).abs() <= 3. * height);
        let position = scalar_when(("marker-position", project), b, 200., nearby, w, cx);
        if nearby {
            return rows.child(bar(position, 1.));
        }
    }
    if let Some(i) = old
        && progress < 1.
    {
        rows = rows.child(bar(i, 1. - progress));
    }
    if let Some(i) = active {
        rows = rows.child(bar(i, progress));
    }
    rows
}

pub(super) fn status(
    id: impl Into<ElementId>,
    state: Status,
    draft: bool,
    w: &mut Window,
    cx: &App,
) -> Div {
    let state = (state, draft && state == Status::Idle);
    let (old, t) = switch(id, state, 140., w, cx);
    let icon = |(state, draft): (Status, bool)| {
        if draft {
            super::draft_icon(cx)
        } else {
            super::status_icon(state, cx)
        }
    };
    let current = icon(state);
    if t >= 1. {
        return current;
    }
    row()
        .relative()
        .size(px(14.))
        .flex_shrink_0()
        .child(icon(old).absolute().inset_0().opacity(1. - t))
        .child(current.absolute().inset_0().opacity(t))
}
