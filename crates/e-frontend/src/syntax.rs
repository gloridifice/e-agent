use std::{
    ops::Range,
    path::Path,
    sync::{LazyLock, OnceLock},
};
use syntect::{
    highlighting::{
        Color, HighlightState, Highlighter, RangedHighlightIterator, StyleModifier, Theme,
        ThemeItem,
    },
    parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet},
};
/// Match the existing bounded deferred Preview budget.
pub const MAX_HIGHLIGHT_BYTES: usize = 256 * 1024;
/// Match the existing bounded deferred Preview row budget.
pub const MAX_HIGHLIGHT_LINES: usize = 2_000;
/// Avoid pathological regex work on one contiguous source line.
pub const MAX_HIGHLIGHT_LINE_BYTES: usize = 8 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyntaxHint<'a> {
    Token(&'a str),
    Path(&'a str),
}

static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();

fn syntaxes() -> &'static SyntaxSet {
    SYNTAXES.get_or_init(SyntaxSet::load_defaults_newlines)
}

/// Initialize embedded syntax assets before the interactive frame loop. The
/// composition root may overlap this pure CPU work with bridge connection.
pub fn warm_up() {
    let _ = syntaxes();
}

pub fn exceeds_limits(lines: &[&str]) -> bool {
    lines.len() > MAX_HIGHLIGHT_LINES
        || lines
            .iter()
            .any(|line| line.len() > MAX_HIGHLIGHT_LINE_BYTES)
        || lines
            .iter()
            .try_fold(0usize, |total, line| total.checked_add(line.len() + 1))
            .is_none_or(|total| total > MAX_HIGHLIGHT_BYTES)
}

fn resolve_syntax<'a>(set: &'a SyntaxSet, hint: SyntaxHint<'_>) -> Option<&'a SyntaxReference> {
    match hint {
        SyntaxHint::Token(token) => {
            let token = normalize_token(token);
            if token.is_empty() {
                return None;
            }
            set.find_syntax_by_token(token)
        }
        SyntaxHint::Path(path) => Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .and_then(|extension| {
                set.find_syntax_by_extension(extension)
                    .or_else(|| resolve_syntax(set, SyntaxHint::Token(extension)))
            }),
    }
}

pub fn normalize_token(token: &str) -> &str {
    let token = token
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_matches(['{', '}', '.'])
        .split([',', ';'])
        .next()
        .unwrap_or_default();
    match token.to_ascii_lowercase().as_str() {
        "c++" => "cpp",
        "c#" | "csharp" => "cs",
        "zsh" | "console" | "shell" | "bash" => "sh",
        "jsx" | "mjs" | "tsx" | "js" => "javascript",
        "ts" | "typescript" => "typescript",
        "py" => "python",
        "rb" => "ruby",
        "rs" => "rust",
        "plain" | "plaintext" | "text" | "none" => "txt",
        _ => token,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Text,
    Comment,
    Keyword,
    Type,
    Function,
    String,
    Constant,
    Attribute,
    Escape,
    Invalid,
}
use Role::*;

const RULES: &[(Role, &str)] = &[
    (Comment, "comment"),
    (Keyword, "keyword, storage, entity.name.tag"),
    (Type, "entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, \
            support.type, storage.type - storage.type.function"),
    (Function, "entity.name.function, support.function, variable.function, entity.name.function.preprocessor"),
    (String, "string, markup.inserted"),
    (Constant, "constant, variable.language"),
    (Attribute, "entity.other.attribute-name, meta.annotation, storage.type.annotation, \
                 variable.annotation, support.constant"),
    (Escape, "constant.character.escape, punctuation.section.interpolation, meta.interpolation"),
    (Invalid, "invalid, markup.deleted"),
];

// Syntect resolves selector precedence. Its red channel carries a rule index, not paint.
static ROLE_THEME: LazyLock<Theme> = LazyLock::new(|| Theme {
    scopes: RULES
        .iter()
        .enumerate()
        .map(|(index, (_, selector))| ThemeItem {
            scope: selector.parse().expect("static syntax selector"),
            style: StyleModifier {
                foreground: Some(Color {
                    r: index as u8 + 1,
                    ..Color::BLACK
                }),
                ..Default::default()
            },
        })
        .collect(),
    ..Default::default()
});

static ROLES: LazyLock<Highlighter<'static>> = LazyLock::new(|| Highlighter::new(&ROLE_THEME));

pub type Runs = Vec<(Range<usize>, Role)>;
#[derive(Debug)]
pub enum Fallback {
    Unknown,
    Limit,
    Parse,
}

/// Exact grammar identity after resolving file extensions, tokens and aliases.
#[derive(Clone, Copy)]
pub struct Grammar(&'static SyntaxReference);

impl PartialEq for Grammar {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}
impl Eq for Grammar {}

impl Grammar {
    pub fn resolve(hint: SyntaxHint<'_>) -> Result<Self, Fallback> {
        resolve_syntax(syntaxes(), hint)
            .map(Self)
            .ok_or(Fallback::Unknown)
    }

    pub fn start(self) -> HighlightCursor {
        HighlightCursor {
            parse: ParseState::new(self.0),
            highlight: HighlightState::new(&ROLES, ScopeStack::new()),
            lines: 0,
            bytes: 0,
        }
    }
}

/// A checkpoint at a logical line boundary. Resume only after the same source
/// prefix; the caller owns any retained source and semantic runs.
#[derive(Clone)]
pub struct HighlightCursor {
    parse: ParseState,
    highlight: HighlightState,
    lines: usize,
    bytes: usize,
}

impl HighlightCursor {
    /// Append logical lines without line breaks. Ranges exclude the synthetic
    /// newline passed to the grammar. An error discards the cursor.
    pub fn advance(mut self, lines: &[&str]) -> Result<(Self, Vec<Runs>), Fallback> {
        if lines.len() > MAX_HIGHLIGHT_LINES - self.lines {
            return Err(Fallback::Limit);
        }
        self.lines += lines.len();
        let mut input = std::string::String::new();
        let mut rows = Vec::with_capacity(lines.len());
        for line in lines {
            if line.len() > MAX_HIGHLIGHT_LINE_BYTES
                || line.len() + 1 > MAX_HIGHLIGHT_BYTES - self.bytes
            {
                return Err(Fallback::Limit);
            }
            self.bytes += line.len() + 1;
            input.clear();
            input.push_str(line);
            input.push('\n');
            let ops = self
                .parse
                .parse_line(&input, syntaxes())
                .map_err(|_| Fallback::Parse)?;
            let runs = RangedHighlightIterator::new(&mut self.highlight, &ops, &input, &ROLES)
                .filter_map(|(style, _, mut range)| {
                    range.end = range.end.min(line.len());
                    if range.start >= range.end {
                        return None;
                    }
                    let role = style
                        .foreground
                        .r
                        .checked_sub(1)
                        .map_or(Text, |index| RULES[index as usize].0);
                    Some((range, role))
                })
                .collect();
            rows.push(runs);
        }
        Ok((self, rows))
    }
}

/// Each range is local to the corresponding logical line, excluding its line break.
pub fn highlight(lines: &[&str], hint: SyntaxHint<'_>) -> Result<Vec<Runs>, Fallback> {
    if exceeds_limits(lines) {
        return Err(Fallback::Limit);
    }
    Grammar::resolve(hint)?
        .start()
        .advance(lines)
        .map(|(_, rows)| rows)
}
