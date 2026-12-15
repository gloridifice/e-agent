//! Fenced code, diff, syntax highlighting, and Mermaid block presentation.

use std::{collections::BTreeMap, ops::Range};

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Parser, Tag, TagEnd};
use ratatui::{
    style::Style,
    text::{Line, Span},
};

use crate::{
    i18n::tr_args,
    render::{MarkdownContext, RenderLine, RenderOptions},
    syntax::{self, SyntaxHint, SyntaxRequests},
    theme::Theme,
    ui::component::diff,
    wrap::{LayoutLine, NON_COPYABLE_MODIFIER},
};

const CODE_INSET: &str = "  ";

fn closes_fence(opening: &str, closing: &str) -> bool {
    let Some(marker) = opening.chars().next().filter(|c| matches!(c, '`' | '~')) else {
        return false;
    };
    let fence_len = opening.chars().take_while(|&c| c == marker).count();
    let tail = closing.trim_start_matches(marker);
    fence_len >= 3
        && closing.len() - tail.len() >= fence_len
        && tail.trim_end_matches([' ', '\t']).is_empty()
}

fn fenced_content<'a>(raw_lines: &'a [&'a str]) -> (&'a [&'a str], usize, bool) {
    let Some((opening, body)) = raw_lines.split_first() else {
        return (&[], 0, false);
    };
    let closed = body.last().is_some_and(|line| {
        let closing = line.trim_start_matches(' ');
        line.len() - closing.len() <= 3 && closes_fence(opening.trim_start(), closing)
    });
    (&body[..body.len() - usize::from(closed)], 1, closed)
}

pub(super) struct NestedFence<'a> {
    language: CowStr<'a>,
    body: String,
    last_text_end: usize,
}

impl<'a> NestedFence<'a> {
    pub(super) fn new(language: CowStr<'a>, start: usize) -> Self {
        Self {
            language,
            body: String::new(),
            last_text_end: start,
        }
    }

    pub(super) fn push(&mut self, text: &str, end: usize) {
        self.body.push_str(text);
        self.last_text_end = end;
    }

    pub(super) fn highlight(
        self,
        raw: &str,
        range: Range<usize>,
        theme: &Theme,
        syntax: Option<&SyntaxRequests>,
    ) -> Vec<Line<'static>> {
        let mut tail = raw[self.last_text_end.min(range.end)..range.end].trim_start();
        while let Some(rest) = tail.strip_prefix('>') {
            tail = rest.trim_start();
        }
        let closed = self.last_text_end > range.start && closes_fence(&raw[range], tail);
        let rows = self.body.lines().collect::<Vec<_>>();
        syntax::highlight_fence(
            &rows,
            &self.language,
            &theme.code,
            syntax.filter(|_| closed),
        )
    }
}

pub(super) fn quoted_code_rows(
    raw: &str,
    theme: &Theme,
    syntax: Option<&SyntaxRequests>,
) -> BTreeMap<usize, Line<'static>> {
    if !raw.contains("```") && !raw.contains("~~~") {
        return BTreeMap::new();
    }
    let mut rows = BTreeMap::new();
    let mut fence = None;
    let newlines: Vec<_> = raw.match_indices('\n').map(|(offset, _)| offset).collect();
    for (event, range) in Parser::new(raw).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(language))) => {
                fence = Some(NestedFence::new(language, range.start));
            }
            Event::Text(text) if fence.is_some() => {
                fence.as_mut().unwrap().push(&text, range.end);
            }
            Event::End(TagEnd::CodeBlock) if fence.is_some() => {
                let body_row = 1 + newlines.partition_point(|&offset| offset < range.start);
                let lines = fence.take().unwrap().highlight(raw, range, theme, syntax);
                rows.extend((body_row..).zip(lines));
            }
            _ => {}
        }
    }
    rows
}

// Mermaid blocks remain atomic; copy always yields the original fence.
pub(super) fn render_mermaid_block(
    raw: &str,
    unit: u64,
    theme: &Theme,
    options: &RenderOptions,
    out: &mut Vec<RenderLine>,
) {
    let raw_lines: Vec<&str> = raw.lines().collect();
    let (content, _, _) = fenced_content(&raw_lines);
    let source = content.join("\n");
    let dim = theme.code.meta.style();
    let source_lines = source.lines().count();
    // Glow-style header: `  mermaid · N lines` on the filled block.
    out.push(RenderLine {
        line: Line::from(vec![
            Span::styled("  ", dim),
            Span::styled("mermaid", dim),
            Span::styled(
                tr_args(
                    options.language,
                    if source_lines == 1 {
                        "markdown.block_line"
                    } else {
                        "markdown.block_lines"
                    },
                    &[("count", source_lines.to_string())],
                ),
                dim,
            ),
        ]),
        unit,
        raw_line: Some(0),
        atomic: true,
        fill: true,
        code_body: false,
        copy: None,
        graphic: None,
    });

    match crate::mermaid::render(&source, 0) {
        Ok(diagram) => {
            for line in &diagram {
                let spans: Vec<Span<'static>> = line
                    .spans
                    .iter()
                    .map(|s| {
                        let style = match s.class {
                            crate::mermaid::MermaidClass::Border => {
                                theme.markdown.mermaid_border.style()
                            }
                            crate::mermaid::MermaidClass::Node => {
                                theme.markdown.mermaid_node.style()
                            }
                            crate::mermaid::MermaidClass::Edge => {
                                theme.markdown.mermaid_edge.style()
                            }
                            crate::mermaid::MermaidClass::EdgeLabel => {
                                theme.markdown.mermaid_edge_label.style()
                            }
                            crate::mermaid::MermaidClass::Title => {
                                theme.markdown.mermaid_title.style()
                            }
                        };
                        Span::styled(s.text.clone(), style)
                    })
                    .collect();
                let mut base = vec![Span::styled("  ", dim)];
                base.extend(spans);
                let line = Line::from(base);
                // Box art must not reach the outer prose wrapper over-width.
                let line = match options.content_width {
                    Some(width) => crate::wrap::ellipsize_line(line, width),
                    None => line,
                };
                out.push(RenderLine {
                    line,
                    unit,
                    raw_line: None,
                    atomic: true,
                    fill: true,
                    code_body: false,
                    copy: None,
                    graphic: None,
                });
            }
        }
        Err(error) => {
            // Fall back to the fenced source (D9).
            out.push(RenderLine {
                line: Line::from(vec![
                    Span::styled("  ", dim),
                    Span::styled(
                        tr_args(
                            options.language,
                            "markdown.mermaid_error",
                            &[("error", error.to_string())],
                        ),
                        theme.code.meta.style(),
                    ),
                ]),
                unit,
                raw_line: None,
                atomic: true,
                fill: true,
                code_body: false,
                copy: None,
                graphic: None,
            });
            for (i, line) in content.iter().enumerate() {
                out.push(RenderLine {
                    line: Line::from(vec![
                        Span::styled("  ", dim),
                        Span::styled((*line).to_string(), theme.code.text.style()),
                    ]),
                    unit,
                    raw_line: Some(i + 1),
                    atomic: true,
                    fill: true,
                    code_body: false,
                    copy: None,
                    graphic: None,
                });
            }
        }
    }
    block_bottom_pad(unit, theme, out);
}

pub(super) fn render_diff_block(
    raw: &str,
    unit: u64,
    theme: &Theme,
    options: &RenderOptions,
    out: &mut Vec<RenderLine>,
) {
    let mut source = String::new();
    for event in Parser::new(raw) {
        if let Event::Text(text) = event {
            source.push_str(&text);
        }
    }
    block_header(
        Some("diff"),
        source.lines().count(),
        unit,
        theme,
        options,
        out,
    );
    out.extend(
        diff::unified_lines(&source, None, theme, options.content_width)
            .into_iter()
            .map(|line| RenderLine {
                line,
                unit,
                raw_line: None,
                atomic: true,
                fill: false,
                code_body: false,
                copy: None,
                graphic: None,
            }),
    );
    block_bottom_pad(unit, theme, out);
}

// ---------------------------------------------------------------------------
// Code block
// ---------------------------------------------------------------------------

pub(super) fn render_code_block(
    raw: &str,
    lang: Option<&str>,
    fenced: bool,
    unit: u64,
    theme: &Theme,
    options: &MarkdownContext<'_>,
    out: &mut Vec<RenderLine>,
) {
    let raw_lines: Vec<&str> = raw.lines().collect();
    let (content, fence_offset, closed) = if fenced {
        fenced_content(&raw_lines)
    } else {
        (raw_lines.as_slice(), 0, false)
    };
    block_header(lang, content.len(), unit, theme, options, out);
    let dim = theme.code.meta.style();
    let language = lang.unwrap_or_default();
    let highlighted = if fenced {
        syntax::highlight_fence(
            content,
            language,
            &theme.code,
            options.syntax.filter(|_| closed),
        )
    } else {
        syntax::highlight_lines(content, SyntaxHint::Token(language), &theme.code)
    };
    for (i, line) in highlighted.into_iter().enumerate() {
        let mut spans = vec![Span::styled(CODE_INSET, dim)];
        spans.extend(line.spans);
        out.push(RenderLine {
            line: Line::from(spans),
            unit,
            raw_line: Some(i + fence_offset),
            atomic: true,
            fill: true,
            code_body: true,
            copy: None,
            graphic: None,
        });
    }
    block_bottom_pad(unit, theme, out);
}

pub(super) fn layout_body(mut line: Line<'static>, width: usize) -> Vec<LayoutLine> {
    // Reveal can split or merge the original inset with neighboring spans.
    let mut remaining = CODE_INSET.len();
    line.spans.retain_mut(|span| {
        let count = remaining.min(span.content.len());
        remaining -= count;
        if count == 0 {
            true
        } else if count < span.content.len() {
            span.content = span.content[count..].to_owned().into();
            true
        } else {
            false
        }
    });
    let inset = CODE_INSET.len().min(width.saturating_sub(2) / 2);
    let body_width = width.saturating_sub(2 * inset);
    let mut rows = LayoutLine::from(line).wrap(body_width);
    for row in &mut rows {
        let inset = inset.min(width.saturating_sub(row.line.width()) / 2);
        if inset != 0 {
            row.line.spans.insert(
                0,
                Span::styled(
                    &CODE_INSET[..inset],
                    Style::default().add_modifier(NON_COPYABLE_MODIFIER),
                ),
            );
            row.indent(inset);
        }
    }
    rows
}

fn block_header(
    lang: Option<&str>,
    source_lines: usize,
    unit: u64,
    theme: &Theme,
    options: &RenderOptions,
    out: &mut Vec<RenderLine>,
) {
    let dim = theme.code.meta.style();
    let language_key = if source_lines == 1 {
        "markdown.block_line"
    } else {
        "markdown.block_lines"
    };
    // Glow-style header: `  lang · N lines` — no frame.
    out.push(RenderLine {
        line: Line::from(vec![
            Span::styled("  ", dim),
            Span::styled(
                lang.map_or_else(
                    || crate::i18n::tr(options.language, "markdown.code"),
                    str::to_owned,
                ),
                dim,
            ),
            Span::styled(
                tr_args(
                    options.language,
                    language_key,
                    &[("count", source_lines.to_string())],
                ),
                dim,
            ),
        ]),
        unit,
        raw_line: Some(0),
        atomic: true,
        fill: true,
        code_body: false,
        copy: None,
        graphic: None,
    });
}

/// One row of inner padding below a code block: flagged `fill` so the
/// UI paints it with the block background, and carrying a single backgrounded
/// space so blank-normalization keeps it (a width-0 row would be trimmed as
/// a glamour margin blank at the message end).
fn block_bottom_pad(unit: u64, theme: &Theme, out: &mut Vec<RenderLine>) {
    out.push(RenderLine {
        line: Line::from(Span::styled(" ", theme.markdown.code_block_bg.style())),
        unit,
        raw_line: None,
        atomic: true,
        fill: true,
        code_body: false,
        copy: None,
        graphic: None,
    });
}
