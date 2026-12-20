use super::Spans;
use yummy_gpui::kit::*;

pub(super) fn display(raw: &str, terminal: bool) -> (String, Spans) {
    let display = e_frontend::terminal::display(raw, "    ");
    let spans = display
        .runs
        .into_iter()
        .filter_map(|(range, attrs)| {
            (terminal && attrs != Default::default()).then(|| {
                (
                    range,
                    HighlightStyle {
                        color: attrs.foreground.then(Default::default),
                        font_weight: attrs.bold.then_some(FontWeight::BOLD),
                        font_style: attrs.italic.then_some(FontStyle::Italic),
                        ..Default::default()
                    },
                )
            })
        })
        .collect();
    (display.text, spans)
}
