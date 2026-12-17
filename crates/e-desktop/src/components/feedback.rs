use super::{glyph, row};
use crate::Glyph;
use crate::typography::text as type_size;
use std::time::Duration;
use yummy_gpui::kit::{assets::IconNamed, prelude::FluentBuilder, *};

#[derive(Clone, Copy)]
pub enum Indicator {
    Idle,
    Background,
    Working,
    Blocked,
    Complete,
}

pub fn indicator(state: Indicator, cx: &App) -> Div {
    let colors = crate::theme::colors(cx);
    row()
        .size(px(14.))
        .justify_center()
        .flex_shrink_0()
        .child(match state {
            Indicator::Idle => div()
                .size(px(4.))
                .rounded_full()
                .bg(rgb(colors.text_muted))
                .into_any_element(),
            Indicator::Background => svg()
                .path(Glyph::Hourglass.path())
                .size(px(13.))
                .text_color(rgb(colors.activity_detail))
                .when(!cx.reduce_motion(), |icon| {
                    icon.with_timed_transformation(
                        TimedTransformation::new(Duration::from_millis(2800))
                            .to(Transformation::rotate(radians(std::f32::consts::PI)))
                            .with_rotation_easing(Easing::EaseOutQuint)
                            .with_max_fps(30.),
                    )
                })
                .into_any_element(),
            Indicator::Working => svg()
                .path(Glyph::LoaderCircle.path())
                .size(px(13.))
                .with_timed_transformation(
                    TimedTransformation::rotation(
                        Duration::from_millis(1257),
                        Transformation::default(),
                    )
                    .with_max_fps(60.),
                )
                .text_color(rgb(colors.warning))
                .into_any_element(),
            Indicator::Blocked => glyph(Glyph::CircleAlert, 13.)
                .text_color(rgb(colors.error))
                .into_any_element(),
            Indicator::Complete => glyph(Glyph::CircleCheck, 13.)
                .text_color(rgb(colors.success))
                .into_any_element(),
        })
}

pub fn badge(label: impl Into<SharedString>, cx: &App) -> Div {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    div()
        .px(px(5.))
        .rounded(px(radius.sm.into()))
        .bg(rgb(colors.panel).opacity(0.88))
        .text_size(type_size(12.))
        .line_height(type_size(19.))
        .text_color(rgb(colors.accent))
        .child(label.into())
}
