use crate::port::Suggestion;
use std::ops::Range;

#[derive(PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Command,
    Skill,
    Path,
}

#[derive(PartialEq, Eq, Debug)]
pub(super) struct Query {
    pub kind: Kind,
    pub needle: String,
    pub range: Range<usize>,
    pub cursor: usize,
}

impl Query {
    pub fn parse(text: &str, cursor: usize) -> Option<Self> {
        let prefix = text.get(..cursor)?;
        if let Some(command) = prefix.strip_prefix('/') {
            let skill = command.strip_prefix("skill").and_then(|tail| {
                if tail.is_empty() {
                    Some("")
                } else {
                    tail.strip_prefix([':', ' '])
                }
            });
            let needle = skill.unwrap_or(command);
            if !needle.contains(char::is_whitespace) {
                return Some(Self {
                    kind: if skill.is_some() {
                        Kind::Skill
                    } else {
                        Kind::Command
                    },
                    needle: needle.to_lowercase(),
                    range: 0..cursor,
                    cursor,
                });
            }
        }
        let start = prefix
            .rmatch_indices('@')
            .find(|(i, _)| *i == 0 || prefix[..*i].ends_with(char::is_whitespace))?
            .0;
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

    pub fn commands(&self, catalog: Vec<Suggestion>) -> Vec<Suggestion> {
        let mut items: Vec<_> = catalog
            .into_iter()
            .filter_map(|row| {
                if self.kind == Kind::Skill && !row.skill {
                    return None;
                }
                let name = row
                    .value
                    .strip_prefix("/skill:")
                    .unwrap_or_else(|| row.value.trim_start_matches('/'));
                let score = rank(&name.to_lowercase(), &self.needle).or_else(|| {
                    if !row.skill {
                        None
                    } else if self.kind == Kind::Command && "skill".starts_with(&self.needle) {
                        Some(4)
                    } else {
                        row.description
                            .to_lowercase()
                            .contains(&self.needle)
                            .then_some(5)
                    }
                })?;
                Some((score, row))
            })
            .collect();
        items.sort_by_key(|(score, row)| (*score, row.skill));
        items.into_iter().map(|(_, row)| row).collect()
    }

    pub fn replacement(&self, row: &Suggestion, text: &str) -> Replacement {
        let path = self.kind == Kind::Path;
        let directory = path && row.value.ends_with('/');
        let mut value = if path && row.value.contains(char::is_whitespace) {
            format!("@\"{}\"", row.value)
        } else if path {
            format!("@{}", row.value)
        } else {
            row.value.clone()
        };
        let label = if row.skill {
            Some(row.value.trim_start_matches("/skill:").to_owned())
        } else if path && !directory {
            Some(format!("@{}", row.value))
        } else {
            None
        };
        let cursor = if directory {
            self.range.start + value.len() - usize::from(value.ends_with('"'))
        } else {
            let separator = text[self.range.end..]
                .chars()
                .next()
                .filter(|ch| ch.is_whitespace());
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

pub(super) struct Replacement {
    pub value: String,
    pub label: Option<String>,
    pub cursor: usize,
}

pub(super) fn rank(name: &str, needle: &str) -> Option<u8> {
    if name == needle {
        return Some(0);
    }
    if name.starts_with(needle) {
        return Some(1);
    }
    if name.contains(needle) {
        return Some(2);
    }
    let mut chars = name.chars();
    needle.chars().all(|c| chars.any(|x| x == c)).then_some(3)
}
