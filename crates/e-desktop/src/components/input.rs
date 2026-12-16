use crate::theme;
use yummy_gpui::kit::{
    component::{
        Sizable, Size as InputSize, StyleSized,
        input::{Input, InputState, Textarea, TextareaState},
    },
    prelude::FluentBuilder,
    *,
};

use super::row;

pub fn input_hint(label: impl Into<SharedString>, size: InputSize, cx: &App) -> Div {
    div()
        .input_text_size(size)
        .line_height(rems(1.25))
        .text_color(rgb(theme::colors(cx).activity_detail))
        .truncate()
        .child(label.into())
}

pub fn text_input(
    state: &Entity<InputState>,
    label: impl Into<SharedString>,
    size: InputSize,
    cx: &App,
    configure: impl FnOnce(Input) -> Input,
) -> Div {
    // Native placeholders share the muted color with unrelated labels and chart axes.
    let label = label.into();
    div()
        .relative()
        .w_full()
        .min_w_0()
        .input_h(size)
        .child(configure(
            Input::new(state).with_size(size).aria_label(label.clone()),
        ))
        .when(state.read(cx).text().len() == 0, |field| {
            field.child(
                row()
                    .absolute()
                    .inset_0()
                    .px(size.input_px())
                    .child(input_hint(label, size, cx)),
            )
        })
}

/// A native multiline editor for a host that paints its own frame.
pub fn textarea(state: &Entity<TextareaState>) -> Textarea {
    Textarea::new(state).appearance(false).bordered(false)
}

pub fn hinted_textarea(
    field: Div,
    state: &Entity<TextareaState>,
    label: impl Into<SharedString>,
    size: InputSize,
    cx: &App,
    configure: impl FnOnce(Textarea) -> Textarea,
) -> Div {
    let label = label.into();
    field
        .relative()
        .when(state.read(cx).text().len() == 0, |field| {
            field.child(
                input_hint(label.clone(), size, cx)
                    .absolute()
                    .top(size.input_py())
                    .left(size.input_px())
                    .right(size.input_px()),
            )
        })
        .child(configure(textarea(state).with_size(size).aria_label(label)))
}
