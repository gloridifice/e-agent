use std::ops::Range;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Structure,
    Space,
    Key,
    Number,
    String,
    Null,
    Boolean,
    Other,
}
use Role::*;
// Tokenize the supplied prefix, including an unfinished key, escape or exponent.
pub fn tokens(text: &str) -> Vec<(Range<usize>, Role)> {
    let mut chars = text.char_indices().peekable();
    let mut containers = Vec::new();
    let mut key = false;
    let mut spans = Vec::new();
    while let Some((start, ch)) = chars.next() {
        let tone = match ch {
            '{' | '[' => {
                containers.push(ch);
                key = ch == '{';
                Structure
            }
            '}' | ']' => {
                containers.pop();
                Structure
            }
            ',' => {
                key = containers.last() == Some(&'{');
                Structure
            }
            ':' => {
                key = false;
                Structure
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
                if key {
                    Key
                } else {
                    String
                }
            }
            '0'..='9' | '-' => {
                while chars
                    .next_if(|(_, c)| {
                        c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-')
                    })
                    .is_some()
                {}
                Number
            }
            't' | 'f' | 'n' => {
                while chars.next_if(|(_, c)| c.is_ascii_alphabetic()).is_some() {}
                if ch == 'n' {
                    Null
                } else {
                    Boolean
                }
            }
            c if c.is_ascii_whitespace() => Space,
            _ => Other,
        };
        let end = chars.peek().map_or(text.len(), |(i, _)| *i);
        spans.push((start..end, tone));
    }
    spans
}
