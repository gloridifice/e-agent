mod surface;
use crate::theme;
pub use surface::InputSurface;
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
    surface::{ControlSize, FIELD_INSET, field_text},
};

pub type StringPicker = SelectState<SearchableVec<String>>;

pub fn searchable_select(
    state: &Entity<StringPicker>,
    label: &'static str,
    search: &'static str,
    cx: &App,
    configure: impl FnOnce(Select<SearchableVec<String>>) -> Select<SearchableVec<String>>,
) -> InputSurface {
    select(state, label, false, cx, |picker| {
        configure(picker.search_placeholder(search).highlight_matches(true))
    })
}

pub fn select<D: SelectDelegate>(
    state: &Entity<SelectState<D>>,
    label: &'static str,
    disabled: bool,
    cx: &App,
    configure: impl FnOnce(Select<D>) -> Select<D>,
) -> InputSurface {
    let select = field_text(Select::new(state).with_size(InputSize::Small))
        .h(super::settings::CONTROL_HEIGHT)
        .px(FIELD_INSET)
        .menu_max_h(rems(17.5))
        .appearance(false)
        .border_0()
        .rounded(ControlSize::Default.radius(cx))
        .accessibility_label(label);
    let base = div()
        .min_w_0()
        .rounded(ControlSize::Default.radius(cx))
        .child(configure(select).disabled(disabled));
    InputSurface::field(base, state, cx)
        .with_disabled(disabled)
        .flat()
}

pub fn search_field(
    state: &Entity<InputState>,
    label: &'static str,
    cx: &App,
    configure: impl FnOnce(Input) -> Input,
) -> InputSurface {
    InputSurface::field(
        search_field_shell(
            hinted_input(state, px(0.), label, InputSize::Small, cx, configure),
            cx,
        ),
        state,
        cx,
    )
}

/// The search field's paint without a native editor or input handlers.
pub fn search_field_face(value: &str, label: &'static str, cx: &App) -> InputSurface {
    let size = InputSize::Small;
    let text = if value.is_empty() {
        field_text(input_hint(label, size, cx))
    } else {
        field_text(div())
            .text_color(rgb(theme::colors(cx).text))
            .truncate()
            .child(value.to_owned())
    };
    InputSurface::face(
        search_field_shell(row().input_h(size).child(text), cx),
        false,
    )
}

fn search_field_shell(field: impl IntoElement, cx: &App) -> Div {
    row()
        .px(FIELD_INSET)
        .min_h(ControlSize::Default.height())
        .flex_shrink_0()
        .rounded(ControlSize::Default.radius(cx))
        .gap(FIELD_INSET)
        .text_color(rgb(theme::colors(cx).text_secondary))
        .child(glyph(crate::Glyph::Search, 14.))
        .child(div().min_w_0().flex_1().child(field))
}

pub fn input(
    state: &Entity<InputState>,
    cx: &App,
    configure: impl FnOnce(Input) -> Input,
) -> InputSurface {
    InputSurface::field(
        div()
            .min_w_0()
            .rounded(ControlSize::Default.radius(cx))
            .child(configure(
                field_text(Input::new(state).appearance(false)).px(FIELD_INSET),
            )),
        state,
        cx,
    )
}

pub fn multiline(state: &Entity<TextareaState>, cx: &App) -> InputSurface {
    InputSurface::field(
        div().min_w_0().rounded(ControlSize::Default.radius(cx)),
        state,
        cx,
    )
}

pub fn read_only_field(cx: &App) -> InputSurface {
    InputSurface::face(
        field_text(row())
            .min_h(ControlSize::Default.height())
            .rounded(ControlSize::Default.radius(cx))
            .pl(FIELD_INSET)
            .pr(px(2.)),
        false,
    )
}

pub fn disabled_field(cx: &App) -> InputSurface {
    InputSurface::face(
        field_text(div()).rounded(ControlSize::Default.radius(cx)),
        true,
    )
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
) -> InputSurface {
    InputSurface::field(
        hinted_input(state, FIELD_INSET, label, size, cx, configure)
            .rounded(ControlSize::Default.radius(cx)),
        state,
        cx,
    )
}

fn hinted_input(
    state: &Entity<InputState>,
    inset: Pixels,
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
            field_text(Input::new(state).appearance(false).with_size(size))
                .px(inset)
                .aria_label(label.clone()),
        ))
        .when(state.read(cx).text().len() == 0, |field| {
            field.child(
                row()
                    .absolute()
                    .inset_0()
                    .px(inset)
                    .child(field_text(input_hint(label, size, cx))),
            )
        })
}

pub fn form_textarea(
    state: &Entity<TextareaState>,
    cx: &App,
    configure: impl FnOnce(Textarea) -> Textarea,
) -> InputSurface {
    // Kit derives the editor's internal horizontal padding from its size.
    let size = InputSize::Small;
    multiline(state, cx)
        .py(FIELD_INSET - size.input_py())
        .child(configure(field_text(
            embedded_textarea(state).with_size(size),
        )))
}

pub fn hinted_form_textarea(
    state: &Entity<TextareaState>,
    label: &'static str,
    cx: &App,
) -> InputSurface {
    form_textarea(state, cx, |editor| editor.aria_label(label))
        .relative()
        .when(state.read(cx).text().len() == 0, |frame| {
            frame.child(
                field_text(input_hint(label, InputSize::Small, cx))
                    .absolute()
                    .top(FIELD_INSET)
                    .left(FIELD_INSET)
                    .right(FIELD_INSET),
            )
        })
}

/// A native multiline editor for a host that paints its own frame.
pub fn embedded_textarea(state: &Entity<TextareaState>) -> Textarea {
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
        .child(configure(
            embedded_textarea(state).with_size(size).aria_label(label),
        ))
}
