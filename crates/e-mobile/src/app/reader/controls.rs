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

pub(in crate::app) fn icon(
    id: impl Into<ElementId>,
    label: &'static str,
    symbol: Glyph,
    cx: &App,
) -> Stateful<Div> {
    let accent = theme::colors(cx).accent;
    target(id, label, cx)
        .active(move |s| s.text_color(rgb(accent)))
        .size(px(44.))
        .justify_center()
        .child(glyph(symbol, 20.))
}

pub(in crate::app) fn menu_action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    symbol: Glyph,
    cx: &App,
) -> Stateful<Div> {
    let label = label.into();
    target(id, label.clone(), cx)
        .flex_none()
        .px(px(10.))
        .gap(px(10.))
        .text_color(rgb(theme::colors(cx).text))
        .child(glyph(symbol, 17.))
        .child(div().min_w_0().truncate().child(label))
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

impl Mobile {
    pub(super) fn copy_button(
        &self,
        at: usize,
        text: SharedString,
        time: Option<&str>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let id = ("copy", self.reader.index.token(at));
        let source = self.reader.index.source(at);
        let c = theme::colors(cx);
        let copied = self
            .reader
            .copied
            .as_ref()
            .is_some_and(|(key, _)| *key == source);
        let label = if copied {
            localized("已复制", "Copied")
        } else {
            "Copy"
        };
        let button = target(id, label, cx)
            .active(move |s| s.text_color(rgb(c.accent)))
            .gap(px(6.))
            .text_color(rgb(if copied { c.success } else { c.text_secondary }))
            .text_size(px(14.))
            .child(glyph(if copied { Glyph::Check } else { Glyph::Copy }, 16.))
            .when(copied && time.is_none(), |v| v.child(label))
            .when_some(time, |v, time| {
                v.child(
                    caption(time.to_owned(), cx)
                        .font(typography::mono_font(cx))
                        .text_size(px(12.))
                        .line_height(px(16.)),
                )
            });
        button.on_click(cx.listener(move |this, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
            let reset = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1500))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.reader.copied = None;
                    if this.reader.copying == Some(source) {
                        this.reader.copying = None;
                    }
                    cx.notify();
                });
            });
            this.reader.copied = Some((source, reset));
            cx.notify();
        }))
    }
}

pub(super) fn dismiss(w: &mut Window, cx: &mut App) {
    w.blur(cx);
    w.dismiss_virtual_keyboard();
}
