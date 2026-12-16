use super::*;
use yummy_gpui::{PopupOption, kit::component::ActiveTheme};

pub(in crate::ui) trait ShortcutView {
    fn with_keys(self, label: String, w: &Window, cx: &App) -> Self;
}

impl ShortcutView for PopupOption {
    fn with_keys(self, label: String, w: &Window, cx: &App) -> Self {
        let (view, width) = menu_keys(&label, w, cx);
        self.shortcut_element(label, width, view)
    }
}

pub(in crate::ui) fn menu_keys(label: &str, w: &Window, cx: &App) -> (Div, Pixels) {
    let theme = cx.theme();
    keys(label, theme.mono_font_size, theme.muted_foreground, w, cx)
}

pub(super) fn measure(text: &str, font: Font, size: Pixels, w: &Window) -> Pixels {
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

pub(super) fn keys(label: &str, size: Pixels, color: Hsla, w: &Window, cx: &App) -> (Div, Pixels) {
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
