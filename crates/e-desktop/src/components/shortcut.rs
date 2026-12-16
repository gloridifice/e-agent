use super::row;
use crate::{
    theme,
    typography::{mono, mono_font, regular_font},
};
use yummy_gpui::kit::{component::ActiveTheme, prelude::FluentBuilder, *};

pub fn keycap(
    cap: Stateful<Div>,
    label: impl Into<SharedString>,
    hover: f32,
    cx: &App,
) -> Stateful<Div> {
    let c = theme::colors(cx);
    cap.min_h(px(23.))
        .px(px(7.))
        .cursor_pointer()
        .rounded(px(theme::radius(cx).xs.into()))
        .bg(rgb(c.panel).blend(rgb(c.active).opacity(hover)))
        .border_1()
        .border_color(rgb(c.border).blend(rgb(c.accent).opacity(hover)))
        .font(mono_font(cx))
        .text_size(mono(cx, 12.))
        .text_color(rgb(c.text))
        .child(label.into())
}

pub fn menu_label(text: impl Into<SharedString>, shortcut: &str, w: &Window, cx: &App) -> Div {
    row()
        .flex_1()
        .min_w_0()
        .gap(px(12.))
        .child(div().flex_1().min_w_0().truncate().child(text.into()))
        .child(menu_keys(shortcut, w, cx).0)
}

pub(super) fn menu_keys(label: &str, w: &Window, cx: &App) -> (Div, Pixels) {
    let theme = cx.theme();
    keys(label, theme.mono_font_size, theme.muted_foreground, w, cx)
}

pub type Hint = (String, SharedString);

pub fn hint_strip(
    name: impl Into<SharedString>,
    local: impl IntoIterator<Item = Hint>,
    global: impl IntoIterator<Item = Hint>,
    height: Pixels,
    width: Pixels,
    w: &Window,
    cx: &App,
) -> Div {
    let name = name.into();
    let c = theme::colors(cx);
    let unit = height * (1. / 24.);
    let inset = unit * 14.;
    let gap = unit * 19.;
    let size = unit * 12.;
    let font = regular_font(cx);
    let text_width = |s: &str| measure(s, font.clone(), size, w);
    let group = |(key, text): Hint, global: bool| {
        let (color, label) = if global {
            (rgb(c.activity_detail), c.activity)
        } else {
            (rgb(c.link_hover).opacity(0.75), c.activity_detail)
        };
        let (chord, width) = keys(&key, size, color.into(), w, cx);
        let inner = unit * 5.;
        let width = width + inner + text_width(&text) + gap;
        let item = row()
            .flex_none()
            .gap(inner)
            .text_color(rgb(label))
            .child(chord)
            .child(text);
        (item, width)
    };
    let mut local: Vec<_> = local.into_iter().map(|h| group(h, false)).collect();
    let mut global: Vec<_> = global.into_iter().map(|h| group(h, true)).collect();
    let mut name = (!name.is_empty()).then(|| {
        let width = text_width(&name) + gap;
        (div().flex_none().child(name), width)
    });
    let mut available = width - inset * 2. + gap;
    for (_, width) in local.iter().chain(&global).chain(&name) {
        available -= *width;
    }
    while available < px(0.) {
        let removed = if global.len() > 1 {
            global.pop()
        } else if local.len() > 2 {
            local.pop()
        } else {
            global.pop().or_else(|| name.take()).or_else(|| local.pop())
        };
        let Some((_, width)) = removed else { break };
        available += width;
    }
    row()
        .h(height)
        .px(inset)
        .gap(gap)
        .text_size(size)
        .line_height(height)
        .text_color(rgb(c.activity_detail))
        .whitespace_nowrap()
        .overflow_hidden()
        .children(name.into_iter().chain(local).map(|(view, _)| view))
        .when(!global.is_empty(), |bar| {
            bar.child(
                row()
                    .ml_auto()
                    .gap(gap)
                    .flex_none()
                    .children(global.into_iter().map(|(view, _)| view)),
            )
        })
}

fn measure(text: &str, font: Font, size: Pixels, w: &Window) -> Pixels {
    let mut run = w.text_style().to_run(text.len());
    run.font = font;
    w.text_system()
        .shape_line(text.to_owned().into(), size, &[run], None)
        .width()
        .ceil()
}

// Both the binding registry and native menu actions supply display labels.
fn symbol(key: &str) -> Option<(&'static str, &str)> {
    for (prefix, icon) in [
        ("Ctrl+", "keys/ctrl.svg"),
        ("Alt+", "keys/alt.svg"),
        ("⌥", "keys/alt.svg"),
        ("Super+", "keys/cmd.svg"),
        ("⌘", "keys/cmd.svg"),
        ("Shift+", "keys/shift.svg"),
        ("Enter", "keys/enter.svg"),
        ("←", "keys/left.svg"),
        ("→", "keys/right.svg"),
        ("↑", "keys/up.svg"),
        ("↓", "keys/down.svg"),
    ] {
        if let Some(rest) = key.strip_prefix(prefix) {
            return Some((icon, rest));
        }
    }
    None
}

fn keys(label: &str, size: Pixels, color: Hsla, w: &Window, cx: &App) -> (Div, Pixels) {
    let icon_size = size * (10. / 12.);
    let gap = size * (1. / 12.);
    let font = mono_font(cx);
    let mut view = row()
        .flex_none()
        .justify_end()
        .gap(gap)
        .font(font.clone())
        .text_size(size)
        .text_color(color)
        .whitespace_nowrap();
    let mut width = px(0.);
    for (i, mut key) in label.split(" / ").enumerate() {
        if i > 0 {
            width += measure("/", font.clone(), size, w) + gap;
            view = view.child("/");
        }
        while let Some((path, rest)) = symbol(key) {
            view = view.child(
                svg()
                    .path(path)
                    .size(icon_size)
                    .flex_none()
                    .text_color(color),
            );
            width += icon_size + gap;
            key = rest;
        }
        if !key.is_empty() {
            let text = match key {
                "PageUp" => "PgUp",
                "PageDown" => "PgDn",
                other => other,
            };
            width += measure(text, font.clone(), size, w) + gap;
            view = view.child(text.to_owned());
        }
    }
    (view, (width - gap).max(px(0.)).ceil())
}
