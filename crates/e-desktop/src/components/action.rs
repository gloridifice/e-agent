use crate::{theme, typography};
use yummy_gpui::{
    IconButton, IconMotion,
    kit::{
        assets::IconName,
        component::button::{ButtonCustomVariant, ButtonVariants},
        *,
    },
};

use super::motion::{hover, interactive, mix};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    #[default]
    Quiet,
    Primary,
    Danger,
}

pub const TOOL_INSET: f32 = 12.;
pub const TOOL_HEIGHT: f32 = 32.;

pub fn button(w: &mut Window, cx: &App, id: impl Into<ElementId>) -> Stateful<Div> {
    button_with(w, cx, id, Variant::Quiet)
}

pub fn button_with(
    w: &mut Window,
    cx: &App,
    id: impl Into<ElementId>,
    variant: Variant,
) -> Stateful<Div> {
    let colors = theme::colors(cx);
    let radius = theme::radius(cx);
    let (button, t) = interactive(id, w, cx);
    let ink = match variant {
        Variant::Quiet => mix(colors.text_secondary, colors.text, t),
        Variant::Primary => rgb(colors.accent),
        Variant::Danger => rgb(colors.error),
    };
    button
        .cursor_pointer()
        .flex_shrink_0()
        .min_h(px(28.))
        .px(px(8.))
        .gap(px(6.))
        .text_size(typography::text(13.))
        .line_height(relative(1.22))
        .rounded(px(radius.sm.into()))
        .text_color(ink)
        .bg(rgb(colors.hover).opacity(t))
        .active(|s| s.bg(rgb(colors.active)))
}

/// A native icon action, including tooltip, accessible label and disabled support.
pub fn tool(
    w: &mut Window,
    cx: &App,
    id: impl Into<ElementId>,
    g: IconName,
    name: impl Into<SharedString>,
) -> IconButton {
    tool_with_hover(w, cx, id, g, name, theme::colors(cx).text)
}

pub fn tool_with_hover(
    w: &mut Window,
    cx: &App,
    id: impl Into<ElementId>,
    g: IconName,
    name: impl Into<SharedString>,
    hover_ink: u32,
) -> IconButton {
    let colors = theme::colors(cx);
    let id = id.into();
    let (t, change) = hover(&id, w, cx);
    let bg = rgb(colors.hover).opacity(t);
    let style = ButtonCustomVariant::new(cx)
        .color(rgb(colors.text).opacity(t * 0.31).into())
        .hover(bg.into())
        .active(rgb(colors.active).into())
        .foreground(mix(colors.text_secondary, hover_ink, t).into());
    let name = name.into();
    IconButton::new(id, g, name.clone())
        .icon_only(true)
        .motion(IconMotion::None)
        .map_button(|b| {
            b.custom(style)
                .tooltip(name)
                .child(div().id("tool-hover").absolute().inset_0().on_hover(change))
        })
}

pub fn composer_button(w: &mut Window, cx: &App, id: impl Into<ElementId>) -> Stateful<Div> {
    let radius = f32::from(theme::radius(cx).xxl);
    button(w, cx, id)
        .h(px(TOOL_HEIGHT))
        .rounded(px((radius - TOOL_INSET).max(0.)))
}

pub fn icon_button(w: &mut Window, cx: &App, id: impl Into<ElementId>) -> Stateful<Div> {
    composer_button(w, cx, id)
        .w(px(TOOL_HEIGHT))
        .px_0()
        .justify_center()
}
