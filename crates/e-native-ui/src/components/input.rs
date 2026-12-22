use crate::theme;
use yummy_gpui::kit::{
    component::{
        Sizable, Size as InputSize, StyleSized,
        input::{Input, InputState, Textarea, TextareaState},
        select::{SearchableVec, Select, SelectDelegate, SelectState},
    },
    prelude::FluentBuilder,
    *,
};

use super::{
    glyph,
    motion::mix,
    row,
    surface::{ControlSize, Surface, control_fill, inset},
};

pub type StringPicker = SelectState<SearchableVec<String>>;

pub fn searchable_select(
    state: &Entity<StringPicker>,
    label: &'static str,
    search: &'static str,
    w: &Window,
    cx: &App,
) -> Select<SearchableVec<String>> {
    select(state, label, w, cx)
        .search_placeholder(search)
        .highlight_matches(true)
}

pub fn select<D: SelectDelegate>(
    state: &Entity<SelectState<D>>,
    label: &'static str,
    w: &Window,
    cx: &App,
) -> Select<D> {
    let select = Select::new(state)
        .with_size(InputSize::default())
        .menu_max_h(rems(17.5))
        .appearance(false)
        .border_0()
        .rounded(ControlSize::Default.radius(cx))
        .bg(control_fill(cx, 0.))
        .accessibility_label(label);
    if state.focus_handle(cx).contains_focused(w, cx) {
        select.shadow(vec![inset(rgb(theme::colors(cx).accent).opacity(0.65))])
    } else {
        select.inset_stroke(cx)
    }
}

pub fn search_field(
    state: &Entity<InputState>,
    label: &'static str,
    cx: &App,
    configure: impl FnOnce(Input) -> Input,
) -> Div {
    search_field_shell(
        hinted_input(
            state,
            Input::new(state).appearance(false),
            label,
            InputSize::Small,
            cx,
            configure,
        ),
        cx,
    )
}

/// The search field's paint without a native editor or input handlers.
pub fn search_field_face(value: &str, label: &'static str, cx: &App) -> Div {
    let size = InputSize::Small;
    let text = if value.is_empty() {
        input_hint(label, size, cx)
    } else {
        div()
            .input_text_size(size)
            .line_height(rems(1.25))
            .text_color(rgb(theme::colors(cx).text))
            .truncate()
            .child(value.to_owned())
    };
    search_field_shell(row().input_h(size).px(size.input_px()).child(text), cx)
}

fn search_field_shell(field: impl IntoElement, cx: &App) -> Div {
    row()
        .px(px(12.))
        .min_h(px(36.))
        .flex_shrink_0()
        .raised(cx)
        .gap(px(6.))
        .text_color(rgb(theme::colors(cx).text_secondary))
        .child(glyph(crate::Glyph::Search, 14.))
        .child(div().min_w_0().flex_1().child(field))
}

pub fn input(state: &Entity<InputState>, cx: &App) -> Input {
    Input::new(state)
        .appearance(false)
        .raised(cx)
        .rounded(ControlSize::Default.radius(cx))
}

pub fn input_hint(label: impl Into<SharedString>, size: InputSize, cx: &App) -> Div {
    let c = theme::colors(cx);
    div()
        .input_text_size(size)
        .line_height(rems(1.25))
        .text_color(mix(c.text_muted, c.text_secondary, 0.65))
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
    hinted_input(state, input(state, cx), label, size, cx, configure)
}

fn hinted_input(
    state: &Entity<InputState>,
    field: Input,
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
        .child(configure(field.with_size(size).aria_label(label.clone())))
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

pub fn textarea(state: &Entity<TextareaState>) -> Textarea {
    Textarea::new(state)
}

/// A native multiline editor for a host that paints its own frame.
pub fn embedded_textarea(state: &Entity<TextareaState>) -> Textarea {
    textarea(state).appearance(false).bordered(false)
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
        .child(configure(
            embedded_textarea(state).with_size(size).aria_label(label),
        ))
}
