use super::*;
use e_native_ui::content::{
    activity::{self, ACTIVITY_PADDING, Group},
    code::{foldable_file, tool_parts},
};
use e_runtime::shared_session::ToolStatus;
use std::{ops::Range, time::Instant};
use yummy_gpui::kit::base::ElementExt;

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

fn marker(active: bool, status: ToolStatus, cx: &App) -> Div {
    let c = theme::colors(cx);
    let icon = if active {
        let moving = !cx.reduce_motion();
        let angle = if moving {
            static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
            let seconds = EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64();
            (seconds / 1.257).fract() as f32 * std::f32::consts::TAU
        } else {
            0.
        };
        activity::spinner(angle, cx).on_prepaint(move |bounds, window, _| {
            if moving && bounds.intersects(&window.content_mask().bounds) {
                window.request_animation_frame();
            }
        })
    } else {
        let (symbol, color) = match status {
            ToolStatus::Failed => ("×", c.error),
            ToolStatus::Cancelled => ("–", c.message_secondary),
            _ => ("•", c.message_secondary),
        };
        div().text_center().text_color(rgb(color)).child(symbol)
    };
    activity::activity_icon(icon.flex_none(), cx)
}

impl Mobile {
    pub(super) fn transcript(
        &self,
        older: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let items = &self.reader.items;
        let mut out = Vec::with_capacity(items.len());
        let mut previous = if older { 16. } else { 0. };
        while out.len() < items.len() {
            let at = out.len();
            let mut lines = Vec::new();
            let mut end = at;
            while let Some(Item::Thinking(_) | Item::Tool { .. } | Item::Progress(_)) =
                items.get(end)
            {
                let start = end;
                end += activity::group_len(&items[start..], grouping);
                if !matches!(&items[start], Item::Thinking(s) if s.trim().is_empty()) {
                    lines.push(start..end);
                }
            }
            if end == at {
                let margin = match items[at] {
                    Item::Answer(_) | Item::Btw(_) | Item::Skill { .. } | Item::User(_) => 22.,
                    _ => 16.,
                };
                let gap = if previous == 0. {
                    0.
                } else {
                    f32::max(previous, margin)
                };
                out.push(self.message(at, &items[at], w, cx).pt(px(gap)));
                previous = margin;
            } else {
                if !lines.is_empty() {
                    self.activity_block(&mut out, &lines, end < items.len(), previous, w, cx);
                    previous = 16.;
                }
                out.resize_with(end, div);
            }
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
        let middle = closed
            .then(|| {
                activity::folded_middle(
                    lines
                        .iter()
                        .enumerate()
                        .filter_map(|(i, line)| work(line.start).then_some(i)),
                )
            })
            .flatten();
        let mut hidden = 0..0;
        for (n, line) in lines.iter().enumerate() {
            // Keep one scroll child per source item even inside wrapped or folded rows.
            out.resize_with(line.start, div);
            let mut block = column().flex_shrink_0().when(n == 0, |d| d.pt(px(gap)));
            if let Some((range, count)) = &middle
                && n == range.start
            {
                let key = r.index.token(line.start);
                let open = w.with_element_namespace(("activity", r.composer.entity_id()), |w| {
                    w.use_keyed_state(("activity-open", key), cx, |_, _| false)
                });
                let label = if *open.read(cx) {
                    "⌃ Collapse".to_owned()
                } else {
                    hidden = range.clone();
                    format!("… Show {count} more")
                };
                block = block.child(
                    div()
                        .id(("activity-fold", key))
                        .aria_label(label.clone())
                        .on_click(move |_, _, cx| {
                            open.update(cx, |value, cx| {
                                *value = !*value;
                                cx.notify();
                            });
                        })
                        .child(
                            activity::line(px(ACTIVITY_PADDING), cx)
                                .h(px(44.))
                                .text_color(rgb(theme::colors(cx).message_secondary))
                                .child(label),
                        ),
                );
            }
            if !hidden.contains(&n) || !work(line.start) {
                block = block.child(self.activity_line(line.clone(), w, cx));
            }
            out.push(block);
        }
    }

    fn activity_line(&self, range: Range<usize>, w: &mut Window, cx: &mut Context<Self>) -> Div {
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
        let active = items.iter().any(|item| {
            matches!(item, Item::Tool { timing, .. } if timing.active())
                || matches!(item, Item::Progress(_))
        });
        let mut images = row().flex_wrap().pl(activity::marker_inset(cx));
        for at in range.clone() {
            let i = r.index.token(at);
            let source = r.index.source(at);
            let item = &r.items[at];
            let excerpt;
            let (verb, operand, skill, status) = match item {
                Item::Thinking(body) => {
                    excerpt = rich::thinking_excerpt(body, i, w);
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
            let mut target =
                div()
                    .id(("inspect", i))
                    .flex()
                    .items_center()
                    .max_w_full()
                    .min_h(px(44.))
                    .min_w(px(44.))
                    .px(px(ACTIVITY_PADDING))
                    .rounded(px(5.))
                    .when(items.len() == 1, |d| d.flex_1())
                    .when(at == range.start, |d| {
                        d.ml(-indent).child(marker(active, status, cx))
                    })
                    .child(
                        div()
                            .flex_none()
                            .max_w_full()
                            .truncate()
                            .text_color(rgb(c.message_secondary))
                            .child(verb.to_owned()),
                    )
                    .when_some(skill, |d, name| {
                        d.child(div().ml(px(4.)).min_w_0().truncate().child(
                            activity::skill_identity(name, None, c, rgb(c.message_secondary)),
                        ))
                    })
                    .when(!operand.is_empty(), |d| {
                        d.child(
                            div()
                                .ml(px(4.))
                                .min_w_0()
                                .truncate()
                                .child(operand.to_owned()),
                        )
                    })
                    .when(at + 1 < range.end, |d| {
                        d.child(div().flex_none().child(";"))
                    });
            if let Item::Tool { detail, .. } = item
                && let Some(occ) = detail.remote.clone()
            {
                target = target
                    .aria_label(
                        format!("{verb} {}", skill.unwrap_or(operand))
                            .trim_end()
                            .to_owned(),
                    )
                    .active(move |s| s.bg(rgb(c.activity).opacity(0.14)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        dismiss(w, cx);
                        this.op(Op::Resource(source, occ.clone(), ResourceKind::Preview), cx);
                    }));
            } else if matches!(item, Item::Thinking(_)) {
                target =
                    target
                        .aria_label("Thinking")
                        .on_click(cx.listener(move |this, _, w, cx| {
                            let r = &mut this.reader;
                            if let Some(at) = r.index.current(source)
                                && let Item::Thinking(body) = &r.items[at]
                            {
                                dismiss(w, cx);
                                r.preview = Some(body.clone());
                                r.resource = Some(source);
                                r.image = None;
                                cx.notify();
                            }
                        }));
            }
            line = line.child(target);
            if let Some(occ) = item.remote_image().cloned() {
                let label = if items.len() > 1 {
                    format!("View image {}", at - range.start + 1)
                } else {
                    "View image".into()
                };
                images = images.child(action(("image", i), label, cx).on_click(cx.listener(
                    move |this, _, w, cx| {
                        dismiss(w, cx);
                        this.op(
                            Op::Resource(source, occ.clone(), ResourceKind::ImagePng),
                            cx,
                        );
                    },
                )));
            }
        }
        if let [
            Item::Tool {
                label,
                detail,
                timing,
                ..
            },
        ] = items
            && detail.skill_read.is_none()
            && !foldable_file(label)
            && let Some(duration) = timing.elapsed()
        {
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
