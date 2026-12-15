use std::sync::{
    atomic::{AtomicBool, Ordering},
    LazyLock,
};

use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};
#[cfg(test)]
use unicode_width::UnicodeWidthStr;

use crate::{
    syntax::{self, SyntaxHint},
    theme::Theme,
};

const ELLIPSIS: &str = "\u{2026}";
const ELLIPSIS_MARGIN: usize = 2;
const LINE_NUM_WIDTH: usize = 4;
const GUTTER: &str = "\u{258c}";
const PARALLEL_HIGHLIGHT_ROWS: usize = 128;
static CAN_PARALLELIZE: LazyLock<bool> =
    LazyLock::new(|| std::thread::available_parallelism().is_ok_and(|cpus| cpus.get() > 1));
static HIGHLIGHT_HELPER_BUSY: AtomicBool = AtomicBool::new(false);

struct HighlightHelper;

impl HighlightHelper {
    fn try_acquire() -> Option<Self> {
        HIGHLIGHT_HELPER_BUSY
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for HighlightHelper {
    fn drop(&mut self) {
        HIGHLIGHT_HELPER_BUSY.store(false, Ordering::Release);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    Added,
    Removed,
    Context,
}

fn palette(theme: &Theme, kind: DiffKind) -> (Color, Option<Color>) {
    match kind {
        DiffKind::Added => (theme.diff.added_accent.fg, theme.diff.added.bg),
        DiffKind::Removed => (theme.diff.removed_accent.fg, theme.diff.removed.bg),
        DiffKind::Context => (theme.diff.context_accent.fg, None),
    }
}

fn prefix_spans(
    base: Style,
    accent: Color,
    separator: Color,
    number: &str,
) -> (Vec<Span<'static>>, usize) {
    let spans = vec![
        Span::styled(GUTTER, base.fg(accent)),
        Span::styled(" ", base.fg(accent)),
        Span::styled(number.to_owned(), base.fg(accent)),
        Span::styled(" ", base),
        Span::styled("\u{2502}", base.fg(separator)),
        Span::styled(" ", base),
    ];
    let width = spans.iter().map(Span::width).sum();
    (spans, width)
}

/// Render one diff row with a project-owned gutter and syntax-styled body.
/// Body foregrounds/modifiers survive; the row kind owns its background.
pub fn styled_line(
    theme: &Theme,
    kind: DiffKind,
    line_num: Option<usize>,
    content: Vec<Span<'static>>,
    width: usize,
) -> Line<'static> {
    styled_row(theme, kind, line_num, content, Some(width))
}

fn styled_row(
    theme: &Theme,
    kind: DiffKind,
    line_num: Option<usize>,
    content: Vec<Span<'static>>,
    width: Option<usize>,
) -> Line<'static> {
    if width == Some(0) {
        return Line::raw("");
    }
    let (accent, bg) = palette(theme, kind);
    let base = bg.map_or_else(Style::default, |color| Style::default().bg(color));
    let number = line_num.map_or_else(
        || " ".repeat(LINE_NUM_WIDTH),
        |number| format!("{number:>LINE_NUM_WIDTH$}"),
    );
    let (prefix, prefix_width) = prefix_spans(base, accent, theme.diff.separator.fg, &number);
    let content_width = spans_width(&content);
    let width = width.unwrap_or_else(|| prefix_width.saturating_add(content_width));
    if width < prefix_width {
        let raw = prefix
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        return Line::from(Span::styled(truncate_text(&raw, width), base.fg(accent)));
    }

    let room = width - prefix_width;
    let mut body = if room == 0 {
        Vec::new()
    } else if content_width > room {
        let margin = ELLIPSIS_MARGIN.min(room - 1);
        let keep = room - 1 - margin;
        let mut clipped = truncate_spans(content, keep);
        let ellipsis_style = clipped
            .last()
            .map_or_else(|| theme.diff.text.style(), |span| span.style);
        clipped.push(Span::styled(ELLIPSIS, ellipsis_style));
        clipped.push(Span::styled(" ".repeat(margin), ellipsis_style));
        clipped
    } else {
        content
    };

    for span in &mut body {
        if let Some(bg) = bg {
            span.style = span.style.bg(bg);
        }
    }

    if let Some(bg) = bg {
        let used = if content_width <= room {
            content_width
        } else {
            spans_width(&body)
        };
        if used < room {
            body.push(Span::styled(
                " ".repeat(room - used),
                Style::default().bg(bg),
            ));
        }
    }
    let mut spans = prefix;
    spans.extend(body);
    Line::from(spans)
}

/// Plain-body convenience retained for metadata, fallback, and focused tests.
pub fn line(
    theme: &Theme,
    kind: DiffKind,
    line_num: Option<usize>,
    content: &str,
    width: usize,
) -> Line<'static> {
    styled_line(
        theme,
        kind,
        line_num,
        vec![Span::styled(content.to_owned(), theme.diff.text.style())],
        width,
    )
}

fn spans_width(spans: &[Span<'static>]) -> usize {
    spans.iter().map(Span::width).sum()
}

fn truncate_text(text: &str, width: usize) -> String {
    crate::wrap::clip_text(text, width)
}

fn truncate_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    crate::wrap::clip_line(Line::from(spans), width).spans
}

#[derive(Debug)]
enum ClassifiedBlock {
    Meta(String),
    Hunk(ClassifiedHunk),
}

#[derive(Debug)]
struct ClassifiedHunk {
    header: Option<String>,
    path: Option<String>,
    rows: Vec<ClassifiedRow>,
}

#[derive(Debug)]
enum ClassifiedRow {
    Body {
        kind: DiffKind,
        old_line: Option<usize>,
        new_line: Option<usize>,
        content: String,
    },
    Meta(String),
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize)> {
    let rest = line.strip_prefix("@@")?.trim();
    let mut parts = rest.split_whitespace();
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    Some((
        old.split(',').next()?.parse().ok()?,
        new.split(',').next()?.parse().ok()?,
    ))
}

fn diff_header_path(line: &str) -> Option<String> {
    let raw = if let Some(path) = line.strip_prefix("+++ ") {
        path.split('\t').next().unwrap_or(path)
    } else if let Some(rest) = line.strip_prefix("diff --git ") {
        rest.split_whitespace().last()?
    } else {
        return None;
    };
    let raw = raw.trim_matches('"');
    if raw == "/dev/null" {
        None
    } else {
        Some(raw.strip_prefix("b/").unwrap_or(raw).to_owned())
    }
}

fn is_file_meta(line: &str) -> bool {
    line.starts_with("diff --git ")
        || line.starts_with("index ")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
        || line.starts_with("new file mode")
        || line.starts_with("deleted file mode")
        || line.starts_with("old mode")
        || line.starts_with("new mode")
        || line.starts_with("similarity index")
        || line.starts_with("rename from")
        || line.starts_with("rename to")
}

fn flush_hunk(blocks: &mut Vec<ClassifiedBlock>, hunk: &mut Option<ClassifiedHunk>) {
    if let Some(hunk) = hunk.take() {
        blocks.push(ClassifiedBlock::Hunk(hunk));
    }
}

fn classify(source: &str, fallback_path: Option<&str>) -> Vec<ClassifiedBlock> {
    let mut blocks = Vec::new();
    let mut current_path = fallback_path.map(str::to_owned);
    let mut hunk: Option<ClassifiedHunk> = None;
    let mut old_line = 1usize;
    let mut new_line = 1usize;

    for raw in source.lines() {
        if let Some((old_start, new_start)) = parse_hunk_header(raw) {
            flush_hunk(&mut blocks, &mut hunk);
            old_line = old_start;
            new_line = new_start;
            hunk = Some(ClassifiedHunk {
                header: Some(raw.to_owned()),
                path: current_path.clone(),
                rows: Vec::new(),
            });
            continue;
        }

        if is_file_meta(raw) {
            flush_hunk(&mut blocks, &mut hunk);
            blocks.push(ClassifiedBlock::Meta(raw.to_owned()));
            if let Some(path) = diff_header_path(raw) {
                current_path = Some(path);
            }
            continue;
        }

        let body = match raw.as_bytes().first().copied() {
            Some(b'+') => Some((DiffKind::Added, &raw[1..])),
            Some(b'-') => Some((DiffKind::Removed, &raw[1..])),
            Some(b' ') => Some((DiffKind::Context, &raw[1..])),
            _ => None,
        };
        if let Some((kind, content)) = body {
            let hunk = hunk.get_or_insert_with(|| ClassifiedHunk {
                header: None,
                path: current_path.clone(),
                rows: Vec::new(),
            });
            let (old, new) = match kind {
                DiffKind::Added => {
                    let current = new_line;
                    new_line = new_line.saturating_add(1);
                    (None, Some(current))
                }
                DiffKind::Removed => {
                    let current = old_line;
                    old_line = old_line.saturating_add(1);
                    (Some(current), None)
                }
                DiffKind::Context => {
                    let old = old_line;
                    let new = new_line;
                    old_line = old_line.saturating_add(1);
                    new_line = new_line.saturating_add(1);
                    (Some(old), Some(new))
                }
            };
            hunk.rows.push(ClassifiedRow::Body {
                kind,
                old_line: old,
                new_line: new,
                content: content.to_owned(),
            });
        } else if raw.starts_with('\\') {
            if let Some(hunk) = &mut hunk {
                hunk.rows.push(ClassifiedRow::Meta(raw.to_owned()));
            } else {
                blocks.push(ClassifiedBlock::Meta(raw.to_owned()));
            }
        } else {
            flush_hunk(&mut blocks, &mut hunk);
            blocks.push(ClassifiedBlock::Meta(raw.to_owned()));
        }
    }
    flush_hunk(&mut blocks, &mut hunk);
    blocks
}

fn syntax_hint(path: Option<&str>) -> SyntaxHint<'_> {
    path.map_or(SyntaxHint::Token(""), SyntaxHint::Path)
}

fn highlight_hunk(
    old_source: &[&str],
    new_source: &[&str],
    hint: SyntaxHint<'_>,
    theme: &Theme,
) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
    let old = || syntax::highlight_lines(old_source, hint, &theme.code);
    let new = || syntax::highlight_lines(new_source, hint, &theme.code);
    if old_source.len().min(new_source.len()) >= PARALLEL_HIGHLIGHT_ROWS
        && *CAN_PARALLELIZE
        && !e_frontend::syntax::exceeds_limits(old_source)
        && !e_frontend::syntax::exceeds_limits(new_source)
        && e_frontend::syntax::Grammar::resolve(hint).is_ok()
    {
        if let Some(_helper) = HighlightHelper::try_acquire() {
            let result = std::thread::scope(|scope| {
                let worker = std::thread::Builder::new().spawn_scoped(scope, old).ok()?;
                let new = new();
                let old = worker
                    .join()
                    .unwrap_or_else(|_| syntax::plain_lines(old_source, theme.code.text));
                Some((old, new))
            });
            if let Some(rows) = result {
                return rows;
            }
        }
    }
    (old(), new())
}

fn render_hunk(hunk: ClassifiedHunk, theme: &Theme, width: Option<usize>) -> Vec<Line<'static>> {
    let mut old_source = Vec::new();
    let mut new_source = Vec::new();
    let mut has_removals = false;
    for row in &hunk.rows {
        if let ClassifiedRow::Body { kind, content, .. } = row {
            if *kind != DiffKind::Added {
                old_source.push(content.as_str());
            }
            if *kind != DiffKind::Removed {
                new_source.push(content.as_str());
            }
            has_removals |= *kind == DiffKind::Removed;
        }
    }
    if !has_removals {
        old_source.clear();
    }
    let (old, new) = highlight_hunk(
        &old_source,
        &new_source,
        syntax_hint(hunk.path.as_deref()),
        theme,
    );
    let mut old = old.into_iter();
    let mut new = new.into_iter();
    let mut lines = Vec::new();
    if let Some(header) = hunk.header {
        lines.push(styled_row(
            theme,
            DiffKind::Context,
            None,
            vec![Span::styled(header, theme.code.meta.style())],
            width,
        ));
    }
    for row in hunk.rows {
        match row {
            ClassifiedRow::Meta(meta) => lines.push(styled_row(
                theme,
                DiffKind::Context,
                None,
                vec![Span::styled(meta, theme.code.meta.style())],
                width,
            )),
            ClassifiedRow::Body {
                kind,
                old_line,
                new_line,
                ..
            } => {
                let (body, number) = match kind {
                    DiffKind::Removed => (old.next(), old_line),
                    DiffKind::Added => (new.next(), new_line),
                    DiffKind::Context => {
                        old.next();
                        (new.next(), new_line)
                    }
                };
                lines.push(styled_row(
                    theme,
                    kind,
                    number,
                    body.expect("highlighted diff row").spans,
                    width,
                ));
            }
        }
    }
    lines
}

/// Classify and render supplied unified diff text. Classification adds
/// presentation metadata only; it never computes changes or reads a file.
pub fn unified(
    source: &str,
    fallback_path: Option<&str>,
    theme: &Theme,
    width: usize,
) -> Vec<Line<'static>> {
    unified_lines(source, fallback_path, theme, Some(width))
}

pub(crate) fn unified_lines(
    source: &str,
    fallback_path: Option<&str>,
    theme: &Theme,
    width: Option<usize>,
) -> Vec<Line<'static>> {
    classify(source, fallback_path)
        .into_iter()
        .flat_map(|block| match block {
            ClassifiedBlock::Meta(meta) => vec![styled_row(
                theme,
                DiffKind::Context,
                None,
                vec![Span::styled(meta, theme.code.meta.style())],
                width,
            )],
            ClassifiedBlock::Hunk(hunk) => render_hunk(hunk, theme, width),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn concat(line: &Line<'static>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn renders_gutter_line_number_separator_and_content() {
        let theme = Theme::ferra();
        let line = line(&theme, DiffKind::Added, Some(3), "fn added()", 40);
        assert_eq!(
            concat(&line).trim_end(),
            "\u{258c}    3 \u{2502} fn added()"
        );
        assert_eq!(line.spans[0].style.fg, Some(theme.diff.added_accent.fg));
        assert_eq!(line.spans[4].style.fg, Some(theme.diff.separator.fg));
    }

    #[test]
    fn context_rows_have_no_background_or_padding() {
        let theme = Theme::ferra();
        let context = line(&theme, DiffKind::Context, Some(4), "}", 30);
        assert_eq!(concat(&context), "\u{258c}    4 \u{2502} }");
        assert!(context.spans.iter().all(|span| span.style.bg.is_none()));
    }

    #[test]
    fn overflow_preserves_span_style_and_grapheme_boundaries() {
        let theme = Theme::ferra();
        let body = vec![
            Span::styled("fn ", theme.code.keyword.style()),
            Span::styled("👩‍💻界界界界界", theme.code.string.style()),
        ];
        let line = styled_line(&theme, DiffKind::Removed, Some(9), body, 18);
        let text = concat(&line);
        assert_eq!(text.width(), 18);
        assert!(text.contains("…  "));
        assert!(!text.contains('�'));
        assert_eq!(line.spans.last().unwrap().style.bg, theme.diff.removed.bg);
    }

    #[test]
    fn unified_counts_lines_and_highlights_old_and_new_streams() {
        let theme = Theme::ferra();
        let mut source = String::from(
            "@@ -3,131 +3,131 @@\n fn before() {}\n-/* old comment\n+// new line comment\n",
        );
        source.push_str(&" fn context() {}\n".repeat(128));
        source.push_str("-fn old() {} */\n+fn new() {}\n");
        let lines = unified(&source, Some("src/main.rs"), &theme, 48);
        assert_eq!(lines.len(), 134);
        assert_eq!(
            concat(&lines[0]),
            "\u{258c}      \u{2502} @@ -3,131 +3,131 @@"
        );
        assert_eq!(concat(&lines[1]), "\u{258c}    3 \u{2502} fn before() {}");
        assert_eq!(
            concat(&lines[132]).trim_end(),
            "\u{258c}  133 \u{2502} fn old() {} */"
        );
        assert_eq!(
            concat(&lines[133]).trim_end(),
            "\u{258c}  133 \u{2502} fn new() {}"
        );
        assert_eq!(lines[132].spans[6].style.fg, Some(theme.code.comment.fg));
        for row in [&lines[131], &lines[133]] {
            assert_eq!(row.spans[6].content, "fn");
            assert_eq!(row.spans[6].style.fg, Some(theme.code.keyword.fg));
        }
    }

    #[test]
    fn unified_retains_multifile_and_no_newline_metadata() {
        let theme = Theme::ferra();
        let source = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-fn old() {}\n+fn new() {}\n\\ No newline at end of file\ndiff --git a/b.py b/b.py\n--- a/b.py\n+++ b/b.py\n@@ -1 +1 @@\n-def old(): pass\n+def new(): pass";
        let lines = unified(source, None, &theme, 60);
        let text = lines.iter().map(concat).collect::<Vec<_>>().join("\n");
        for retained in [
            "diff --git a/a.rs b/a.rs",
            "fn old",
            "No newline",
            "b/b.py",
            "def new",
        ] {
            assert!(text.contains(retained), "retains {retained:?}: {text}");
        }
    }
}
