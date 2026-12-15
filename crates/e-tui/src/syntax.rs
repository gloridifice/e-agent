//! Embedded, theme-semantic syntax highlighting for code presentation.
//!
//! This module owns no layout and performs no filesystem I/O. It converts
//! bounded code into Ratatui spans; Markdown and diff renderers retain
//! ownership of backgrounds, gutters, provenance, wrapping, and clipping.

use crate::theme::{CodeTheme, ThemeStyle};
#[cfg(feature = "gpu-syntax")]
use e_frontend::syntax::normalize_token;
use e_frontend::syntax::{
    exceeds_limits, highlight, Fallback, Grammar, HighlightCursor, Role::*, Runs,
};
pub use e_frontend::syntax::{
    warm_up, SyntaxHint, MAX_HIGHLIGHT_BYTES, MAX_HIGHLIGHT_LINES, MAX_HIGHLIGHT_LINE_BYTES,
};
use ratatui::text::{Line, Span};
#[cfg(feature = "gpu-syntax")]
use std::path::Path;
use std::{
    cell::RefCell,
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
#[cfg(feature = "gpu-syntax")]
mod gpu;

#[derive(Clone, Debug)]
pub(crate) struct PendingHighlight(Arc<AtomicBool>);

impl PendingHighlight {
    pub(crate) fn completed(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[derive(Default)]
pub(crate) struct SyntaxRequests(RefCell<Vec<PendingHighlight>>);

impl SyntaxRequests {
    pub(crate) fn into_pending(self) -> Vec<PendingHighlight> {
        self.0.into_inner()
    }
}

pub fn start_gpu_worker() {
    #[cfg(feature = "gpu-syntax")]
    gpu::start();
}

pub async fn gpu_highlights_changed() {
    #[cfg(feature = "gpu-syntax")]
    gpu::changed().await;
    #[cfg(not(feature = "gpu-syntax"))]
    std::future::pending::<()>().await;
}

/// Highlight complete logical lines. Unknown syntaxes, engine failures, and
/// bounded-limit breaches return one semantic plain-code line per input row.
pub fn highlight_lines(
    lines: &[&str],
    hint: SyntaxHint<'_>,
    code: &CodeTheme,
) -> Vec<Line<'static>> {
    highlight_code(lines, hint, code, None)
}

pub(crate) fn highlight_code(
    lines: &[&str],
    hint: SyntaxHint<'_>,
    code: &CodeTheme,
    requests: Option<&SyntaxRequests>,
) -> Vec<Line<'static>> {
    highlight_impl(lines, hint, code, requests, false)
}

pub(crate) fn highlight_fence(
    lines: &[&str],
    language: &str,
    code: &CodeTheme,
    requests: Option<&SyntaxRequests>,
) -> Vec<Line<'static>> {
    highlight_impl(lines, SyntaxHint::Token(language), code, requests, true)
}

fn highlight_impl(
    lines: &[&str],
    hint: SyntaxHint<'_>,
    code: &CodeTheme,
    requests: Option<&SyntaxRequests>,
    fence: bool,
) -> Vec<Line<'static>> {
    let fallback = || plain_lines(lines, code.text);
    let _zone = crate::tracy_zone!("syntax highlight");
    let highlighted = if fence && lines.len() > 1 {
        highlight_growing_fence(lines, hint, code)
    } else {
        highlight(lines, hint).map(|rows| {
            rows.iter()
                .zip(lines)
                .map(|(runs, line)| styled_runs(line, runs, code))
                .collect()
        })
    };
    match highlighted {
        Ok(rows) => return rows,
        Err(Fallback::Unknown) => {}
        Err(_) => return fallback(),
    }
    #[cfg(feature = "gpu-syntax")]
    if let Some(requests) = requests {
        if !literal_or_special(hint) && lines.iter().any(|line| !line.trim().is_empty()) {
            let source = lines.join("\n");
            // The GPU allocates per source part, not per rendered row.
            if source.len() <= 64 * 1024 {
                if let Some(tokens) = gpu::lookup(&source, &mut requests.0.borrow_mut()) {
                    return color_gpu_lines(lines, &tokens, code);
                }
            }
        }
    }
    #[cfg(not(feature = "gpu-syntax"))]
    let _ = requests;
    fallback()
}

fn styled_runs(line: &str, runs: &Runs, code: &CodeTheme) -> Line<'static> {
    Line::from(
        runs.iter()
            .map(|(range, role)| {
                let style = match role {
                    Text => code.text,
                    Comment => code.comment,
                    Keyword => code.keyword,
                    Type => code.r#type,
                    Function => code.function,
                    String => code.string,
                    Constant => code.constant,
                    Attribute => code.attribute,
                    Escape => code.escape,
                    Invalid => code.invalid,
                };
                Span::styled(line[range.clone()].to_owned(), style.style())
            })
            .collect::<Vec<_>>(),
    )
}

struct FencePrefix {
    grammar: Grammar,
    cursor: HighlightCursor,
    rows: Vec<(Box<str>, Runs)>,
}

// A few interleaved fences can grow on the render thread. Each entry is
// bounded by the grammar input limits and holds no theme or layout state.
const FENCE_CACHE_ENTRIES: usize = 4;
thread_local! {
    static FENCE_CACHE: RefCell<VecDeque<FencePrefix>> = const { RefCell::new(VecDeque::new()) };
}

fn highlight_growing_fence(
    lines: &[&str],
    hint: SyntaxHint<'_>,
    code: &CodeTheme,
) -> Result<Vec<Line<'static>>, Fallback> {
    if exceeds_limits(lines) {
        return Err(Fallback::Limit);
    }
    let grammar = Grammar::resolve(hint)?;
    // The last line can still change in place without invalidating the prefix.
    let (tail, prefix) = lines.split_last().expect("nonempty fence");
    let cached = FENCE_CACHE.with_borrow_mut(|cache| {
        let best = cache
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                entry.grammar == grammar
                    && prefix.get(..entry.rows.len()).is_some_and(|source| {
                        entry
                            .rows
                            .iter()
                            .map(|(line, _)| line.as_ref())
                            .eq(source.iter().copied())
                    })
            })
            .max_by_key(|(_, entry)| entry.rows.len())
            .map(|(index, _)| index);
        best.and_then(|index| cache.remove(index))
    });
    let FencePrefix {
        cursor, mut rows, ..
    } = cached.unwrap_or_else(|| FencePrefix {
        grammar,
        cursor: grammar.start(),
        rows: Vec::new(),
    });
    let suffix = &prefix[rows.len()..];
    let (cursor, added) = cursor.advance(suffix)?;
    rows.extend(
        suffix
            .iter()
            .zip(added)
            .map(|(&line, runs)| (line.into(), runs)),
    );
    let (_, last) = cursor.clone().advance(std::slice::from_ref(tail))?;
    let mut rendered = Vec::with_capacity(lines.len());
    rendered.extend(
        rows.iter()
            .map(|(line, runs)| styled_runs(line, runs, code)),
    );
    rendered.push(styled_runs(tail, &last[0], code));
    FENCE_CACHE.with_borrow_mut(|cache| {
        if cache.len() == FENCE_CACHE_ENTRIES {
            cache.pop_front();
        }
        cache.push_back(FencePrefix {
            grammar,
            cursor,
            rows,
        });
    });
    Ok(rendered)
}

#[cfg(feature = "gpu-syntax")]
fn literal_or_special(hint: SyntaxHint<'_>) -> bool {
    match hint {
        SyntaxHint::Token(token) => matches!(
            normalize_token(token).to_ascii_lowercase().as_str(),
            "txt" | "plain" | "diff" | "patch" | "mermaid"
        ),
        SyntaxHint::Path(path) => Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("txt")),
    }
}

#[cfg(feature = "gpu-syntax")]
fn color_gpu_lines(
    lines: &[&str],
    tokens: &[gpu_lexer_ratatui::TokenSpan],
    code: &CodeTheme,
) -> Vec<Line<'static>> {
    use gpu_lexer_ratatui::SyntaxClass;
    use unicode_segmentation::UnicodeSegmentation;

    let mut base = 0;
    let mut tokens = tokens.iter().peekable();
    lines
        .iter()
        .map(|&line| {
            let mut spans: Vec<Span<'static>> = Vec::new();
            for (offset, grapheme) in line.grapheme_indices(true) {
                let offset = base + offset;
                while tokens.peek().is_some_and(|token| token.range.end <= offset) {
                    tokens.next();
                }
                let class = tokens
                    .peek()
                    .map_or(SyntaxClass::Plain, |token| token.class);
                let style = match class {
                    SyntaxClass::Plain | SyntaxClass::Operator => code.text,
                    SyntaxClass::Comment => code.comment,
                    SyntaxClass::Keyword => code.keyword,
                    SyntaxClass::Type => code.r#type,
                    SyntaxClass::Function => code.function,
                    SyntaxClass::String => code.string,
                    SyntaxClass::Number | SyntaxClass::Constant => code.constant,
                }
                .style();
                if let Some(span) = spans.last_mut().filter(|span| span.style == style) {
                    span.content.to_mut().push_str(grapheme);
                } else {
                    spans.push(Span::styled(grapheme.to_owned(), style));
                }
            }
            base += line.len() + 1;
            Line::from(spans)
        })
        .collect()
}

/// Convenience for a complete source string. This follows `str::lines`, which
/// is also the line contract used by the existing code and diff renderers.
pub fn highlight_source(
    source: &str,
    hint: SyntaxHint<'_>,
    code: &CodeTheme,
) -> Vec<Line<'static>> {
    let lines = source.lines().collect::<Vec<_>>();
    highlight_lines(&lines, hint, code)
}

pub(crate) fn plain_lines(lines: &[&str], style: ThemeStyle) -> Vec<Line<'static>> {
    lines
        .iter()
        .map(|line| Line::from(Span::styled((*line).to_owned(), style.style())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span_for<'a>(lines: &'a [Line<'static>], text: &str) -> &'a Span<'static> {
        lines
            .iter()
            .flat_map(|line| &line.spans)
            .find(|span| span.content.contains(text))
            .expect("highlighted span exists")
    }

    #[test]
    fn aliases_and_paths_resolve_without_io() {
        let theme = crate::theme::Theme::ferra();
        let js = highlight_lines(
            &["if (answer) console.log(answer);"],
            SyntaxHint::Token("js title=demo"),
            &theme.code,
        );
        let rust = highlight_lines(
            &["pub struct Demo;"],
            SyntaxHint::Path("src/demo.rs"),
            &theme.code,
        );
        assert_eq!(span_for(&js, "if").style.fg, Some(theme.code.keyword.fg));
        assert_eq!(span_for(&rust, "Demo").style.fg, Some(theme.code.r#type.fg));
    }

    #[test]
    fn unknown_and_oversized_inputs_fall_back_to_code_text_role() {
        let theme = crate::theme::Theme::ferra();
        let unknown = highlight_lines(
            &["mystery token"],
            SyntaxHint::Token("not-a-language"),
            &theme.code,
        );
        assert_eq!(unknown[0].spans[0].style, theme.code.text.style());

        let long = "x".repeat(MAX_HIGHLIGHT_LINE_BYTES + 1);
        let limited = highlight_lines(&[long.as_str()], SyntaxHint::Token("rust"), &theme.code);
        assert_eq!(limited[0].spans[0].style, theme.code.text.style());
    }
}
