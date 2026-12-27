use super::*;
use e_native_ui::content::{
    activity::{self, ACTIVITY_HEIGHT, ACTIVITY_PADDING, AnimationClock, Block, Group, Sweep},
    code::{foldable_file, tool_parts},
};
use e_runtime::shared_session::ToolStatus;
use std::{cell::RefCell, ops::Range, rc::Rc};
use yummy_gpui::kit::base::ElementExt;

// Touch areas extend beyond the compact desktop lines. Resolve overlaps to the
// nearest visible line, including wrapped targets, before dispatching a click.
#[derive(Default)]
struct TouchRows {
    bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
}

impl TouchRows {
    fn bind(
        &self,
        target: Stateful<Div>,
        click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let rows = self.bounds.clone();
        let index = rows.borrow().len();
        rows.borrow_mut().push(Bounds::default());
        target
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

fn compact(target: Stateful<Div>, w: &Window, cx: &App) -> Stateful<Div> {
    let line = typography::mono(cx, ACTIVITY_HEIGHT).to_pixels(w.rem_size());
    let height = line.max(px(44.));
    target.min_h(height).my((line - height) * 0.5)
}

fn grouping(item: &Item) -> Group {
    if item.remote_image().is_some() {
        Group::Pictures
    } else if matches!(item, Item::Tool { label, detail, .. } if detail.skill_read.is_none() && foldable_file(label))
    {
        Group::Files
    } else {
        Group::Single
    }
}

fn marker(active: bool, status: ToolStatus, clock: &AnimationClock, cx: &App) -> Div {
    if active {
        return activity::working_marker(clock, cx);
    }
    let c = theme::colors(cx);
    let (symbol, color) = match status {
        ToolStatus::Failed => ("×", c.error),
        ToolStatus::Cancelled => ("–", c.message_secondary),
        _ => ("•", c.message_secondary),
    };
    let icon = div().text_center().text_color(rgb(color)).child(symbol);
    activity::activity_icon(icon.flex_none(), cx)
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
        while out.len() < items.len() {
            let at = out.len();
            let mut lines = Vec::new();
            let mut end = at;
            while let Some(Item::Thinking(_) | Item::Tool { .. } | Item::Progress(_)) =
                items.get(end)
            {
                let start = end;
                if matches!(items[start], Item::Progress(_)) {
                    responding = false;
                }
                end += activity::group_len(&items[start..], grouping);
                if !matches!(&items[start], Item::Thinking(s) if s.text.trim().is_empty()) {
                    lines.push(start..end);
                }
            }
            if end == at {
                let block = match items[at] {
                    Item::Answer(_) | Item::Btw(_) | Item::Skill { .. } | Item::User(_) => {
                        Block::Message
                    }
                    Item::ChildResult {
                        batch: Some(ref batch),
                        ..
                    } if at > 0
                        && matches!(&items[at - 1], Item::ChildResult { batch: Some(prev), .. } if prev == batch) =>
                    {
                        out.push(self.message(at, &items[at], w, cx).pt(px(4.)));
                        continue;
                    }
                    _ => Block::Emphasis,
                };
                out.push(
                    self.message(at, &items[at], w, cx)
                        .pt(px(block.gap_after(previous))),
                );
                previous = Some(block);
            } else {
                if !lines.is_empty() {
                    self.activity_block(
                        &mut out,
                        &lines,
                        end < items.len(),
                        Block::Activity.gap_after(previous),
                        w,
                        cx,
                    );
                    previous = Some(Block::Activity);
                }
                out.resize_with(end, div);
            }
        }
        if responding {
            // Keep the tail height stable as the scroll crosses the follow threshold.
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

    fn activity_block(
        &self,
        out: &mut Vec<Div>,
        lines: &[Range<usize>],
        closed: bool,
        gap: f32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = &self.reader;
        let work = |at: usize| !matches!(r.items[at], Item::Progress(_));
        // Compact counts individual calls, not the lines of grouped reads.
        let mut entries = lines.iter().filter(|line| work(line.start));
        let count: usize = entries.clone().map(Range::len).sum();
        let latest = entries.next_back().map(|line| line.end - 1);
        let mut fold = count > 1 || (closed && count == 1);
        let touches = TouchRows::default();
        let mut collapsed = false;
        for (n, line) in lines.iter().enumerate() {
            // Keep one scroll child per source item even inside wrapped or folded rows.
            out.resize_with(line.start, div);
            let mut block = column().flex_shrink_0().when(n == 0, |d| d.pt(px(gap)));
            if fold && work(line.start) {
                fold = false;
                let key = r.index.token(line.start);
                collapsed = !r.expanded_work.contains(&(key, closed));
                let unit = if count == 1 { "entry" } else { "entries" };
                let (marker, action) = if !collapsed {
                    ("⌃", " · Collapse")
                } else if closed {
                    ("›", "")
                } else {
                    ("›", " · Show all")
                };
                let label = format!("{count} {unit}{action}");
                let control = activity::line(px(ACTIVITY_PADDING), cx)
                    .id(("activity-fold", key))
                    .role(Role::Button)
                    .aria_expanded(!collapsed)
                    .aria_label(label.clone())
                    .text_color(rgb(theme::colors(cx).message_secondary))
                    .child(activity::activity_icon(
                        div().text_center().child(marker),
                        cx,
                    ))
                    .child(label);
                block = block.child(touches.bind(
                    compact(control, w, cx),
                    cx.listener(move |this, _, _, cx| {
                        let expanded = &mut this.reader.expanded_work;
                        if !expanded.remove(&(key, closed)) {
                            expanded.insert((key, closed));
                        }
                        cx.notify();
                    }),
                ));
            }
            if !collapsed || !work(line.start) {
                block = block.child(self.activity_line(line.clone(), &touches, w, cx));
            } else if !closed && latest == Some(line.end - 1) {
                block = block.child(self.activity_line(line.end - 1..line.end, &touches, w, cx));
            }
            out.push(block);
        }
    }

    fn activity_line(
        &self,
        range: Range<usize>,
        touches: &TouchRows,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let r = &self.reader;
        let c = theme::colors(cx);
        let items = &r.items[range.clone()];
        let indent = if items.len() > 1 {
            activity::marker_inset(cx)
        } else {
            px(0.)
        };
        // Use the desktop's emphasized ink on touch screens without hover.
        let mut line = activity::line(indent, cx).text_color(rgb(c.message));
        let clock = &self.message_clock;
        let active = items.iter().any(Item::is_active_work);
        let mut images = row()
            .flex_wrap()
            .gap(px(8.))
            .pt(px(12.))
            .pl(activity::marker_inset(cx));
        for at in range.clone() {
            let i = r.index.token(at);
            let source = r.index.source(at);
            let item = &r.items[at];
            let excerpt;
            let (verb, operand, skill, status) = match item {
                Item::Thinking(body) => {
                    excerpt = rich::thinking_excerpt(&body.text, i, w);
                    ("Thinking", excerpt.as_ref(), None, ToolStatus::Unknown)
                }
                Item::Progress(label) => (label.as_str(), "", None, ToolStatus::Unknown),
                Item::Tool { label, detail, .. } => {
                    let (verb, arg) = tool_parts(label);
                    let skill = detail.skill_read.as_deref();
                    let operand = if skill.is_some() {
                        ""
                    } else if foldable_file(label) {
                        arg.rsplit(['/', '\\']).next().unwrap_or(arg)
                    } else {
                        arg
                    };
                    (
                        if skill.is_some() { "read" } else { verb },
                        operand,
                        skill,
                        detail.facts.status,
                    )
                }
                _ => unreachable!(),
            };
            let sweep = Sweep::new(item.is_active_work(), clock, cx);
            let mut target = div()
                .id(("inspect", i))
                .flex()
                .items_center()
                .max_w_full()
                .min_w(px(44.))
                .px(px(ACTIVITY_PADDING))
                .rounded(px(5.))
                .when(items.len() == 1, |d| d.flex_1())
                .when(at == range.start, |d| {
                    d.ml(-indent).child(marker(active, status, clock, cx))
                })
                .child(
                    div()
                        .flex_none()
                        .max_w_full()
                        .truncate()
                        .text_color(rgb(c.message_secondary))
                        .child(sweep.text(verb.to_owned())),
                )
                .when_some(skill, |d, name| {
                    d.child(div().ml(px(4.)).min_w_0().truncate().child(sweep.label(
                        activity::skill_label(name, None, c, rgb(c.message_secondary)),
                    )))
                })
                .when(!operand.is_empty(), |d| {
                    d.child(
                        div()
                            .ml(px(4.))
                            .min_w_0()
                            .truncate()
                            .child(sweep.text(operand.to_owned())),
                    )
                })
                .when(at + 1 < range.end, |d| {
                    d.child(div().flex_none().child(";"))
                });
            target = compact(target, w, cx);
            if let Item::Tool { detail, .. } = item
                && let Some(occ) = detail.remote.clone()
            {
                target = touches.bind(
                    target
                        .aria_label(
                            format!("{verb} {}", skill.unwrap_or(operand))
                                .trim_end()
                                .to_owned(),
                        )
                        .active(move |s| s.bg(rgb(c.activity).opacity(0.14))),
                    cx.listener(move |this, _, w, cx| {
                        dismiss(w, cx);
                        this.op(Op::Resource(source, occ.clone(), ResourceKind::Preview), cx);
                    }),
                );
            } else if matches!(item, Item::Thinking(_)) {
                target = touches.bind(
                    target.aria_label("Thinking"),
                    cx.listener(move |this, _, w, cx| {
                        let r = &mut this.reader;
                        if let Some(at) = r.index.current(source)
                            && let Item::Thinking(body) = &r.items[at]
                        {
                            dismiss(w, cx);
                            r.preview = Some(body.text.clone());
                            r.resource = Some(source);
                            r.image = None;
                            cx.notify();
                        }
                    }),
                );
            }
            line = line.child(target.opacity(r.motion.arrival(i, w, cx)));
            if let Some(occ) = item.remote_image() {
                images = images.child(self.thumbnail(at, occ.clone(), cx));
            }
        }
        if active && items.len() > 1 && clock.moving() {
            line = clock.animate(line);
        }
        let elapsed = match items {
            [
                Item::Tool {
                    label,
                    detail,
                    timing,
                    ..
                },
            ] if detail.skill_read.is_none() && !foldable_file(label) => {
                timing.elapsed_at(clock.now())
            }
            [Item::Thinking(body)] => body.timing.elapsed_at(clock.now()),
            _ => None,
        };
        if let Some(duration) = elapsed {
            line = line.flex_nowrap().w_full().child(
                activity::elapsed(
                    e_runtime::format_duration_ms(duration.as_millis() as u64),
                    cx,
                )
                .text_color(rgb(c.message_secondary)),
            );
        }
        if items[0].remote_image().is_some() {
            column().child(line).child(images)
        } else {
            line
        }
    }
}
