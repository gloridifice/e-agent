//! Safe two-tone ANSI SGR mapping for command output preview.
//!
//! Parses tool and local terminal output through the `vte` terminal parser and
//! emits inert Ratatui spans: explicitly colored runs map to the `colored`
//! style, uncolored runs to the `plain` style, and SGR bold/italic modifiers
//! are preserved. Every other terminal effect (backgrounds, cursor movement,
//! OSC/hyperlinks/titles, erasure, and unsupported controls) is stripped, so no
//! escape byte or control sequence ever reaches the terminal backend.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
pub fn terminal_lines(output: &str, colored: Style, plain: Style) -> Vec<Line<'static>> {
    let display = e_frontend::terminal::display(output, "");
    let mut lines = vec![Line::default()];
    for (range, attrs) in display.runs {
        let mut style = if attrs.foreground { colored } else { plain };
        if attrs.bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        if attrs.italic {
            style = style.add_modifier(Modifier::ITALIC);
        }
        for part in display.text[range].split_inclusive('\n') {
            let text = part.trim_end_matches('\n');
            if !text.is_empty() {
                lines
                    .last_mut()
                    .unwrap()
                    .spans
                    .push(Span::styled(text.to_owned(), style));
            }
            if part.ends_with('\n') {
                lines.push(Line::default());
            }
        }
    }
    lines
}

pub fn output_lines(output: &str, colored: Style, plain: Style) -> Vec<Line<'static>> {
    let normalized = output
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ");
    terminal_lines(
        normalized.strip_suffix('\n').unwrap_or(&normalized),
        colored,
        plain,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::{Color, Modifier};

    fn style(fg: Color, bold: bool, italic: bool) -> Style {
        let mut s = Style::default().fg(fg);
        if bold {
            s = s.add_modifier(Modifier::BOLD);
        }
        if italic {
            s = s.add_modifier(Modifier::ITALIC);
        }
        s
    }

    #[test]
    fn colored_run_maps_to_colored_and_plain_to_plain() {
        let colored = style(Color::Rgb(111, 93, 99), false, false); // bark
        let plain = style(Color::Rgb(77, 66, 75), false, false); // umber
        let lines = terminal_lines("plain \x1b[31mred\x1b[0m plain", colored, plain);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].spans.len(), 3);
        assert_eq!(lines[0].spans[0].content, "plain ");
        assert_eq!(lines[0].spans[0].style.fg, Some(Color::Rgb(77, 66, 75)));
        assert_eq!(lines[0].spans[1].content, "red");
        assert_eq!(lines[0].spans[1].style.fg, Some(Color::Rgb(111, 93, 99)));
        assert_eq!(lines[0].spans[2].content, " plain");
    }

    #[test]
    fn bold_italic_survives_on_colored_run() {
        let colored = style(Color::Rgb(111, 93, 99), false, false);
        let plain = style(Color::Rgb(77, 66, 75), false, false);
        let lines = terminal_lines("\x1b[1;3;32mhi\x1b[0m", colored, plain);
        assert_eq!(lines.len(), 1);
        let span = &lines[0].spans[0];
        assert_eq!(span.content, "hi");
        assert_eq!(span.style.fg, Some(Color::Rgb(111, 93, 99)));
        assert!(span.style.add_modifier.contains(Modifier::BOLD));
        assert!(span.style.add_modifier.contains(Modifier::ITALIC));
    }

    #[test]
    fn crlf_collapses_and_controls_are_stripped() {
        let colored = style(Color::Rgb(111, 93, 99), false, false);
        let plain = style(Color::Rgb(77, 66, 75), false, false);
        let lines = terminal_lines("a\r\nb\rc\x1b]0;title\x07d", colored, plain);
        assert_eq!(
            lines
                .iter()
                .map(|l| l
                    .spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>())
                .collect::<Vec<_>>(),
            vec!["a".to_string(), "b".to_string(), "cd".to_string()],
        );
    }
}
