use yummy_gpui::kit::*;

use super::Spans;

const PALETTE: [u32; 16] = [
    0x938b99, 0xef949b, 0xbbca9f, 0xffcea8, 0x9caee5, 0xc4b1f1, 0xa6c9d8, 0xdedade, 0xaba5af,
    0xffa783, 0xaed2a2, 0xffdbb7, 0xb5c4f4, 0xe6b6d2, 0xb5dbe8, 0xe8e5e9,
];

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
            2 => style.fade_out = Some(0.35),
            3 => style.font_style = Some(FontStyle::Italic),
            22 => {
                style.font_weight = None;
                style.fade_out = None;
            }
            23 => style.font_style = None,
            30..=37 | 90..=97 => {
                let index = if n < 90 { n - 30 } else { n - 90 + 8 };
                style.color = Some(rgb(PALETTE[index as usize]).into());
            }
            39 => style.color = None,
            38 | 48 | 58 => match values.next() {
                Some(Some(5)) => {
                    let Some(Some(index)) = values.next() else {
                        return;
                    };
                    if n == 38 {
                        let tone = PALETTE.get(index as usize).copied().unwrap_or(0xa6c9d8);
                        style.color = Some(rgb(tone).into());
                    }
                }
                Some(Some(2)) => {
                    if values.nth(2).flatten().is_some() && n == 38 {
                        style.color = Some(rgb(0xa6c9d8).into());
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
