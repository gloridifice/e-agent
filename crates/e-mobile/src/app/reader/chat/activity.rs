use super::*;
use e_native_ui::content::{
    activity::{
        self, ACTIVITY_HEIGHT, Block, Sweep,
        compact::{self, Header, HeaderVisual},
    },
    code::tool_parts,
};
use e_runtime::{
    shared_session::{ToolKind, ToolStatus},
    tool_observation::Operation,
};
use std::{cell::RefCell, ops::Range, rc::Rc, time::Duration};
use yummy_gpui::kit::base::ElementExt;

// Resolve overlapping 44pt targets to the closest compact line.
#[derive(Default)]
struct TouchRows {
    bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
}

impl TouchRows {
    fn bind(
        &self,
        target: Stateful<Div>,
        height: Pixels,
        click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let rows = self.bounds.clone();
        let index = rows.borrow().len();
        rows.borrow_mut().push(Bounds::default());
        let hit = height.max(px(44.));
        target
            .min_h(hit)
            .my((height - hit) * 0.5)
            .on_prepaint({
                let rows = rows.clone();
                move |bounds, _, _| rows.borrow_mut()[index] = bounds
            })
            .on_click(move |event, w, cx| {
                if let ClickEvent::Mouse(mouse) = event {
                    let p = mouse.down.position;
                    let rows = rows.borrow();
                    let nearest = rows
                        .iter()
                        .enumerate()
                        .filter(|(_, b)| b.contains(&p))
                        .min_by_key(|(_, b)| (b.center().y - p.y).abs());
                    if nearest.map(|(i, _)| i) != Some(index) {
                        return;
                    }
                }
                click(event, w, cx);
            })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Thought,
    Image,
    Tool(Operation),
}

impl Step {
    fn of(item: &Item) -> Option<Self> {
        match item {
            Item::Thinking(t) if t.timing.active() && !t.text.trim().is_empty() => {
                Some(Self::Thought)
            }
            Item::Tool { .. } if item.remote_image().is_some() => Some(Self::Image),
            Item::Tool { detail, label, .. } => {
                let (verb, _) = tool_parts(label);
                let op = detail.facts.operation.unwrap_or_else(|| {
                    match verb.to_ascii_lowercase().as_str() {
                        "read" | "read_file" => Operation::Read,
                        "edit" | "write" | "apply_patch" => Operation::Edit,
                        "command" | "bash" | "pwsh" | "shell" => Operation::Command,
                        _ if detail.facts.kind == ToolKind::Command => Operation::Command,
                        _ if detail.facts.kind == ToolKind::Search => Operation::Search,
                        _ => Operation::Custom,
                    }
                });
                Some(Self::Tool(if op == Operation::Write {
                    Operation::Edit
                } else {
                    op
                }))
            }
            _ => None,
        }
    }

    fn caption(self, n: usize) -> (Glyph, String) {
        let plural = |one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        match self {
            Self::Thought => (Glyph::Brain, "Thinking".into()),
            Self::Image => (Glyph::Image, plural("image", "images")),
            Self::Tool(Operation::Read) => {
                (Glyph::BookOpen, format!("Read {}", plural("file", "files")))
            }
            Self::Tool(Operation::Edit | Operation::Write) => {
                (Glyph::FilePenLine, plural("edit", "edits"))
            }
            Self::Tool(Operation::Command) => (Glyph::Terminal, plural("command", "commands")),
            Self::Tool(Operation::Search) => (Glyph::Search, plural("search", "searches")),
            Self::Tool(Operation::List) => (Glyph::FolderOpen, plural("listing", "listings")),
            Self::Tool(Operation::Custom) => (Glyph::Wrench, plural("tool call", "tool calls")),
        }
    }
}

fn hidden(item: &Item) -> bool {
    matches!(item, Item::Thinking(_)) && Step::of(item).is_none()
}

impl Mobile {
    pub(super) fn transcript(
        &self,
        chat: &Chat,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let items = &self.reader.items;
        let mut out = Vec::with_capacity(items.len() + usize::from(chat.responding));
        let mut previous = chat.older.then_some(Block::Emphasis);
        let mut responding = chat.responding;
        let touches = TouchRows::default();
        while out.len() < items.len() {
            let at = out.len();
            let item = &items[at];
            if hidden(item) {
                out.push(div());
                continue;
            }
            if let Some(step) = Step::of(item) {
                let mut end = at + 1;
                while end < items.len()
                    && (hidden(&items[end]) || Step::of(&items[end]) == Some(step))
                {
                    end += 1;
                }
                let next = items.get(end).and_then(Step::of).is_some();
                let mut group = self.step(step, at..end, &touches, w, cx);
                group = compact::connect(group, false, previous == Some(Block::Activity), next, cx);
                out.push(
                    column()
                        .flex_none()
                        .pt(px(Block::Activity.gap_after(previous)))
                        .child(group),
                );
                // Preserve one scroll anchor per projected source, including folded calls.
                out.resize_with(end, div);
                previous = Some(Block::Activity);
                continue;
            }
            if let Item::Progress(label) = item {
                responding = false;
                out.push(
                    column()
                        .flex_none()
                        .pt(px(Block::Activity.gap_after(previous)))
                        .child(activity::progress(label.clone(), &self.message_clock, cx)),
                );
                previous = Some(Block::Activity);
                continue;
            }
            let block = match item {
                Item::Answer(_) | Item::Btw(_) | Item::Skill { .. } | Item::User(_) => {
                    Block::Message
                }
                Item::ChildResult {
                    batch: Some(batch), ..
                } if at > 0
                    && matches!(&items[at-1],Item::ChildResult {batch:Some(prev),..} if prev == batch) =>
                {
                    out.push(self.message(at, item, w, cx).pt(px(4.)));
                    continue;
                }
                _ => Block::Emphasis,
            };
            out.push(
                self.message(at, item, w, cx)
                    .pt(px(block.gap_after(previous))),
            );
            previous = Some(block);
        }
        if responding {
            let slot = column()
                .flex_none()
                .pt(px(Block::Activity.gap_after(previous)));
            out.push(if self.reader.following() {
                slot.child(activity::progress(
                    localized("响应中...", "Responding..."),
                    &self.message_clock,
                    cx,
                ))
            } else {
                slot.child(div().h(typography::mono(cx, ACTIVITY_HEIGHT)))
            });
        }
        out
    }

    fn step(
        &self,
        step: Step,
        range: Range<usize>,
        touches: &TouchRows,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let r = &self.reader;
        let c = theme::colors(cx);
        let clock = &self.message_clock;
        let key = r.index.token(range.start);
        let open = r.expanded_work.contains(&key);
        let calls = range.clone().filter(|&at| !hidden(&r.items[at]));
        let mut elapsed = Some(Duration::ZERO);
        let mut active = 0;
        let mut hints = Vec::new();
        let mut failed = false;
        for at in calls.clone() {
            let (timing, hint) = match &r.items[at] {
                Item::Thinking(t) => (t.timing, t.text.trim().lines().next().unwrap_or_default()),
                Item::Tool {
                    timing,
                    label,
                    detail,
                    ..
                } => {
                    failed |= detail.facts.status == ToolStatus::Failed;
                    let (verb, arg) = tool_parts(label);
                    let hint = if arg.is_empty() && !matches!(step, Step::Tool(Operation::Custom)) {
                        ""
                    } else if arg.is_empty() {
                        verb
                    } else if matches!(
                        step,
                        Step::Image | Step::Tool(Operation::Read | Operation::Edit)
                    ) {
                        arg.rsplit(['/', '\\']).next().unwrap_or(arg)
                    } else {
                        arg
                    };
                    (*timing, detail.skill_read.as_deref().unwrap_or(hint))
                }
                _ => unreachable!(),
            };
            elapsed = elapsed.and_then(|t| t.checked_add(timing.elapsed_at(clock.now())?));
            if timing.active() {
                if active == 0 {
                    hints.clear();
                }
                active += 1;
            } else if active > 0 {
                continue;
            }
            if !hint.is_empty() && hints.len() < 6 && !hints.contains(&hint) {
                hints.push(hint);
            }
        }
        let (symbol, label) = step.caption(calls.clone().count());
        let working = (active > 0).then_some((clock, rgb(c.panel)));
        let marker = compact::marker(
            glyph(symbol, 14.).when(failed, |v| v.text_color(rgb(c.error))),
            working.map(|(clock, bg)| (clock.spinner(8., cx), bg)),
        );
        let summary = Header {
            marker: activity::activity_icon(marker, cx),
            label: label.clone(),
            hint: hints.join(" · ").chars().take(160).collect(),
            prose: step == Step::Thought,
            running: (active > 1).then(|| format!("{active} running")),
            elapsed: elapsed.map(|d| e_runtime::format_duration_ms(d.as_millis() as u64)),
        };
        let line = compact::header_line(
            summary,
            HeaderVisual {
                working,
                open,
                angle: f32::from(open),
                hover: 0.2,
                ..Default::default()
            },
            cx,
        );
        let height = typography::mono(cx, 24.).to_pixels(w.rem_size());
        let toggle = row()
            .id(("step", key))
            .role(Role::Button)
            .aria_expanded(open)
            .aria_label(label)
            .child(line);
        let mut group = column().flex_none().child(touches.bind(
            toggle,
            height,
            cx.listener(move |this, _, _, cx| {
                let expanded = &mut this.reader.expanded_work;
                if !expanded.remove(&key) {
                    expanded.insert(key);
                }
                cx.notify();
            }),
        ));
        if open {
            for at in calls.clone() {
                group = group.child(compact::connect(
                    self.detail(at, touches, w, cx),
                    true,
                    false,
                    false,
                    cx,
                ));
            }
        }
        if step == Step::Image {
            let mut images = row()
                .flex_wrap()
                .gap(px(8.))
                .py(px(12.))
                .pl(activity::marker_inset(cx));
            for at in calls {
                if let Some(occ) = r.items[at].remote_image() {
                    images = images.child(self.thumbnail(at, occ.clone(), cx));
                }
            }
            group = group.child(images);
        }
        group.opacity(r.motion.arrival(key, w, cx))
    }

    fn detail(&self, at: usize, touches: &TouchRows, w: &Window, cx: &Context<Self>) -> Div {
        let r = &self.reader;
        let source = r.index.source(at);
        let item = &r.items[at];
        let (label, timing, remote) = match item {
            Item::Thinking(t) => (t.text.chars().take(160).collect(), t.timing, None),
            Item::Tool {
                label,
                timing,
                detail,
                ..
            } => (label.clone(), *timing, detail.remote.clone()),
            _ => unreachable!(),
        };
        let clock = &self.message_clock;
        let sweep = Sweep::new(item.is_active_work(), clock, cx);
        let line = activity::line(activity::marker_inset(cx) + px(5.), cx)
            .flex_nowrap()
            .w_full()
            .text_size(compact::detail_size(cx))
            .text_color(rgb(theme::colors(cx).message_secondary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(sweep.text(label.clone())),
            )
            .when_some(timing.elapsed_at(clock.now()), |v, d| {
                v.child(
                    activity::elapsed(e_runtime::format_duration_ms(d.as_millis() as u64), cx)
                        .text_size(compact::time_size(cx)),
                )
            });
        if remote.is_none() && !matches!(item, Item::Thinking(_)) {
            return line;
        }
        let target = row()
            .id(("inspect", r.index.token(at)))
            .role(Role::Button)
            .aria_label(label)
            .child(line);
        column().child(touches.bind(
            target,
            typography::mono(cx, ACTIVITY_HEIGHT).to_pixels(w.rem_size()),
            cx.listener(move |this, _, w, cx| {
                dismiss(w, cx);
                if let Some(occ) = &remote {
                    this.op(Op::Resource(source, occ.clone(), ResourceKind::Preview), cx);
                } else {
                    let r = &mut this.reader;
                    if let Some(at) = r.index.current(source)
                        && let Item::Thinking(body) = &r.items[at]
                    {
                        r.preview = Some(body.text.clone());
                        r.resource = Some(source);
                        r.image = None;
                        cx.notify();
                    }
                }
            }),
        ))
    }
}
