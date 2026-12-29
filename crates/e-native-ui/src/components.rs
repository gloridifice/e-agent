//! Native application controls. Commands, input state, and focus policy belong to the host.
use crate::Glyph;
use yummy_gpui::kit::{
    component::{Icon, Sizable},
    *,
};

pub mod action;
pub mod copy;
pub mod feedback;
pub mod form;
pub mod input;
pub mod motion;
pub mod navigation;
pub mod popup;
pub mod scroll_edge;
pub mod settings;
pub mod shortcut;
pub mod surface;

pub fn tooltip(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let label = label.into();
    move |window, cx| component::tooltip::Tooltip::new(label.clone()).build(window, cx)
}

pub fn row() -> Div {
    div().flex().items_center()
}

pub fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}

pub fn glyph(g: Glyph, size: f32) -> Icon {
    Icon::new(g).with_size(px(size))
}
