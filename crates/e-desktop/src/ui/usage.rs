use super::*;
use e_runtime::BackendId;
use e_server::usage::{SUPPORTED, Window as Quota};
use std::{collections::HashMap, f32::consts::TAU};

#[derive(Default)]
pub(crate) struct Usage {
    accounts: HashMap<BackendId, (Vec<Quota>, bool)>,
    hover: Option<BackendId>,
    pinned: Option<BackendId>,
}

impl Usage {
    pub(crate) fn update(&mut self, id: BackendId, data: Option<Vec<Quota>>) {
        match data {
            Some(windows) if !windows.is_empty() => {
                self.accounts.insert(id, (windows, false));
            }
            None if let Some((_, stale @ false)) = self.accounts.get_mut(&id) => *stale = true,
            _ => self.remove(id),
        }
    }

    pub(crate) fn remove(&mut self, id: BackendId) {
        self.accounts.remove(&id);
        if self.hover == Some(id) {
            self.hover = None;
        }
        if self.pinned == Some(id) {
            self.pinned = None;
        }
    }

    pub(super) fn footer(&self, width: f32, cx: &Cx) -> Option<impl IntoElement + use<>> {
        if self.accounts.is_empty() {
            return None;
        }
        let colors = crate::theme::colors(cx);
        let active = self.pinned.or(self.hover);
        let slot = (width - 42.) / self.accounts.len() as f32;
        let inner_gap = ((slot - 48.) / 3.).clamp(5., 11.);
        let mut bar = row()
            .id("usage")
            .relative()
            .flex_shrink_0()
            .justify_center()
            .px(px(21.))
            .gap(px(4.))
            .py(px(7.))
            .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                if s.usage.pinned.take().is_some() {
                    cx.notify();
                }
            }));
        for id in SUPPORTED {
            let Some((windows, stale)) = self.accounts.get(&id) else {
                continue;
            };
            bar = bar.child(
                row()
                    .id(("quota", id as usize))
                    .w(px(80.))
                    .min_w(px(42.))
                    .h(px(40.))
                    .justify_center()
                    .gap(px(inner_gap))
                    .rounded(px(9.))
                    .cursor_pointer()
                    .when(active == Some(id), |el| el.bg(rgb(colors.hover)))
                    .when(*stale, |el| el.opacity(0.6))
                    .child(
                        agent_mark(id)
                            .size(px(17.))
                            .text_color(rgb(colors.text_secondary)),
                    )
                    .child(ring(windows[0].remaining, cx))
                    .on_hover(cx.listener(move |s, over: &bool, _, cx| {
                        if *over {
                            s.usage.hover = Some(id);
                        } else if s.usage.hover == Some(id) {
                            s.usage.hover = None;
                        }
                        cx.notify();
                    }))
                    .on_click(click(cx, move |s, _, _| {
                        s.usage.pinned = (s.usage.pinned != Some(id)).then_some(id);
                        s.usage.hover = None;
                    })),
            );
        }
        if let Some(id) = active
            && let Some((windows, stale)) = self.accounts.get(&id)
        {
            bar = bar.child(details(id, windows, *stale, cx));
        }
        Some(bar)
    }
}

fn ink(remaining: u8, cx: &App) -> Rgba {
    let c = crate::theme::colors(cx);
    if remaining <= 5 {
        mix(c.panel, c.error, 0.73)
    } else if remaining <= 20 {
        mix(c.panel, c.warning, 0.72)
    } else if crate::theme::is_light(cx) {
        rgb(0x65768b)
    } else {
        rgb(0x8b99ac)
    }
}

fn ring(remaining: u8, cx: &App) -> impl IntoElement + use<> {
    let colors = crate::theme::colors(cx);
    let track = mix(colors.panel, colors.text, 0.25);
    let fill = ink(remaining, cx);
    canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            for (amount, color) in [(100, track), (remaining, fill)] {
                if amount == 0 {
                    continue;
                }
                let mut path =
                    PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                        line_width: 2.5,
                        ..Default::default()
                    }));
                let center = bounds.center();
                path.move_to(center - point(px(0.), px(7.6)));
                for i in 1..=amount {
                    let (sin, cos) = (TAU * f32::from(i) / 100.).sin_cos();
                    path.line_to(center - point(px(sin * 7.6), px(cos * 7.6)));
                }
                if let Ok(path) = path.build() {
                    w.paint_path(path, color);
                }
            }
        },
    )
    .size(px(19.))
    .flex_shrink_0()
}

fn details(id: BackendId, windows: &[Quota], stale: bool, cx: &Cx) -> impl IntoElement + use<> {
    let c = crate::theme::colors(cx);
    let name = match id {
        BackendId::Codex => "Codex",
        BackendId::Antigravity => "Antigravity",
        _ => id.display_name(),
    };
    let mut card = column()
        .id(("quota-details", id as usize))
        .absolute()
        .bottom(px(52.))
        .left(px(10.))
        .right(px(10.))
        .max_h(px(300.))
        .overflow_y_scroll()
        .occlude()
        .rounded(px(12.))
        .border_1()
        .border_color(rgb(c.border))
        .bg(rgb(c.surface))
        .p(px(13.))
        .gap(px(10.))
        .text_size(type_size(13.))
        .text_color(rgb(c.text))
        .child(
            row()
                .flex_shrink_0()
                .gap(px(8.))
                .child(
                    agent_mark(id)
                        .size(px(16.))
                        .text_color(rgb(c.text_secondary)),
                )
                .child(name)
                .when(stale, |r| {
                    r.child(
                        div()
                            .text_color(rgb(c.text_secondary))
                            .child(tr("未更新", "Outdated")),
                    )
                }),
        );
    for window in windows {
        let minutes = window.minutes;
        let period = if minutes.is_multiple_of(1440) {
            format!("{}{}", minutes / 1440, tr(" 天", "d"))
        } else if minutes.is_multiple_of(60) {
            format!("{}{}", minutes / 60, tr(" 小时", "h"))
        } else {
            format!("{minutes}{}", tr(" 分钟", "m"))
        };
        let pct = window.remaining;
        let color = ink(pct, cx);
        card = card.child(
            column()
                .flex_shrink_0()
                .gap(px(3.))
                .when(!window.group.is_empty(), |el| {
                    el.child(
                        div()
                            .truncate()
                            .text_color(rgb(c.text_secondary))
                            .child(window.group.clone()),
                    )
                })
                .child(
                    row()
                        .justify_between()
                        .child(period)
                        .child(format!("{} {pct}%", tr("剩余", "Remaining"))),
                )
                .child(
                    div().rounded_full().bg(rgb(c.border)).h(px(3.)).child(
                        div()
                            .rounded_full()
                            .h_full()
                            .bg(color)
                            .w(relative(f32::from(pct) / 100.)),
                    ),
                )
                .when_some(window.resets_at, |el, time| {
                    el.child(
                        div()
                            .text_size(type_size(12.))
                            .text_color(rgb(c.text_secondary))
                            .child(format!(
                                "{} {}",
                                tr("重置", "Resets"),
                                time.with_timezone(&chrono::Local).format("%m-%d %H:%M")
                            )),
                    )
                }),
        );
    }
    card
}
