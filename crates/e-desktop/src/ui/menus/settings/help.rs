use super::*;
use std::{cell::RefCell, rc::Rc};
use yummy_gpui::kit::{base::ElementExt, component::tooltip::Tooltip};

#[derive(Default)]
pub(super) struct RowHelp {
    rows: RefCell<Vec<FocusHandle>>,
    pub(super) scroll: ScrollHandle,
}

fn tip(text: &'static str, w: &mut Window, cx: &mut App) -> AnyView {
    Tooltip::new(text).max_w(px(320.)).build(w, cx)
}

impl RowHelp {
    pub(super) fn begin_page(&self) {
        self.rows.borrow_mut().clear();
    }

    pub(super) fn row(
        &self,
        row: Stateful<Div>,
        text: &'static str,
        w: &mut Window,
        cx: &App,
    ) -> Stateful<Div> {
        let id = Element::id(&row).expect("settings help requires a stable row id");
        let (focus, entered) = w.with_global_id((id, "settings-help").into(), |key, w| {
            w.with_element_state(key, |old: Option<(FocusHandle, bool)>, w| {
                let (focus, was_focused) = old.unwrap_or_else(|| (cx.focus_handle(), false));
                let focused = focus.is_focused(w) && w.last_input_was_keyboard();
                ((focus.clone(), focused && !was_focused), (focus, focused))
            })
        });
        self.rows.borrow_mut().push(focus.clone());
        row.track_focus(&focus)
            .aria_description(text)
            .tooltip(move |w, cx| tip(text, w, cx))
            .when(focus.is_focused(w) && w.last_input_was_keyboard(), |row| {
                let scroll = self.scroll.clone();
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
                            check_visible_and_update: Rc::new(|_, w, _| {
                                w.last_input_was_keyboard()
                            }),
                        });
                    })
            })
    }
}

impl Desktop {
    pub(in crate::ui) fn can_browse_setting_help(&self, w: &Window) -> bool {
        let rows = self.settings_view.help.rows.borrow();
        !rows.is_empty() && (self.focus.is_focused(w) || rows.iter().any(|row| row.is_focused(w)))
    }

    pub(in crate::ui::menus) fn browse_setting_help(
        &self,
        previous: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let rows = self.settings_view.help.rows.borrow();
        let current = rows.iter().position(|row| row.is_focused(w));
        let next = if previous {
            current.unwrap_or(rows.len()).checked_sub(1)
        } else {
            Some(current.map_or(0, |index| index + 1))
        };
        w.focus(next.and_then(|i| rows.get(i)).unwrap_or(&self.focus), cx);
    }
}
