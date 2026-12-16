use super::*;
use crate::port::status::{Phase, Status};
use std::{f32::consts::TAU, time::Instant};

pub(super) fn row(status: &Status, window: &mut Window, cx: &App) -> Div {
    let colors = crate::theme::colors(cx);
    let retry = status.retry.is_some();
    let (icon, count, detail) = match status.phase {
        Phase::Active if retry => (colors.error, colors.mist, colors.text_secondary),
        Phase::Active => (colors.mist, colors.mist, colors.mist),
        Phase::Success => (colors.activity_detail, colors.activity, colors.activity),
        Phase::Failure => (colors.error, colors.error, colors.error),
        _ => (colors.text_muted, colors.text_muted, colors.text_secondary),
    };
    let now = Instant::now();
    let animate = status.phase == Phase::Active && !cx.reduce_motion();
    let ticking = status
        .retry
        .as_ref()
        .and_then(|r| r.wait)
        .is_some_and(|(end, _)| end > now);
    if animate || (status.phase == Phase::Active && ticking) {
        window.request_animation_frame();
    }
    let t = if animate {
        now.saturating_duration_since(status.started).as_secs_f32()
    } else {
        0.
    };
    let compacted = !retry && status.phase == Phase::Success;
    let (attempt, info) = status.text(now);
    let marker = canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            let center = bounds.center();
            let at = |x: f32, y: f32| center + point(px(x), px(y));
            let mut path = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                line_width: if retry { 1.8 } else { 1.4 },
                line_cap: LineCap::Round,
                ..Default::default()
            }));
            if retry {
                let (sin, cos) = (TAU * t / 0.96).sin_cos();
                path.move_to(at(6. * sin, -6. * cos));
                path.line_to(at(-6. * sin, 6. * cos));
            } else {
                let inset = if compacted {
                    1.
                } else {
                    0.5 * (1. - (TAU * t / 1.65).cos())
                };
                let r = 5.6 - 2.4 * inset;
                for x in [-1., 1.] {
                    for y in [-1., 1.] {
                        path.move_to(at(x * (r - 2.8), y * r));
                        path.line_to(at(x * r, y * r));
                        path.line_to(at(x * r, y * (r - 2.8)));
                    }
                }
            }
            if let Ok(path) = path.build() {
                w.paint_path(path, rgb(icon));
            }
        },
    )
    .size(px(16.))
    .flex_shrink_0();
    h_flex()
        .w_full()
        .min_w_0()
        .my(px(8.))
        .gap(px(8.))
        .text_size(type_size(13.))
        .child(marker)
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
