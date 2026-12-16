use super::{glyph, shortcut};
use crate::theme;
use std::time::Instant;
use yummy_gpui::kit::{assets::IconName as Glyph, component::Icon, *};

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

pub enum MenuMark {
    Plain,
    Icon(Glyph),
    Checked,
    Destructive,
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
    match mark {
        MenuMark::Plain => item,
        MenuMark::Icon(icon) => item.icon(Icon::new(icon)),
        MenuMark::Checked => {
            item.icon(glyph(Glyph::Check, 15.).text_color(rgb(theme::colors(cx).accent)))
        }
        MenuMark::Destructive => item.icon(Icon::new(Glyph::TriangleAlert)).danger(),
    }
}

pub fn completion_option(label: impl Into<SharedString>, description: &str) -> PopupOption {
    PopupOption::new(label).shortcut(description.chars().take(52).collect::<String>())
}
