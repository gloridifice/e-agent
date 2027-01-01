use super::*;
use std::cell::RefCell;

#[derive(Default)]
pub(super) struct RowHelp {
    rows: RefCell<Vec<FocusHandle>>,
    pub(super) scroll: ScrollHandle,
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
        let (row, focus) = surface::help_row(row, text, &self.scroll, false, w, cx);
        self.rows.borrow_mut().push(focus);
        row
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
