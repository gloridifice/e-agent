use crate::theme;
use yummy_gpui::{
    IconButton, IconMotion,
    kit::{
        component::{
            Sizable,
            button::{Button, ButtonCustomVariant, ButtonVariants},
        },
        *,
    },
};

use super::{
    motion::{hover, interactive, mix},
    row,
    surface::{ControlSize, Surface, control_fill, inset},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    #[default]
    Default,
    Ghost,
    Primary,
    Danger,
    DangerPrimary,
}

pub const TOOL_INSET: f32 = 12.;
pub const TOOL_HEIGHT: f32 = 32.;

pub fn button(w: &mut Window, cx: &App, id: impl Into<ElementId>) -> Stateful<Div> {
    button_with(w, cx, id, Variant::Default)
}

/// Compact workspace chrome keeps its original hit area, including at pane zoom.
pub fn ghost_button(w: &mut Window, cx: &App, id: impl Into<ElementId>) -> Stateful<Div> {
    button_with(w, cx, id, Variant::Ghost)
        .min_h(px(28.))
        .px(px(8.))
        .rounded(ControlSize::Compact.radius(cx))
}

pub fn disabled_button(cx: &App, label: impl Into<SharedString>) -> Div {
    let c = theme::colors(cx);
    ControlSize::Default
        .apply(row(), cx)
        .flex_none()
        .justify_center()
        .cursor_default()
        .bg(mix(c.panel, c.text, 0.06))
        .inset_stroke(cx)
        .text_color(rgb(c.text_muted))
        .child(label.into())
}

pub fn button_with(
    w: &mut Window,
    cx: &App,
    id: impl Into<ElementId>,
    variant: Variant,
) -> Stateful<Div> {
    sized_button(w, cx, id, variant, ControlSize::Default)
}

pub fn sized_button(
    w: &mut Window,
    cx: &App,
    id: impl Into<ElementId>,
    variant: Variant,
    size: ControlSize,
) -> Stateful<Div> {
    let (button, t) = interactive(id, w, cx);
    style_button(button, variant, size, t, cx)
}

/// Touch targets share desktop paint and press feedback, without sticky hover.
pub fn touch_button(id: impl Into<ElementId>, variant: Variant, cx: &App) -> Stateful<Div> {
    style_button(row().id(id), variant, ControlSize::Default, 0., cx)
        .role(Role::Button)
        .min_w(px(44.))
        .min_h(px(44.))
        .justify_center()
        .text_size(px(15.))
}

/// Resting button appearance, with no focus, hover, or press behavior.
pub fn button_face(variant: Variant, cx: &App) -> Div {
    let (ink, fill, _) = button_colors(variant, 0., cx);
    button_surface(row(), variant, ControlSize::Default, ink, fill, cx)
}

fn button_colors(variant: Variant, t: f32, cx: &App) -> (Rgba, Rgba, Rgba) {
    let c = theme::colors(cx);
    match variant {
        Variant::Ghost => (
            mix(c.text_secondary, c.text, t),
            rgb(c.hover).opacity(t),
            rgb(c.active),
        ),
        Variant::Default => (rgb(c.text), control_fill(cx, t), mix(c.panel, c.text, 0.08)),
        Variant::Primary | Variant::DangerPrimary => {
            let base = if variant == Variant::Primary {
                c.accent
            } else {
                c.error
            };
            (
                rgb(c.panel),
                mix(base, c.text, 0.12 * t),
                mix(base, c.panel, 0.12),
            )
        }
        Variant::Danger => (
            rgb(c.error),
            mix(c.panel, c.error, 0.12 + 0.05 * t),
            mix(c.panel, c.error, 0.22),
        ),
    }
}

fn button_surface<T: Styled>(
    button: T,
    variant: Variant,
    size: ControlSize,
    ink: Rgba,
    fill: Rgba,
    cx: &App,
) -> T {
    let button = size
        .apply(button, cx)
        .flex_shrink_0()
        .gap(px(6.))
        .text_color(ink)
        .bg(fill);
    if variant == Variant::Ghost {
        button
    } else {
        button.inset_stroke(cx)
    }
}

fn style_button(
    button: Stateful<Div>,
    variant: Variant,
    size: ControlSize,
    t: f32,
    cx: &App,
) -> Stateful<Div> {
    let c = theme::colors(cx);
    let (ink, fill, pressed) = button_colors(variant, t, cx);
    let focus = match variant {
        Variant::Primary | Variant::DangerPrimary => c.panel,
        _ => c.accent,
    };
    button_surface(button, variant, size, ink, fill, cx)
        .cursor_pointer()
        .active(|s| s.bg(pressed))
        .focus_visible(|s| s.shadow(vec![inset(rgb(focus).opacity(0.65))]))
}

/// A native icon action, including tooltip, accessible label and disabled support.
pub fn tool(
    w: &mut Window,
    cx: &App,
    id: impl Into<ElementId>,
    g: crate::Glyph,
    name: impl Into<SharedString>,
) -> IconButton {
    tool_with_hover(w, cx, id, g, name, theme::colors(cx).text)
}

pub fn tool_with_hover(
    w: &mut Window,
    cx: &App,
    id: impl Into<ElementId>,
    g: crate::Glyph,
    name: impl Into<SharedString>,
    hover_ink: u32,
) -> IconButton {
    let id = id.into();
    let name = name.into();
    let style = tool_style(w, cx, &id, name.clone(), hover_ink);
    IconButton::new(id, g, name)
        .icon_only(true)
        .motion(IconMotion::None)
        .map_button(style)
}

pub const SIDEBAR_TOOL_SIZE: Pixels = px(20.);

pub fn sidebar_tool(
    w: &mut Window,
    cx: &App,
    id: impl Into<ElementId>,
    g: crate::Glyph,
    name: impl Into<SharedString>,
) -> Button {
    sidebar_tool_with_hover(w, cx, id, g, name, theme::colors(cx).text)
}

pub fn sidebar_tool_with_hover(
    w: &mut Window,
    cx: &App,
    id: impl Into<ElementId>,
    g: crate::Glyph,
    name: impl Into<SharedString>,
    hover_ink: u32,
) -> Button {
    let id = id.into();
    let name = name.into();
    let style = tool_style(w, cx, &id, name.clone(), hover_ink);
    style(Button::new(id).accessibility_label(name))
        .small()
        .size(SIDEBAR_TOOL_SIZE)
        .px_0()
        .rounded(px(4.))
        .child(super::glyph(g, 12.))
}

fn tool_style(
    w: &mut Window,
    cx: &App,
    id: &ElementId,
    name: SharedString,
    hover_ink: u32,
) -> impl FnOnce(Button) -> Button + use<> {
    let colors = theme::colors(cx);
    let (t, change) = hover(id, w, cx);
    let bg = rgb(colors.text).opacity(t * 0.10);
    let style = ButtonCustomVariant::new(cx)
        .color(rgb(colors.text).opacity(t * 0.31).into())
        .hover(bg.into())
        .active(rgb(colors.active).into())
        .foreground(mix(colors.text_secondary, hover_ink, t).into());
    move |b| {
        b.custom(style)
            .tooltip(name)
            .child(div().id("tool-hover").absolute().inset_0().on_hover(change))
    }
}

pub fn composer_button(w: &mut Window, cx: &App, id: impl Into<ElementId>) -> Stateful<Div> {
    let radius = f32::from(theme::radius(cx).xxl);
    ghost_button(w, cx, id)
        .h(px(TOOL_HEIGHT))
        .rounded(px((radius - TOOL_INSET).max(0.)))
}

pub fn icon_button(w: &mut Window, cx: &App, id: impl Into<ElementId>) -> Stateful<Div> {
    composer_button(w, cx, id)
        .w(px(TOOL_HEIGHT))
        .px_0()
        .justify_center()
}
