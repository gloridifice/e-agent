use crate::{
    components::{
        action::button,
        column, glyph,
        motion::{SlidingHighlights, changed, fade, mix},
        row,
        surface::Surface,
    },
    theme,
    typography::text as type_size,
};
use yummy_gpui::kit::{assets::IconName as Glyph, prelude::FluentBuilder, *};

pub fn section(label: impl Into<SharedString>, cx: &App) -> Div {
    let c = theme::colors(cx);
    row()
        .flex_none()
        .min_h(px(24.))
        .gap(px(12.))
        .text_size(type_size(13.))
        .text_color(rgb(c.text_secondary))
        .child(label.into())
        .child(div().flex_1().h(px(1.)).bg(rgb(c.border).opacity(0.65)))
}

pub fn secondary_label(label: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_color(rgb(theme::colors(cx).text_secondary))
        .child(label.into())
}

pub fn description(label: impl Into<SharedString>, cx: &App) -> Div {
    secondary_label(label, cx).text_size(type_size(13.))
}

pub fn setting_row(label: impl IntoElement) -> Div {
    row().justify_between().child(label)
}

pub fn field(label: impl IntoElement) -> Div {
    column().gap(px(4.)).child(label)
}

pub fn toggle(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    w: &mut Window,
    cx: &App,
) -> Stateful<Div> {
    let c = theme::colors(cx);
    let id = id.into();
    let t = w.with_element_namespace("settings-toggle", |w| {
        fade(id.clone(), enabled, 150., w, cx)
    });
    row()
        .id(id)
        .aria_label(label)
        .cursor_pointer()
        .flex_none()
        .w(px(34.))
        .h(px(20.))
        .px(px(3.))
        .rounded_full()
        .bg(mix(c.border, c.accent, t))
        .child(div().ml(px(14. * t)).size(px(14.)).rounded_full().bg(mix(
            c.text_secondary,
            c.panel,
            t,
        )))
}

pub fn dialog(width: Pixels, height: Pixels, progress: f32, cx: &App) -> Div {
    row()
        .relative()
        .top(px(7. * (1. - progress)))
        .w(width)
        .h(height)
        .rounded(px(theme::radius(cx).xl.into()))
        .shadow_lg()
        .overflow_hidden()
        .bg(rgb(theme::colors(cx).surface))
}

pub fn dialog_stroke(cx: &App) -> Div {
    div()
        .absolute()
        .inset_0()
        .rounded(px(theme::radius(cx).xl.into()))
        .inset_stroke(cx)
}

pub fn dialog_backdrop(progress: f32) -> Div {
    div()
        .absolute()
        .inset_0()
        .bg(rgb(0x000000).opacity(0.5 * progress))
}

#[derive(Clone, Copy)]
pub enum ChoiceIndicator {
    None,
    Check,
}

fn choice(
    item: Stateful<Div>,
    label: impl Into<SharedString>,
    selected: bool,
    indicator: ChoiceIndicator,
    cx: &App,
) -> Stateful<Div> {
    item.when(selected, |el| el.text_color(rgb(theme::colors(cx).accent)))
        .when(matches!(indicator, ChoiceIndicator::Check), |el| {
            el.child(
                div()
                    .size(px(14.))
                    .when(selected, |mark| mark.child(glyph(Glyph::Check, 14.))),
            )
        })
        .child(label.into())
}

pub struct ChoiceGroup {
    highlights: SlidingHighlights<usize>,
    selected: Option<usize>,
}

impl ChoiceGroup {
    pub fn new(id: impl Into<ElementId>, selected: Option<usize>, w: &mut Window) -> Self {
        Self {
            highlights: SlidingHighlights::new(id, selected, w),
            selected,
        }
    }

    pub fn container(&self, base: Div, cx: &App) -> Div {
        let c = theme::colors(cx);
        base.relative().child(self.highlights.layer(
            super::motion::navigation_hover(cx),
            rgb(c.activity),
            px(theme::radius(cx).sm.into()),
        ))
    }

    pub fn item(
        &self,
        index: usize,
        item: Stateful<Div>,
        label: impl Into<SharedString>,
        indicator: ChoiceIndicator,
        cx: &App,
    ) -> Stateful<Div> {
        choice(
            self.highlights.item(index, item).cursor_pointer(),
            label,
            self.selected == Some(index),
            indicator,
            cx,
        )
    }
}

pub fn choice_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    w: &mut Window,
    cx: &App,
) -> Stateful<Div> {
    choice(
        button(w, cx, id)
            .gap(px(6.))
            .bg(rgb(theme::colors(cx).panel)),
        label,
        selected,
        ChoiceIndicator::Check,
        cx,
    )
}

pub struct StepperIds {
    pub value: ElementId,
    pub decrease: ElementId,
    pub increase: ElementId,
}

pub fn stepper<F: Fn(&ClickEvent, &mut Window, &mut App) + 'static>(
    ids: StepperIds,
    label: &str,
    value: impl Into<SharedString>,
    w: &mut Window,
    cx: &App,
    on_step: impl Fn(i16) -> F,
) -> Div {
    let value = value.into();
    let t = changed(ids.value, value.clone(), 130., w, cx);
    let adjust = |id, symbol, icon, delta, w: &mut Window| {
        button(w, cx, id)
            .px(px(6.))
            .aria_label(format!("{label} {symbol}"))
            .child(glyph(icon, 14.))
            .on_click(on_step(delta))
    };
    row()
        .flex_none()
        .justify_between()
        .bg(rgb(theme::colors(cx).panel))
        .rounded(px(theme::radius(cx).sm.into()))
        .inset_stroke(cx)
        .child(adjust(ids.decrease, "−", Glyph::Minus, -1, w))
        .child(
            div()
                .text_size(type_size(13.))
                .text_center()
                .opacity(0.65 + 0.35 * t)
                .child(value),
        )
        .child(adjust(ids.increase, "+", Glyph::Plus, 1, w))
}
