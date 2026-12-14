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

// Tokenize the supplied prefix, including an unfinished key, escape or exponent.
pub(super) fn json(text: &str) -> Spans {
    let mut chars = text.char_indices().peekable();
    let mut containers = Vec::new();
    let mut key = false;
    let mut spans = Vec::new();
    while let Some((start, ch)) = chars.next() {
        let tone = match ch {
            '{' | '[' => {
                containers.push(ch);
                key = ch == '{';
                MUTED
            }
            '}' | ']' => {
                containers.pop();
                MUTED
            }
            ',' => {
                key = containers.last() == Some(&'{');
                MUTED
            }
            ':' => {
                key = false;
                MUTED
            }
            '"' => {
                while let Some((_, c)) = chars.next() {
                    match c {
                        '\\' => {
                            chars.next();
                        }
                        '"' => break,
                        _ => {}
                    }
                }
                if key { KEY } else { STRING }
            }
            '0'..='9' | '-' => {
                while chars
                    .next_if(|(_, c)| {
                        c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-')
                    })
                    .is_some()
                {}
                NUMBER
            }
            't' | 'f' | 'n' => {
                while chars.next_if(|(_, c)| c.is_ascii_alphabetic()).is_some() {}
                if ch == 'n' { FLAG } else { 0xffa783 }
            }
            _ => continue,
        };
        let end = chars.peek().map_or(text.len(), |(i, _)| *i);
        spans.push((start..end, color(tone)));
    }
    spans
}

pub(super) fn command(text: &str) -> Spans {
    let mut spans = Vec::new();
    let mut chars = text.char_indices().peekable();
    let mut executable = true;
    while let Some(&(start, ch)) = chars.peek() {
        if ch.is_whitespace() {
            executable |= ch == '\n';
            chars.next();
            continue;
        }
        if matches!(ch, '|' | '&' | ';' | '<' | '>') {
            executable = !matches!(ch, '<' | '>');
            spans.push((start..start + 1, color(MUTED)));
            chars.next();
            continue;
        }
        let mut quote = None;
        while let Some(&(_, c)) = chars.peek() {
            if quote.is_none() && (c.is_whitespace() || matches!(c, '|' | '&' | ';' | '<' | '>')) {
                break;
            }
            chars.next();
            if c == '\\' && quote != Some('\'') {
                chars.next();
            } else if quote == Some(c) {
                quote = None;
            } else if quote.is_none() && matches!(c, '\'' | '"' | '`') {
                quote = Some(c);
            }
        }
        let end = chars.peek().map_or(text.len(), |(i, _)| *i);
        let word = &text[start..end];
        let assignment = executable
            && word.split_once('=').is_some_and(|(k, _)| {
                !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            });
        let tone = if assignment {
            KEY
        } else if executable {
            EXEC
        } else if ch == '-' {
            FLAG
        } else if matches!(ch, '\'' | '"' | '`') {
            STRING
        } else if word.contains(['/', '\\']) {
            KEY
        } else if ch.is_ascii_digit() {
            NUMBER
        } else {
            executable = false;
            continue;
        };
        spans.push((start..end, color(tone)));
        executable = assignment;
    }
    spans
}
