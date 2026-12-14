use std::{
    ops::Range,
    path::Path,
    sync::{LazyLock, OnceLock},
};
use syntect::{
    easy::HighlightLines,
    highlighting::{Color, StyleModifier, Theme, ThemeItem},
    parsing::{SyntaxReference, SyntaxSet},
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
    SYNTAXES.get_or_init(|| SyntaxSet::load_defaults_newlines())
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
            (!token.is_empty())
                .then(|| {
                    set.find_syntax_by_token(token).or_else(|| {
                        (token == "typescript")
                            .then(|| set.find_syntax_by_token("js"))
                            .flatten()
                    })
                })
                .flatten()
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
        "ts" => "typescript",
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
const RULES:&[(Role,&str)]=&[
(Comment,"comment"),(Keyword,"keyword, storage, entity.name.tag"),
(Type,"entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, support.type, storage.type - storage.type.function"),
(Function,"entity.name.function, support.function, variable.function, entity.name.function.preprocessor"),
(String,"string, markup.inserted"),(Constant,"constant, variable.language"),
(Attribute,"entity.other.attribute-name, meta.annotation, storage.type.annotation, variable.annotation, support.constant"),
(Escape,"constant.character.escape, punctuation.section.interpolation, meta.interpolation"),(Invalid,"invalid, markup.deleted")];
// Syntect resolves selector precedence. Its red channel carries a rule index, not paint.
static ROLES: LazyLock<Theme> = LazyLock::new(|| Theme {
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

pub type Runs = Vec<(Range<usize>, Role)>;
#[derive(Debug)]
pub enum Fallback {
    Unknown,
    Limit,
    Parse,
}

/// Each range is local to the corresponding logical line, excluding its line break.
pub fn highlight(lines: &[&str], hint: SyntaxHint<'_>) -> Result<Vec<Runs>, Fallback> {
    if exceeds_limits(lines) {
        return Err(Fallback::Limit);
    }
    let set = syntaxes();
    let syntax = resolve_syntax(set, hint).ok_or(Fallback::Unknown)?;
    let mut parser = HighlightLines::new(syntax, &ROLES);
    lines
        .iter()
        .map(|line| {
            let input = format!("{line}\n");
            let mut offset = 0;
            let mut runs = vec![];
            for (style, part) in parser
                .highlight_line(&input, set)
                .map_err(|_| Fallback::Parse)?
            {
                let start = offset;
                offset = (offset + part.len()).min(line.len());
                if start < offset {
                    let role = style
                        .foreground
                        .r
                        .checked_sub(1)
                        .map_or(Text, |i| RULES[i as usize].0);
                    runs.push((start..offset, role));
                }
            }
            Ok(runs)
        })
        .collect()
}
