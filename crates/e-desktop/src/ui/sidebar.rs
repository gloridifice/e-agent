use super::*;
use std::path::PathBuf;

pub(super) fn reminder_button(key: Key, marked: bool, w: &mut Window, cx: &Cx) -> Stateful<Div> {
    let colors = crate::theme::colors(cx);
    let (ink, hover_ink, label) = if marked {
        (
            colors.warning,
            colors.warning,
            tr("清除待办标记", "Clear TODO reminder"),
        )
    } else {
        (
            colors.text_muted,
            colors.text,
            tr("标记为待办", "Mark as TODO"),
        )
    };
    let (button, t) =
        e_native_ui::components::motion::interactive(("conversation-todo", key), w, cx);
    button
        .size(SIDEBAR_TOOL_SIZE)
        .flex_shrink_0()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .role(Role::Button)
        .aria_label(label)
        .tooltip(e_native_ui::components::tooltip(label))
        .bg(rgb(colors.text).opacity(t * 0.10))
        .active(|s| s.bg(rgb(colors.active)))
        .child(
            glyph(Glyph::Todo, 16.)
                .flex_shrink_0()
                .text_color(e_native_ui::components::motion::mix(ink, hover_ink, t)),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(click(cx, move |s, _, _| s.set_reminder(key, !marked)))
}

pub(super) fn reminder_badge(cx: &Cx) -> Div {
    let colors = crate::theme::colors(cx);
    row()
        .w(px(14.))
        .h_full()
        .flex_shrink_0()
        .justify_center()
        .child(
            glyph(Glyph::Todo, 16.)
                .flex_shrink_0()
                .text_color(rgb(colors.warning)),
        )
}

#[derive(Clone)]
pub(super) enum Source {
    Project(PathBuf),
    Session(Key),
}

impl Source {
    pub(super) fn bind(self, row: Stateful<Div>, draggable: bool, cx: &Cx) -> Stateful<Div> {
        if !draggable {
            return row.on_click(click(cx, move |s, w, cx| self.activate(s, w, cx)));
        }
        row.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |s, e: &MouseDownEvent, _, _| {
                s.drag = Some(Drag::Sidebar(Box::new(SidebarDrag {
                    source: self.clone(),
                    start: e.position,
                    at: None,
                    released: false,
                    shifts: Vec::new(),
                    tick: Instant::now(),
                })));
            }),
        )
    }

    fn activate(&self, s: &mut Desktop, w: &mut Window, cx: &mut Cx) {
        match self {
            Self::Project(path) => {
                if !s.collapsed.remove(path) {
                    s.collapsed.insert(path.clone());
                } else if path.as_os_str().is_empty() {
                    s.project_scroll.set_offset(point(px(0.), px(0.)));
                }
            }
            Self::Session(key) if s.chats.contains_key(key) => s.open_sidebar_session(*key, w, cx),
            _ => {}
        }
    }
}

pub struct SidebarDrag {
    source: Source,
    start: Point<Pixels>,
    at: Option<Point<Pixels>>,
    released: bool,
    shifts: Vec<Option<Transition<f32>>>,
    tick: Instant,
}

impl SidebarDrag {
    pub(super) fn update(&mut self, p: Point<Pixels>) {
        if !self.released
            && (self.at.is_some()
                || (p.x - self.start.x).abs() + (p.y - self.start.y).abs() > px(5.))
        {
            self.at = Some(p);
        }
    }

    pub(super) fn ghost(&self, desktop: &Desktop, cx: &App) -> Option<Div> {
        let p = self.at?;
        let name = match &self.source {
            Source::Project(path) => path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
            Source::Session(key) => desktop.title(*key),
        };
        Some(
            div()
                .absolute()
                .left(p.x + px(12.))
                .top(p.y + px(10.))
                .max_w(px(280.))
                .truncate()
                .px(px(12.))
                .py(px(6.))
                .rounded(px(crate::theme::radius(cx).md.into()))
                .bg(rgb(crate::theme::colors(cx).active))
                .opacity(0.88)
                .child(name),
        )
    }

    fn pointer_y(&mut self, scroll: &ScrollHandle, w: &mut Window) -> Option<f32> {
        let p = self.at?;
        let bounds = scroll.bounds();
        let now = Instant::now();
        let dt = now.duration_since(self.tick).as_secs_f32().min(0.04);
        self.tick = now;
        if !bounds.contains(&p) {
            return None;
        }
        let mut offset = scroll.offset();
        let y = f32::from(p.y - bounds.top());
        let speed = (32. - y).max(0.) - (32. - f32::from(bounds.bottom() - p.y)).max(0.);
        if !self.released && speed != 0. {
            let next = (offset.y + px(speed * 22. * dt)).clamp(-scroll.max_offset().y, px(0.));
            if next != offset.y {
                offset.y = next;
                scroll.set_offset(offset);
                w.request_animation_frame();
            }
        }
        Some(y - f32::from(offset.y))
    }
}

struct Slot {
    index: usize,
    top: f32,
    bottom: f32,
}

struct Outline {
    branch: Option<usize>,
    slots: Vec<Slot>,
    from: usize,
}

impl Outline {
    fn measure(source: &Source, frames: &[ProjectFrame], w: &Window) -> Option<Self> {
        let mut slots = Vec::new();
        match source {
            Source::Project(path) => {
                for (index, frame) in frames.iter().enumerate().skip(1) {
                    if frame.project.active && matches!(frame.project.key, ProjectKey::Local(_)) {
                        slots.push(Slot {
                            index,
                            top: frame.top,
                            bottom: frame.branch_top + frame.height + project_gap(frame.reveal),
                        });
                    }
                }
                let from = slots.iter().position(
                    |s| matches!(&frames[s.index].project.key, ProjectKey::Local(p) if p == path),
                )?;
                Some(Self {
                    branch: None,
                    slots,
                    from,
                })
            }
            Source::Session(key) => {
                let branch = frames.iter().position(|f| {
                    f.expanded && f.sessions.iter().any(|s| s.active && s.key.0 == *key)
                })?;
                let frame = &frames[branch];
                let mut top = frame.branch_top;
                let row = effects::row_height(w);
                let child = effects::agent_row_height(w);
                let mut index = 0;
                for group in frame.sessions.chunk_by(|a, b| a.key.0 == b.key.0) {
                    let children = group
                        .iter()
                        .filter(|s| s.key.1.is_some())
                        .map(|s| s.extent)
                        .sum();
                    let parent = &group[0];
                    let bottom =
                        top + if parent.key.1.is_none() {
                            bot::height(row, frame.bot == Some(parent.key.0)) * parent.extent
                        } else {
                            0.
                        } + agent_group_height(children, row, child);
                    if parent.active && parent.key.1.is_none() && frame.bot != Some(parent.key.0) {
                        slots.push(Slot { index, top, bottom });
                    }
                    index += group.len();
                    top = bottom;
                }
                let from = slots
                    .iter()
                    .position(|s| frame.sessions[s.index].key.0 == *key)?;
                Some(Self {
                    branch: Some(branch),
                    slots,
                    from,
                })
            }
        }
    }

    // Use unshifted positions so that opening the gap cannot change the drop target.
    fn target(&self, y: f32) -> Option<usize> {
        if y < self.slots[0].top - 4.
            || (self.branch.is_some() && y > self.slots.last()?.bottom + 6.)
        {
            return None;
        }
        let gap = self.slots.partition_point(|s| (s.top + s.bottom) * 0.5 < y);
        Some(gap - usize::from(gap > self.from))
    }

    fn apply(&self, desktop: &mut Desktop, frames: &[ProjectFrame], to: usize) {
        if self.from == to {
            return;
        }
        if let Some(branch) = self.branch {
            let frame = &frames[branch];
            let key = |s: &Slot| frame.sessions[s.index].key.0;
            // Permute visible ranks, leaving hidden conversations in their original slots.
            let mut ranks: Vec<_> = self
                .slots
                .iter()
                .map(|s| desktop.chats[&key(s)].session.row_order.unwrap_or(key(s)))
                .collect();
            let rank = ranks.remove(to);
            ranks.insert(self.from, rank);
            for (slot, rank) in self.slots.iter().zip(ranks) {
                desktop.chats.get_mut(&key(slot)).unwrap().session.row_order = Some(rank);
            }
            match &frame.project.key {
                ProjectKey::Local(path) => {
                    desktop.ordered_groups.insert(path.clone());
                }
                ProjectKey::Remote(ws) => {
                    if let Some(page) = desktop.remote.get_mut(ws) {
                        page.keys
                            .sort_by_key(|k| desktop.chats[k].session.row_order.unwrap_or(*k));
                    }
                }
            }
        } else {
            let index = |i: usize| frames[self.slots[i].index].project.data;
            let path = desktop.projects.remove(index(self.from));
            desktop.projects.insert(index(to), path);
        }
    }

    fn preview(
        &self,
        frames: &mut [ProjectFrame],
        to: usize,
        drag: &mut SidebarDrag,
        w: &mut Window,
        cx: &App,
    ) -> f32 {
        let from = self.from;
        let height = self.slots[from].bottom - self.slots[from].top;
        let line = if to > from {
            self.slots[to].bottom - height
        } else {
            self.slots[to].top
        };
        drag.shifts.resize_with(self.slots.len(), || None);
        let animate = !drag.released && !cx.reduce_motion();
        for (i, slot) in self.slots.iter().enumerate() {
            let target = if i == from {
                line - slot.top
            } else if from < i && i <= to {
                -height
            } else if to <= i && i < from {
                height
            } else {
                0.
            };
            if i != from && target == 0. && drag.shifts[i].is_none() {
                continue;
            }
            let shift = drag.shifts[i]
                .get_or_insert_with(|| Transition::new(0.))
                .sample(target, 120., animate && i != from, w);
            let opacity = if !drag.released && i == from {
                0.18
            } else {
                1.
            };
            if let Some(branch) = self.branch {
                let rows = &mut frames[branch].sessions[slot.index..];
                let key = rows[0].key.0;
                rows[0].data = shift;
                for row in rows.iter_mut().take_while(|r| r.key.0 == key) {
                    row.opacity *= opacity;
                }
            } else {
                let frame = &mut frames[slot.index];
                frame.top += shift;
                frame.branch_top += shift;
                frame.project.opacity *= opacity;
            }
        }
        line
    }
}

impl Desktop {
    pub(super) fn release_sidebar(
        &mut self,
        mut drag: Box<SidebarDrag>,
        p: Point<Pixels>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        drag.update(p);
        if drag.at.is_some() {
            // Resolve even a fast down/move/up against the next complete tree layout.
            drag.released = true;
            self.drag = Some(Drag::Sidebar(drag));
        } else {
            drag.source.activate(self, w, cx);
        }
    }

    pub(super) fn preview_sidebar(
        &mut self,
        frames: &mut [ProjectFrame],
        w: &mut Window,
        cx: &App,
    ) -> Option<f32> {
        let Some(Drag::Sidebar(drag)) = &mut self.drag else {
            return None;
        };
        drag.at?;
        let Some(outline) = Outline::measure(&drag.source, frames, w)
            .filter(|_| self.search.read(cx).value().is_empty())
        else {
            self.drag = None;
            return None;
        };
        let target = drag
            .pointer_y(&self.project_scroll, w)
            .and_then(|y| outline.target(y));
        let to = target.unwrap_or(outline.from);
        let line = outline.preview(frames, to, drag, w, cx);
        if drag.released {
            self.drag = None;
            outline.apply(self, frames, to);
            w.request_animation_frame();
            None
        } else {
            target.map(|_| line)
        }
    }
}
