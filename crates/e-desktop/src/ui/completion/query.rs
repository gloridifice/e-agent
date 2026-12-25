use super::{Source, Suggestion, suggestion::SKILL_PREFIX};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Command,
    Skill,
    Compact,
    Model,
    Path,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Query {
    pub kind: Kind,
    pub needle: String,
    pub range: Range<usize>,
    pub cursor: usize,
}

impl Query {
    pub fn parse(text: &str, cursor: usize) -> Option<Self> {
        let prefix = text.get(..cursor)?;
        let trimmed = prefix.trim_start();
        if let Some(command) = trimmed.strip_prefix('/') {
            let start = cursor - trimmed.len();
            let skill = command.strip_prefix("skill").and_then(|tail| {
                if tail.is_empty() {
                    Some("")
                } else {
                    tail.strip_prefix([':', ' '])
                        .map(|s| s.trim_start_matches(' '))
                }
            });
            let needle = skill.unwrap_or(command);
            if !needle.contains(char::is_whitespace) && !needle.contains('/') {
                return Some(Self {
                    kind: if skill.is_some() {
                        Kind::Skill
                    } else {
                        Kind::Command
                    },
                    needle: needle.to_lowercase(),
                    range: start..cursor,
                    cursor,
                });
            }
            if let Some(args) = command.strip_prefix("compact ") {
                let args = args.trim_start_matches(' ');
                let model = args
                    .strip_prefix("set-model ")
                    .map(|s| s.trim_start_matches(' '));
                let word = model.unwrap_or(args);
                let needle = word.to_lowercase();
                if !word.contains(char::is_whitespace)
                    && (model.is_some()
                        || (!needle.is_empty()
                            && ["set-model", "unset-model"]
                                .iter()
                                .any(|s| s.starts_with(&needle))))
                {
                    return Some(Self {
                        kind: if model.is_some() {
                            Kind::Model
                        } else {
                            Kind::Compact
                        },
                        needle,
                        range: cursor - word.len()..cursor,
                        cursor,
                    });
                }
            }
        }
        let at_boundary = |i| prefix[..i].chars().next_back().is_none_or(mention_boundary);
        let quoted = prefix.rfind("@\"").filter(|&i| {
            at_boundary(i)
                && !prefix[i + 2..]
                    .trim_end_matches('"')
                    .contains(['"', '\n', '\r'])
        });
        let start = quoted.or_else(|| {
            prefix
                .rmatch_indices('@')
                .map(|(i, _)| i)
                .find(|&i| at_boundary(i))
        })?;
        let token = &prefix[start + 1..];
        let rest = &text[cursor..];
        let (needle, end) = if let Some(body) = token.strip_prefix('"') {
            if let Some(closed) = body.strip_suffix('"') {
                (closed, cursor)
            } else {
                (body, cursor + usize::from(rest.starts_with('"')))
            }
        } else {
            if token.contains(char::is_whitespace) {
                return None;
            }
            (token, cursor)
        };
        if needle.contains(['"', '\n', '\r']) {
            return None;
        }
        Some(Self {
            kind: Kind::Path,
            needle: needle.replace('\\', "/"),
            range: start..end,
            cursor,
        })
    }

    pub fn replacement(&self, row: &Suggestion, text: &str) -> Replacement {
        let path = self.kind == Kind::Path;
        let mut value =
            if path && (row.value.contains(char::is_whitespace) || row.value.contains('@')) {
                format!("@\"{}\"", row.value)
            } else if path {
                format!("@{}", row.value)
            } else {
                row.value.clone()
            };
        let label = match row.source {
            Source::Skill => Some(row.name().to_owned()),
            Source::File => Some(format!("@{}", row.name())),
            _ => None,
        };
        let cursor = if row.source == Source::Folder || row.value == SKILL_PREFIX {
            self.range.start + value.len() - usize::from(value.ends_with('"'))
        } else {
            // Pi splits extension names from their arguments at a literal space.
            let separator = text[self.range.end..]
                .chars()
                .next()
                .filter(|&ch| ch == ' ' || (row.source != Source::Extension && ch.is_whitespace()));
            if separator.is_none() {
                value.push(' ');
            }
            self.range.start + value.len() + separator.map_or(0, char::len_utf8)
        };
        Replacement {
            value,
            label,
            cursor,
        }
    }
}

fn mention_boundary(c: char) -> bool {
    c.is_whitespace()
        || matches!(c, '、' | '。' | '，' | '：' | '！' | '？' | '；' | '（' | '【' | '《'
            | '“' | '‘' | '(' | '[' | '{' | ',' | ':' | ';'
            | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'
            | '\u{20000}'..='\u{2fa1f}' | '\u{30000}'..='\u{323af}')
}

pub(super) struct Replacement {
    pub value: String,
    pub label: Option<String>,
    pub cursor: usize,
}
