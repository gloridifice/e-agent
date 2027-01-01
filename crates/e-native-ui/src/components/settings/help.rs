use crate::theme;
use std::rc::Rc;
use yummy_gpui::kit::{base::ElementExt, component::tooltip::Tooltip, prelude::FluentBuilder, *};

fn tip(text: &'static str, w: &mut Window, cx: &mut App) -> AnyView {
    Tooltip::new(text).max_w(px(320.)).build(w, cx)
}

/// The host can include the returned handle in its own keyboard navigation.
pub fn help_row(
    row: Stateful<Div>,
    text: &'static str,
    scroll: &ScrollHandle,
    tab_stop: bool,
    w: &mut Window,
    cx: &App,
) -> (Stateful<Div>, FocusHandle) {
    let id = Element::id(&row).expect("settings help requires a stable row id");
    let (focus, entered) = w.with_global_id((id, "settings-help").into(), |key, w| {
        w.with_element_state(key, |old: Option<(FocusHandle, bool)>, w| {
            let (focus, was_focused) =
                old.unwrap_or_else(|| (cx.focus_handle().tab_stop(tab_stop), false));
            let focused = focus.is_focused(w) && w.last_input_was_keyboard();
            ((focus.clone(), focused && !was_focused), (focus, focused))
        })
    });
    let row = row
        .track_focus(&focus)
        .aria_description(text)
        .tooltip(move |w, cx| tip(text, w, cx))
        .when(focus.is_focused(w) && w.last_input_was_keyboard(), |row| {
            let scroll = scroll.clone();
            row.bg(rgb(theme::colors(cx).hover))
                .on_prepaint(move |bounds, w, cx| {
                    let view = w.content_mask().bounds;
                    let dy = (view.top() - bounds.top()).max(px(0.))
                        + (view.bottom() - bounds.bottom()).min(px(0.));
                    if entered && dy != px(0.) && bounds.size.height <= view.size.height {
                        scroll.set_offset(scroll.offset() + point(px(0.), dy));
                        w.request_animation_frame();
                        return;
                    }
                    if !view.intersects(&bounds) {
                        return;
                    }
                    let view = tip(text, w, cx);
                    w.set_tooltip(AnyTooltip {
                        view,
                        mouse_position: bounds.bottom_left(),
                        check_visible_and_update: Rc::new(|_, w, _| w.last_input_was_keyboard()),
                    });
                })
        });
    (row, focus)
}
