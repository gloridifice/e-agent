use yummy_gpui::kit::*;

use super::Spans;

// Cached runs record only foreground presence. Resolve the active theme at paint time.
fn foreground(style: &mut HighlightStyle) {
    style.color = Some(Default::default());
}

// Only SGR text attributes are interpreted. No cursor, hyperlink or clipboard actions.
fn sgr(style: &mut HighlightStyle, params: &str) {
    if params.len() > 96 {
        return;
    }
    let mut values = params.split(';').map(|s| {
        if s.is_empty() {
            Some(0)
        } else {
            s.parse::<u8>().ok()
        }
    });
    while let Some(Some(n)) = values.next() {
        match n {
            0 => *style = HighlightStyle::default(),
            1 => style.font_weight = Some(FontWeight::BOLD),
            3 => style.font_style = Some(FontStyle::Italic),
            22 => style.font_weight = None,
            23 => style.font_style = None,
            30..=37 | 90..=97 => foreground(style),
            39 => style.color = None,
            38 | 48 | 58 => match values.next() {
                Some(Some(mode @ (5 | 2))) => {
                    let count = if mode == 5 { 1 } else { 3 };
                    if !(0..count).all(|_| values.next().flatten().is_some()) {
                        return;
                    }
                    if n == 38 {
                        foreground(style);
                    }
                }
                _ => return,
            },
            _ => {}
        }
    }
}

pub(super) fn display(raw: &str, terminal: bool) -> (String, Spans) {
    let mut out = String::with_capacity(raw.len());
    let mut spans = Vec::new();
    let mut style = HighlightStyle::default();
    let mut run = 0;
    let mut chars = raw.char_indices().peekable();
    while let Some((_, mut c)) = chars.next() {
        if c == '\x1b' {
            let Some((_, next)) = chars.next() else { break };
            if !matches!(next, '[' | ']' | 'P' | '^' | '_' | 'X') {
                continue;
            }
            c = char::from(next as u8 + 0x40);
        }
        match c {
            '\u{9b}' => {
                let Some(&(start, _)) = chars.peek() else {
                    break;
                };
                for (end, ch) in chars.by_ref() {
                    if ('@'..='~').contains(&ch) {
                        if terminal && ch == 'm' {
                            if run < out.len() && style != HighlightStyle::default() {
                                spans.push((run..out.len(), style));
                            }
                            run = out.len();
                            sgr(&mut style, &raw[start..end]);
                        }
                        break;
                    }
                }
            }
            '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}' => {
                while let Some((_, ch)) = chars.next() {
                    if matches!(ch, '\x07' | '\u{9c}')
                        || (ch == '\x1b' && chars.next_if(|(_, c)| *c == '\\').is_some())
                    {
                        break;
                    }
                }
            }
            '\r' => {
                chars.next_if(|(_, c)| *c == '\n');
                out.push('\n');
            }
            '\n' => out.push('\n'),
            '\t' => out.push_str("    "),
            _ if c.is_control() => {}
            _ => out.push(c),
        }
    }
    if run < out.len() && style != HighlightStyle::default() {
        spans.push((run..out.len(), style));
    }
    (out, spans)
}
