use super::*;
use crate::port::status::{Phase, Status};
use std::{
    f32::consts::TAU,
    time::{Duration, Instant},
};

struct RetryIndicator {
    started: Option<Instant>,
    color: u32,
}

struct CompactionIndicator {
    started: Option<Instant>,
    compacted: bool,
    color: u32,
}

fn stroke(width: f32) -> PathBuilder {
    PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
        line_width: width,
        line_cap: LineCap::Round,
        ..Default::default()
    }))
}

impl MessageIndicator for RetryIndicator {
    fn render(&self, clock: &AnimationClock, _: &App) -> AnyElement {
        let angle = self.started.map_or(0., |start| {
            TAU * clock.phase(start, Duration::from_millis(960))
        });
        let color = self.color;
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                let (sin, cos) = angle.sin_cos();
                let delta = point(px(6. * sin), px(-6. * cos));
                let mut path = stroke(1.8);
                path.move_to(bounds.center() + delta);
                path.line_to(bounds.center() - delta);
                if let Ok(path) = path.build() {
                    w.paint_path(path, rgb(color));
                }
            },
        )
        .size_full()
        .into_any_element()
    }
}

impl MessageIndicator for CompactionIndicator {
    fn render(&self, clock: &AnimationClock, _: &App) -> AnyElement {
        let inset = match self.started {
            Some(start) => {
                0.5 * (1. - (TAU * clock.phase(start, Duration::from_millis(1650))).cos())
            }
            None if self.compacted => 1.,
            None => 0.,
        };
        let color = self.color;
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                let at = |x: f32, y: f32| bounds.center() + point(px(x), px(y));
                let mut path = stroke(1.4);
                let r = 5.6 - 2.4 * inset;
                for x in [-1., 1.] {
                    for y in [-1., 1.] {
                        path.move_to(at(x * (r - 2.8), y * r));
                        path.line_to(at(x * r, y * r));
                        path.line_to(at(x * r, y * (r - 2.8)));
                    }
                }
                if let Ok(path) = path.build() {
                    w.paint_path(path, rgb(color));
                }
            },
        )
        .size_full()
        .into_any_element()
    }
}

pub(super) fn row(status: &Status, clock: &AnimationClock, cx: &App) -> Div {
    let colors = crate::theme::colors(cx);
    let retry = status.retry.is_some();
    let (color, count, detail) = match status.phase {
        Phase::Active if retry => (colors.error, colors.mist, colors.text_secondary),
        Phase::Active => (colors.mist, colors.mist, colors.mist),
        Phase::Success => (colors.activity_detail, colors.activity, colors.activity),
        Phase::Failure => (colors.error, colors.error, colors.error),
        _ => (colors.text_muted, colors.text_muted, colors.text_secondary),
    };
    let started = (status.phase == Phase::Active).then_some(status.started);
    let wait = status.retry.as_ref().and_then(|r| r.wait);
    let (attempt, info) = status.text(clock.now(), crate::i18n::tr);
    let marker = if retry {
        RetryIndicator { started, color }.render(clock, cx)
    } else {
        CompactionIndicator {
            started,
            color,
            compacted: status.phase == Phase::Success,
        }
        .render(clock, cx)
    };
    h_flex()
        .w_full()
        .min_w_0()
        .gap(px(8.))
        .text_size(type_size(13.))
        .when(started.is_some(), |row| {
            if clock.moving() {
                clock.animate(row)
            } else if let Some((end, _)) = wait {
                clock.countdown(row, end)
            } else {
                row
            }
        })
        .child(div().size(px(16.)).flex_shrink_0().child(marker))
        .when_some(attempt, |row, n| {
            row.child(
                div()
                    .flex_shrink_0()
                    .font(mono_font(cx))
                    .text_color(rgb(count))
                    .child(n),
            )
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(rgb(detail))
                .child(info),
        )
}
