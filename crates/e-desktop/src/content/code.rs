use std::{
    ops::Range,
    sync::{Arc, LazyLock},
};

use yummy_gpui::kit::{
    base::text::CodeBlock,
    component::{h_flex, v_flex},
    prelude::FluentBuilder,
    *,
};

use super::{MONO, MUTED, tool_group};

pub(super) const MAX_BYTES: usize = 64 * 1024;
const MAX_ROWS: usize = 512;
const ADDED: u32 = 0xaed2a2;
const REMOVED: u32 = 0xef949b;

pub(super) type Spans = Vec<(Range<usize>, HighlightStyle)>;
type Highlighter = Arc<dyn Fn(&CodeBlock) -> Spans + Send + Sync>;

pub(super) fn fences() -> Highlighter {
    // TextView retains fence highlights by callback identity.
    static HIGHLIGHT: LazyLock<Highlighter> = LazyLock::new(|| {
        Arc::new(|block| {
            let code = block.code();
            if code.len() > MAX_BYTES
                || matches!(block.lang().as_deref(), Some("text" | "plain" | "txt"))
            {
                return vec![];
            }
            highlight(&code)
        })
    });
    HIGHLIGHT.clone()
}

pub(super) fn highlight(code: &str) -> Spans {
    zone!("Content.CodeHighlight");
    let mut spans = Vec::new();
    let mut chars = code.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        let color = match ch {
            '/' if code[start..].starts_with("//") => {
                while chars.next_if(|(_, c)| *c != '\n').is_some() {}
                0x938b99
            }
            '\'' if chars.peek().is_some_and(|(_, c)| c.is_ascii_alphabetic())
                && code.as_bytes().get(start + 2) != Some(&b'\'') =>
            {
                0xc4b1f1
            }
            '"' | '\'' | '`' => {
                while let Some((_, c)) = chars.next() {
                    if c == '\\' {
                        chars.next();
                    } else if c == ch || c == '\n' {
                        break;
                    }
                }
                0xbbca9f
            }
            c if c.is_ascii_alphanumeric() || c == '_' => {
                while chars
                    .next_if(|(_, c)| c.is_ascii_alphanumeric() || *c == '_')
                    .is_some()
                {}
                let end = chars.peek().map_or(code.len(), |(i, _)| *i);
                match &code[start..end] {
                    "fn" | "pub" | "use" | "super" | "let" | "mut" | "match" | "mod" | "impl"
                    | "enum" | "struct" | "const" | "type" | "trait" | "async" | "await" | "if"
                    | "else" | "return" | "for" | "while" | "in" | "import" | "from" | "def"
                    | "function" | "class" | "new" | "var" | "export" => 0xffa783,
                    "true" | "false" | "null" => 0xc4b1f1,
                    "str" | "bool" | "usize" | "u32" | "i32" => 0xffcea8,
                    _ if c.is_ascii_digit() => 0xc4b1f1,
                    _ if c.is_ascii_uppercase() => 0xffcea8,
                    _ if code[end..].starts_with(['(', '!']) => 0xe6b6d2,
                    _ => continue,
                }
            }
            _ => continue,
        };
        let end = chars.peek().map_or(code.len(), |(i, _)| *i);
        spans.push((
            start..end,
            HighlightStyle {
                color: Some(rgb(color).into()),
                ..Default::default()
            },
        ));
    }
    spans
}

struct Line {
    number: Option<SharedString>,
    sign: &'static str,
    body: SharedString,
    spans: Spans,
}

impl Line {
    fn render(&self, numbered: bool, diff: bool) -> Div {
        let (bg, fg) = match self.sign {
            "+" => (0x91c48618, ADDED),
            "−" => (0xe06b7519, REMOVED),
            _ => (0, MUTED),
        };
        h_flex()
            .items_start()
            .min_h(px(24.))
            .min_w_0()
            .flex_none()
            .bg(rgba(bg))
            .pr(px(14.))
            .hover(|s| s.bg(rgba(0xffffff0b)))
            .when(numbered, |row| {
                row.child(
                    div()
                        .flex_none()
                        .w(px(40.))
                        .text_right()
                        .text_size(px(12.))
                        .text_color(rgb(fg))
                        .children(self.number.clone()),
                )
            })
            .when(diff, |row| {
                row.child(
                    div()
                        .flex_none()
                        .w(px(24.))
                        .text_center()
                        .text_color(rgb(fg))
                        .child(self.sign),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .when(!diff, |s| s.pl(px(16.)))
                    .child(
                        StyledText::new(self.body.clone())
                            .with_highlights(self.spans.iter().cloned()),
                    ),
            )
    }
}

struct Listing {
    label: String,
    body: String,
    numbered: bool,
    diff: bool,
    lines: Vec<Line>,
    clipped: bool,
}

fn hunk_start(header: &str) -> Option<(usize, usize)> {
    let mut fields = header.strip_prefix("@@ ")?.split_whitespace();
    let mut start = |sign| {
        fields
            .next()?
            .strip_prefix(sign)?
            .split(',')
            .next()?
            .parse()
            .ok()
    };
    Some((start('-')?, start('+')?))
}

impl Listing {
    fn new(label: &str, body: &str) -> Self {
        let file = tool_group(label) == "file"
            || (!label.contains(char::is_whitespace)
                && [".rs", ".toml", ".json", ".ts", ".js", ".py"]
                    .iter()
                    .any(|ext| label.ends_with(ext)));
        let patch = body.starts_with("diff --git ")
            || body.starts_with("@@ ")
            || (body.starts_with("--- ")
                && body.lines().nth(1).is_some_and(|s| s.starts_with("+++ ")));
        let diff = patch
            || (file
                && body
                    .lines()
                    .all(|s| s.is_empty() || s.starts_with(['+', '-', ' ']))
                && body.lines().any(|s| s.starts_with(['+', '-'])));
        let numbered = diff || file;
        let rows: Vec<_> = body.lines().take(MAX_ROWS + 1).collect();
        let first_hunk = rows.iter().position(|line| hunk_start(line).is_some());
        let single_file = !body.contains("\ndiff --git ");
        let mut lines = vec![];
        let (mut old, mut new) = (1usize, 1usize);
        let mut in_hunk = !patch;
        let clipped = rows.len() > MAX_ROWS;
        for (i, &raw) in rows.iter().take(MAX_ROWS).enumerate() {
            let mut metadata = false;
            if patch {
                if raw.starts_with("diff --git ") {
                    in_hunk = false;
                }
                // The live service can supply old/new fragments with paths but no @@ coordinates.
                if first_hunk.is_none()
                    && raw.starts_with("--- ")
                    && rows.get(i + 1).is_some_and(|s| s.starts_with("+++ "))
                {
                    in_hunk = false;
                }
                metadata = !in_hunk || raw.starts_with("@@ ") || raw.starts_with('\\');
                if let Some(start) = hunk_start(raw) {
                    (old, new) = start;
                    in_hunk = true;
                } else if first_hunk.is_none() && !in_hunk && raw.starts_with("+++ ") {
                    (old, new) = (1, 1);
                    in_hunk = true;
                }
                if single_file && first_hunk.is_some_and(|first| i <= first && first + 1 < MAX_ROWS)
                {
                    continue;
                }
            }
            let (sign, number, value) = match raw.as_bytes().first() {
                _ if metadata => ("", None, raw),
                Some(b'-') if diff => ("−", Some(old), &raw[1..]),
                Some(b'+') if diff => ("+", Some(new), &raw[1..]),
                _ => (
                    "",
                    Some(new),
                    if diff {
                        raw.strip_prefix(' ').unwrap_or(raw)
                    } else {
                        raw
                    },
                ),
            };
            if number.is_some() {
                old = old.saturating_add(usize::from(sign != "+"));
                new = new.saturating_add(usize::from(sign != "−"));
            }
            let value = value.replace('\t', "    ");
            lines.push(Line {
                number: number.map(|n| n.to_string().into()),
                sign,
                spans: if numbered { highlight(&value) } else { vec![] },
                body: value.into(),
            });
        }
        Self {
            label: label.to_owned(),
            body: body.to_owned(),
            numbered,
            diff,
            lines,
            clipped,
        }
    }

    fn visible(&self, source: bool) -> impl Iterator<Item = &Line> {
        self.lines.iter().filter(move |line| {
            !source || !self.diff || (line.sign != "−" && line.number.is_some())
        })
    }
}

pub(super) fn tool(
    key: u64,
    label: &str,
    detail: &str,
    source: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let label = &label[..label.floor_char_boundary(512)];
    let body = &detail[..detail.floor_char_boundary(MAX_BYTES)];
    let state = window.use_keyed_state(("preview-listing", key), cx, |_, _| {
        Listing::new(label, body)
    });
    if state.read(cx).label != label || state.read(cx).body != body {
        state.update(cx, |listing, _| *listing = Listing::new(label, body));
    }
    let listing = state.read(cx);
    let diff = listing.diff && !source;
    v_flex()
        .w_full()
        .min_w_0()
        .flex_none()
        .py(px(12.))
        .font_family(MONO)
        .text_size(px(13.))
        .line_height(px(24.))
        .text_color(rgb(0xd1d1e0))
        .children(
            listing
                .visible(source)
                .map(|line| line.render(listing.numbered, diff)),
        )
        .when(listing.clipped || body.len() < detail.len(), |s| {
            s.child(
                div()
                    .p(px(16.))
                    .text_color(rgb(MUTED))
                    .child("预览已截断，复制可获取完整原文"),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::Listing;

    #[test]
    fn patch_source_keeps_context_and_new_side_coordinates_across_hunks() {
        let listing = Listing::new(
            "编辑 foo.rs",
            "--- a/foo.rs\n+++ b/foo.rs\n@@ -3,2 +3 @@\n-旧\n 保留\n@@ -10 +9,2 @@\n 原文\n+新增",
        );
        let source: Vec<_> = listing
            .visible(true)
            .map(|line| (line.number.as_deref(), line.body.as_str()))
            .collect();
        assert_eq!(
            source,
            [
                (Some("3"), "保留"),
                (Some("9"), "原文"),
                (Some("10"), "新增")
            ]
        );
        assert!(listing.visible(false).any(|line| line.body == "旧"));
    }

    #[test]
    fn patch_without_hunk_coordinates_still_has_a_source_view() {
        let listing = Listing::new("edit", "--- a\n+++ a\n-old\n+one\n--- b\n+++ b\n+two\n");
        let source: Vec<_> = listing
            .visible(true)
            .map(|line| line.body.as_str())
            .collect();
        assert_eq!(source, ["one", "two"]);
    }
}
