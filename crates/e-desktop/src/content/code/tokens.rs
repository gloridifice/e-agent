use yummy_gpui::kit::*;

use super::Spans;

const MUTED: u32 = 0xa09aa5;

const STRING: u32 = 0xbbca9f;
const KEY: u32 = 0xa6c9d8;
const NUMBER: u32 = 0xc4b1f1;
const EXEC: u32 = 0xffcea8;
const FLAG: u32 = 0xe6b6d2;

pub(super) fn color(value: u32) -> HighlightStyle {
    HighlightStyle {
        color: Some(rgb(value).into()),
        ..Default::default()
    }
}

pub(super) fn path(text: &str) -> Spans {
    let mut spans = Vec::new();
    let mut start = 0;
    for (i, _) in text.match_indices(['/', '\\']) {
        if start < i {
            spans.push((start..i, color(KEY)));
        }
        spans.push((i..i + 1, color(MUTED)));
        start = i + 1;
    }
    if start < text.len() {
        spans.push((start..text.len(), color(EXEC)));
    }
    spans
}

pub(super) fn json(text: &str) -> Spans {
    use e_frontend::json::{Role::*, tokens};
    tokens(text)
        .into_iter()
        .filter_map(|(range, role)| {
            Some((
                range,
                color(match role {
                    Structure => MUTED,
                    Key => KEY,
                    Number => NUMBER,
                    String => STRING,
                    Null => FLAG,
                    Boolean => 0xffa783,
                    Space | Other => return None,
                }),
            ))
        })
        .collect()
}
pub(super) fn command(text: &str) -> Spans {
    use e_frontend::command::{Role::*, tokens};
    let mut offset = 0;
    tokens(text)
        .into_iter()
        .filter_map(|token| {
            let start = offset;
            offset += token.text.len();
            let tone = match token.role {
                Executable => EXEC,
                Flag => FLAG,
                Operator => MUTED,
                Argument if token.text.starts_with(['\'', '"', '`']) => STRING,
                Argument if token.text.contains(['/', '\\']) => KEY,
                Argument if token.text.starts_with(|c: char| c.is_ascii_digit()) => NUMBER,
                _ => return None,
            };
            Some((start..offset, color(tone)))
        })
        .collect()
}
