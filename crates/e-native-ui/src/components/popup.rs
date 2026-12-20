use super::{glyph, shortcut};
use crate::Glyph;
use crate::theme;
use std::time::Instant;
use yummy_gpui::kit::{component::Icon, *};

pub use yummy_gpui::{OptionsPopup, PopupOption};

pub fn options_popup(
    id: impl Into<ElementId>,
    rows: Vec<PopupOption>,
    opened: Instant,
    highlighted: Option<usize>,
) -> OptionsPopup {
    let popup = OptionsPopup::new(id, rows).opened_at(opened);
    match highlighted {
        Some(index) => popup.highlighted(index),
        None => popup,
    }
}

#[derive(Clone, Copy)]
pub enum MenuMark {
    Plain,
    Icon(Glyph),
    Checked,
    Destructive,
}

impl MenuMark {
    pub fn icon(self, cx: &App) -> Option<Icon> {
        Some(match self {
            Self::Plain => return None,
            Self::Icon(icon) => glyph(icon, 15.),
            Self::Checked => glyph(Glyph::Check, 15.).text_color(rgb(theme::colors(cx).accent)),
            Self::Destructive => glyph(Glyph::TriangleAlert, 15.),
        })
    }
}

pub fn menu_option(
    label: impl Into<SharedString>,
    keys: Option<&str>,
    mark: MenuMark,
    w: &Window,
    cx: &App,
) -> PopupOption {
    let mut item = PopupOption::new(label);
    if let Some(keys) = keys {
        let (view, width) = shortcut::menu_keys(keys, w, cx);
        item = item.shortcut_element(keys.to_owned(), width, view);
    }
    if let Some(icon) = mark.icon(cx) {
        item = item.icon(icon);
    }
    if matches!(mark, MenuMark::Destructive) {
        item = item.danger();
    }
    item
}
