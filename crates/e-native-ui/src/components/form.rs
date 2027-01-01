use crate::Glyph;
use crate::{
    components::{
        column, glyph,
        input::InputSurface,
        motion::{SlidingHighlights, changed, fade, hover_state, interactive, mix},
        row,
        settings::CONTROL_HEIGHT,
        surface::{ControlSize, FIELD_INSET, Surface, field_text},
    },
    theme,
    typography::text as type_size,
};
use std::ops::RangeInclusive;
use yummy_gpui::kit::{prelude::FluentBuilder, *};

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

fn property_row() -> Div {
    row()
        .flex_none()
        .min_h(ControlSize::Default.height())
        .gap(px(8.))
        .justify_between()
}

pub fn setting_row(label: impl IntoElement) -> Div {
    property_row()
        .flex_wrap()
        .child(div().max_w_full().child(label))
}

pub fn field(label: impl IntoElement) -> Div {
    column().flex_none().min_w_0().gap(px(4.)).child(label)
}

pub struct Toggle {
    id: ElementId,
    label: SharedString,
    content: Option<AnyElement>,
    checked: bool,
    disabled: bool,
    settings: bool,
}

impl Toggle {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, checked: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            content: None,
            checked,
            disabled: false,
            settings: false,
        }
    }

    pub fn settings(mut self) -> Self {
        self.settings = true;
        self
    }

    pub fn content(mut self, label: impl IntoElement) -> Self {
        self.content = Some(label.into_any_element());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_toggle(
        self,
        w: &mut Window,
        cx: &App,
        change: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let c = theme::colors(cx);
        let t = w.with_element_namespace("settings-toggle", |w| {
            fade(self.id.clone(), self.checked, 150., w, cx)
        });
        let base = property_row()
            .id(self.id.clone())
            .role(Role::Switch)
            .aria_label(self.label.clone())
            .aria_toggled(self.checked.into())
            .interactive_row(cx)
            .when(self.settings, |row| row.py_0().gap(px(12.)));
        let (base, over) = if self.disabled {
            (base.opacity(0.55).cursor_default(), 0.)
        } else {
            let (hovered, listen) = hover_state(&self.id, w);
            let over = w.with_element_namespace("toggle-hover", |w| {
                fade(self.id.clone(), hovered, 150., w, cx)
            });
            (
                base.cursor_pointer()
                    .on_hover(listen)
                    .on_click(change)
                    .bg(rgb(c.text).opacity(0.06 * over))
                    .focus_visible(|s| s.bg(rgb(c.hover)))
                    .active(|s| s.bg(rgb(c.text).opacity(0.10))),
                over,
            )
        };
        let (width, thumb, fill, on) = if self.settings {
            (40., 12., mix(c.background, c.accent, t), c.background)
        } else {
            (34., 14., mix(c.border, c.accent, t), c.panel)
        };
        let track = row()
            .flex_none()
            .w(px(width))
            .h(px(20.))
            .px(px((20. - thumb) / 2.))
            .rounded_full()
            .bg(fill.blend(rgb(c.text).opacity(0.12 * over)))
            .child(
                div()
                    .ml(px((width - 20.) * t))
                    .size(px(thumb))
                    .rounded_full()
                    .bg(mix(c.text_secondary, on, t)),
            );
        let content = self
            .content
            .or_else(|| (!self.settings).then(|| self.label.into_any_element()));
        base.when_some(content, |r, content| {
            r.child(div().min_w_0().flex_1().child(content))
        })
        .child(track)
    }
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

pub struct Segments {
    highlights: SlidingHighlights<usize>,
    selected: Option<usize>,
    settings: bool,
}

impl Segments {
    pub fn new(id: impl Into<ElementId>, selected: usize, w: &mut Window) -> Self {
        Self {
            highlights: SlidingHighlights::new(id, Some(selected), w),
            selected: Some(selected),
            settings: false,
        }
    }

    pub fn settings(
        id: impl Into<ElementId>,
        selected: impl Into<Option<usize>>,
        w: &mut Window,
    ) -> Self {
        let selected = selected.into();
        Self {
            highlights: SlidingHighlights::new(id, selected, w),
            selected,
            settings: true,
        }
    }

    pub fn container(&self, cx: &App) -> Div {
        let c = theme::colors(cx);
        row()
            .flex_none()
            .relative()
            .flex_wrap()
            .p(px(3.))
            .gap(px(2.))
            .bg(rgb(c.background))
            .rounded(ControlSize::Default.radius(cx))
            .when(!self.settings, |el| el.inset_stroke(cx))
            .child(self.highlights.layer(
                rgb(c.text).opacity(0.07),
                rgb(theme::control_selection(cx)),
                ControlSize::Compact.radius(cx),
            ))
    }

    pub fn item(
        &self,
        index: usize,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        cx: &App,
    ) -> Stateful<Div> {
        let c = theme::colors(cx);
        let item = field_text(ControlSize::Compact.apply(row().id(id), cx))
            .px(FIELD_INSET)
            .cursor_pointer()
            .justify_center()
            .max_w_full()
            .flex_1()
            .min_w(type_size(88.))
            .when(self.settings, |el| {
                el.min_h(CONTROL_HEIGHT - px(6.)).px(px(5.))
            })
            .when(self.selected == Some(index), |el| {
                el.text_color(rgb(c.accent))
            })
            .active(|s| s.bg(rgb(c.text).opacity(0.12)));
        self.highlights
            .item(index, item)
            .child(div().min_w_0().text_center().child(label.into()))
    }
}

pub fn choice_buttons() -> Div {
    row().flex_none().flex_wrap().gap(px(8.))
}

pub fn choice_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    w: &mut Window,
    cx: &App,
) -> Stateful<Div> {
    let c = theme::colors(cx);
    let id = id.into();
    let (hovered, listen) = hover_state(&id, w);
    let over = w.with_element_namespace("choice-hover", |w| fade(id.clone(), hovered, 120., w, cx));
    let t = w.with_element_namespace("choice-selected", |w| {
        fade(id.clone(), selected, 120., w, cx)
    });
    let mark = row()
        .flex_none()
        .relative()
        .size(px(14.))
        .justify_center()
        .when(t < 1., |slot| {
            slot.child(
                div()
                    .size(px(5.))
                    .rounded_full()
                    .bg(mix(c.text_muted, c.text_secondary, over).opacity(1. - t)),
            )
        })
        .when(t > 0., |slot| {
            slot.child(
                row()
                    .absolute()
                    .inset_0()
                    .justify_center()
                    .opacity(t)
                    .text_color(rgb(c.accent))
                    .child(glyph(Glyph::Check, 14.)),
            )
        });
    field_text(ControlSize::Default.apply(row().id(id), cx))
        .min_h(CONTROL_HEIGHT)
        .px(FIELD_INSET)
        .relative()
        .cursor_pointer()
        .on_hover(listen)
        .justify_center()
        .max_w_full()
        .gap(px(6.))
        .text_color(mix(c.text, c.accent, t))
        .bg(rgb(theme::control_selection(cx)).opacity(t))
        .active(|s| s.bg(rgb(c.active)))
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(ControlSize::Default.radius(cx))
                .bg(rgb(c.text).opacity(0.07 + 0.06 * over)),
        )
        .child(mark)
        .child(label.into())
}

pub struct StepperIds {
    pub value: ElementId,
    pub decrease: ElementId,
    pub increase: ElementId,
}

pub struct StepValue {
    pub value: u16,
    pub range: RangeInclusive<u16>,
    pub unit: &'static str,
}

pub fn stepper<F: Fn(&ClickEvent, &mut Window, &mut App) + 'static>(
    ids: StepperIds,
    label: &str,
    value: StepValue,
    w: &mut Window,
    cx: &App,
    on_step: impl Fn(i16) -> F,
) -> InputSurface {
    let frame_id = ids.value.clone();
    let c = theme::colors(cx);
    let t = changed(ids.value, value.value, 130., w, cx);
    let adjust = |id, symbol, icon, delta, enabled, w: &mut Window| {
        let button = if enabled {
            let (button, over) = interactive(id, w, cx);
            button
                .cursor_pointer()
                .on_click(on_step(delta))
                .text_color(mix(c.text_secondary, c.text, over))
                .bg(rgb(c.text).opacity(0.09 * over))
                .active(|s| s.bg(rgb(c.text).opacity(0.16)))
        } else {
            row()
                .id(id)
                .cursor_default()
                .text_color(rgb(c.text_muted).opacity(0.55))
        };
        button
            .flex_none()
            .w(FIELD_INSET * 2. + px(14.))
            .min_h(CONTROL_HEIGHT)
            .justify_center()
            .rounded(ControlSize::Default.radius(cx))
            .aria_label(format!("{label} {symbol}"))
            .child(glyph(icon, 14.))
    };
    let base = field_text(ControlSize::Default.apply(row(), cx))
        .min_h(CONTROL_HEIGHT)
        .flex_none()
        .px_0()
        .child(adjust(
            ids.decrease,
            "−",
            Glyph::Minus,
            -1,
            value.value > *value.range.start(),
            w,
        ))
        .child(
            div()
                .flex_1()
                .text_center()
                .opacity(0.65 + 0.35 * t)
                .child(format!("{}{}", value.value, value.unit)),
        )
        .child(adjust(
            ids.increase,
            "+",
            Glyph::Plus,
            1,
            value.value < *value.range.end(),
            w,
        ));
    InputSurface::stepper(
        base,
        frame_id,
        value.range.start() == value.range.end(),
        w,
        cx,
    )
}
