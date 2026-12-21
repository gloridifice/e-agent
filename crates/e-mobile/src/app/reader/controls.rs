use super::*;
use e_native_ui::components::surface::{ControlSize, Surface};
use yummy_gpui::kit::component::input::Input;

pub(super) fn target(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    touch_button(id, Variant::Ghost, cx)
        .aria_label(label.into())
        .justify_start()
        .px_0()
        .text_size(px(16.))
        .gap(px(8.))
}

pub(super) fn icon(
    id: impl Into<ElementId>,
    label: &'static str,
    symbol: Glyph,
    cx: &App,
) -> Stateful<Div> {
    target(id, label, cx)
        .size(px(44.))
        .justify_center()
        .child(glyph(symbol, 20.))
}

pub(super) fn action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let label = label.into();
    target(id, label.clone(), cx)
        .justify_center()
        .px(px(8.))
        .text_size(px(15.))
        .child(div().min_w_0().child(label))
}

pub(super) fn primary(id: impl Into<ElementId>, label: &'static str, cx: &App) -> Stateful<Div> {
    touch_button(id, Variant::Primary, cx)
        .aria_label(label)
        .child(label)
}

pub(super) fn danger(id: impl Into<ElementId>, label: &'static str, cx: &App) -> Stateful<Div> {
    touch_button(id, Variant::Danger, cx)
        .aria_label(label)
        .child(label)
}

pub(super) fn caption(label: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .min_w_0()
        .text_size(px(14.))
        .line_height(px(20.))
        .text_color(rgb(theme::colors(cx).text_secondary))
        .child(label.into())
}

pub(super) fn heading(label: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(17.))
        .child(label.into())
}

pub(super) fn empty(symbol: Glyph, title: &'static str, detail: &'static str, cx: &App) -> Div {
    column()
        .flex_shrink_0()
        .items_center()
        .text_center()
        .py(px(32.))
        .gap(px(8.))
        .child(
            div()
                .mb(px(4.))
                .text_color(rgb(theme::colors(cx).accent))
                .child(glyph(symbol, 28.)),
        )
        .child(heading(title))
        .child(caption(detail, cx))
}

pub(super) fn search(state: &Entity<InputState>, hint: &'static str, cx: &App) -> Stateful<Div> {
    let c = theme::colors(cx);
    let focus = state.read(cx).focus_handle(cx);
    row()
        .id(hint)
        .on_click(move |_, w, cx| {
            if !focus.is_focused(w) {
                focus.focus(w, cx);
                w.request_virtual_keyboard();
            }
        })
        .flex_shrink_0()
        .pl(px(12.))
        .min_h(px(44.))
        .raised(cx)
        .rounded(ControlSize::Default.radius(cx))
        .child(
            div()
                .text_color(rgb(c.text_secondary))
                .child(glyph(Glyph::Search, 17.)),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .when(state.read(cx).value().is_empty(), |v| {
                    v.child(
                        row()
                            .absolute()
                            .inset_0()
                            .pl(px(12.))
                            .child(caption(hint, cx)),
                    )
                })
                .child(
                    Input::new(state)
                        .appearance(false)
                        .bordered(false)
                        .aria_label(hint)
                        .min_h(px(44.)),
                ),
        )
}

pub(super) fn copy(
    id: impl Into<ElementId>,
    source: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let source = source.into();
    target(id, "Copy", cx)
        .w(px(44.))
        .justify_center()
        .text_color(rgb(theme::colors(cx).text_secondary))
        .child(glyph(Glyph::Copy, 16.))
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(source.to_string()))
        })
}

pub(super) fn dismiss(w: &mut Window, cx: &mut App) {
    w.blur(cx);
    w.dismiss_virtual_keyboard();
}
