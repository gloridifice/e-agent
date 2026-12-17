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

use super::{fence, file_tool, mono, mono_font, tool_parts};
use crate::port::{Section, ToolDetail};

mod terminal;
mod tokens;

const FONT: f32 = 13.;
const LEADING: f32 = FONT * 1.25;

pub(super) const MAX_BYTES: usize = 64 * 1024;
const MAX_ROWS: usize = 512;

pub(super) type Spans = Vec<(Range<usize>, HighlightStyle)>;
type Highlighter = Arc<dyn Fn(&CodeBlock) -> Spans + Send + Sync>;

// Cached spans are shared across presets. Adjust their ink only when painting.
pub(super) fn styled(
    spans: &Spans,
    light: bool,
) -> impl Iterator<Item = (Range<usize>, HighlightStyle)> + '_ {
    spans.iter().cloned().map(move |(range, mut style)| {
        if light && let Some(color) = &mut style.color {
            color.l = color.l.min(0.34);
        }
        (range, style)
    })
}

pub(super) fn fences(light: bool) -> Highlighter {
    // TextView retains fence highlights by callback identity.
    static HIGHLIGHT: LazyLock<[Highlighter; 2]> = LazyLock::new(|| {
        [false, true].map(|light| {
            Arc::new(move |block: &CodeBlock| {
                let code = block.code();
                if code.len() > MAX_BYTES
                    || matches!(block.lang().as_deref(), Some("text" | "plain" | "txt"))
                {
                    return vec![];
                }
                let spans = fence::highlight(block.lang().as_deref().unwrap_or_default(), &code);
                if light {
                    styled(&spans, true).collect()
                } else {
                    spans
                }
            }) as Highlighter
        })
    });
    HIGHLIGHT[usize::from(light)].clone()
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
    terminal: bool,
    diff: bool,
    number: Option<SharedString>,
    sign: &'static str,
    body: SharedString,
    spans: Spans,
}

impl Line {
    fn render(
        &self,
        index: usize,
        colors: crate::theme::Colors,
        light: bool,
        failed: bool,
        cx: &App,
    ) -> Div {
        let highlights = styled(&self.spans, light && !self.terminal).map(|(range, mut style)| {
            if self.terminal && style.color.is_some() {
                style.color = Some(
                    rgb(if failed {
                        colors.error
                    } else {
                        colors.activity_detail
                    })
                    .into(),
                );
            }
            (range, style)
        });
        let diff = self.diff;
        let numbered = self.number.is_some() || self.diff;
        let (opacity, fg) = match self.sign {
            "+" => (0.095, colors.diff_added),
            "−" => (0.10, colors.diff_removed),
            _ => (0., colors.message_secondary),
        };
        h_flex()
            .items_start()
            .min_h(mono(cx, LEADING))
            .min_w_0()
            .flex_none()
            .bg(rgb(fg).opacity(opacity))
            .pr(px(14.))
            .cursor_text()
            .when(numbered, |row| {
                row.child(
                    div()
                        .flex_none()
                        .w(mono(cx, 40.))
                        .text_right()
                        .text_size(mono(cx, 12.))
                        .text_color(rgb(fg))
                        .children(self.number.clone()),
                )
            })
            .when(diff, |row| {
                row.child(
                    div()
                        .flex_none()
                        .w(mono(cx, 24.))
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
                    .when(self.terminal, |s| {
                        s.text_color(rgb(if failed {
                            colors.error
                        } else {
                            colors.activity
                        }))
                    })
                    .child(
                        base::SelectableText::new(("line", index), self.body.clone())
                            .document_order(index as u64)
                            .highlights(highlights),
                    ),
            )
    }
}

#[derive(Default)]
pub(super) struct Listing {
    lines: Vec<Line>,
    clipped: bool,
    failed: bool,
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

pub(super) fn heading(label: &str, light: bool) -> StyledText {
    let (text, _) = terminal::display(label, false);
    let text = text[..text.floor_char_boundary(512)]
        .lines()
        .next()
        .unwrap_or_default()
        .trim();
    let (verb, arg) = tool_parts(text);
    let mut spans = Vec::new();
    if !verb.is_empty() {
        spans.push((0..verb.len(), tokens::color(0xe6b6d2)));
    }
    let offset = text.len() - arg.len();
    let args = if file_tool(text) {
        tokens::path(arg)
    } else if matches!(
        verb.to_ascii_lowercase().as_str(),
        "bash" | "sh" | "shell" | "pwsh" | "command" | "powershell" | "运行" | "exec" | "run"
    ) {
        tokens::command(arg)
    } else if arg.starts_with(['{', '[']) {
        tokens::json(arg)
    } else {
        vec![]
    };
    spans.extend(
        args.into_iter()
            .map(|(range, style)| (range.start + offset..range.end + offset, style)),
    );
    StyledText::new(text.to_owned()).with_highlights(styled(&spans, light))
}

fn is_patch(body: &str) -> bool {
    body.starts_with("diff --git ")
        || body.starts_with("@@ ")
        || (body.starts_with("--- ") && body.lines().nth(1).is_some_and(|s| s.starts_with("+++ ")))
}

fn legacy(label: &str, body: &str) -> Section {
    let (verb, arg) = tool_parts(label);
    let path = if arg.is_empty() { verb } else { arg };
    if is_patch(body)
        || (file_tool(label)
            && body
                .lines()
                .all(|s| s.is_empty() || s.starts_with(['+', '-', ' ']))
            && body.lines().any(|s| s.starts_with(['+', '-'])))
    {
        return Section::Diff {
            path: path.into(),
            start: 1,
        };
    }
    if body.contains('\x1b') {
        return Section::Terminal;
    }
    if file_tool(label)
        || (arg.is_empty()
            && [".rs", ".toml", ".json", ".ts", ".js", ".py"]
                .iter()
                .any(|ext| verb.ends_with(ext)))
    {
        return if body == path {
            Section::Path
        } else {
            Section::Source {
                path: path.into(),
                start: 1,
            }
        };
    }
    if body.trim_start().starts_with(['{', '[']) {
        return Section::Json;
    }
    if matches!(
        verb,
        "bash" | "sh" | "shell" | "pwsh" | "command" | "powershell" | "运行"
    ) && arg.is_empty()
    {
        return Section::Command;
    }
    Section::Plain
}

fn source_spans(path: &str, text: &str) -> Spans {
    if text.len() > MAX_BYTES || text.lines().any(|s| s.len() > 8192) {
        return vec![];
    }
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let ext = name.rsplit('.').next().unwrap_or_default();
    if ext.eq_ignore_ascii_case("json") {
        tokens::json(text)
    } else {
        fence::highlight(ext, text)
    }
}

fn distribute<'a>(lines: impl Iterator<Item = &'a mut Line>, spans: Spans) {
    let mut offset = 0;
    let mut spans = spans.into_iter().peekable();
    for line in lines {
        let end = offset + line.body.len();
        while let Some((range, style)) = spans.peek() {
            if range.start >= end {
                break;
            }
            if range.end > offset {
                line.spans.push((
                    range.start.saturating_sub(offset)..range.end.min(end) - offset,
                    *style,
                ));
            }
            if range.end > end {
                break;
            }
            spans.next();
        }
        offset = end + 1;
    }
}

impl Listing {
    pub(super) fn new(label: &str, detail: &ToolDetail) -> Self {
        let mut listing = Self {
            clipped: detail.raw.len() > MAX_BYTES,
            failed: detail.facts.status == e_runtime::shared_session::ToolStatus::Failed,
            ..Self::default()
        };
        let body = &detail.raw[..detail.raw.floor_char_boundary(MAX_BYTES)];
        if detail.sections.is_empty() {
            listing.append(&legacy(label, body), body);
        } else {
            let mut last_path = None;
            for (range, kind) in &detail.sections {
                if range.start >= body.len() || listing.lines.len() >= MAX_ROWS {
                    listing.clipped = true;
                    break;
                }
                let text = &body[range.start..range.end.min(body.len())];
                // A Read can name the same path as primary, item label and reference.
                if matches!(kind, Section::Name | Section::Path) && last_path == Some(text) {
                    continue;
                }
                last_path = matches!(kind, Section::Path).then_some(text);
                listing.append(kind, text);
            }
        }
        listing
    }

    fn append(&mut self, kind: &Section, raw: &str) {
        let terminal = matches!(kind, Section::Terminal);
        let (body, ansi) = terminal::display(raw, terminal);
        let diff = matches!(kind, Section::Diff { .. });
        let numbered = diff || matches!(kind, Section::Source { .. });
        let (path, start) = match kind {
            Section::Diff { path, start } | Section::Source { path, start } => {
                (path.as_str(), *start)
            }
            _ => ("", 1),
        };
        let patch = diff && is_patch(&body);
        let available = MAX_ROWS - self.lines.len();
        let rows: Vec<_> = body.lines().take(available + 1).collect();
        let first_hunk = rows.iter().position(|line| hunk_start(line).is_some());
        let single_file = !body.contains("\ndiff --git ");
        let mut lines = vec![];
        let (mut old, mut new) = (start, start);
        let mut in_hunk = !patch;
        self.clipped |= rows.len() > available;
        for (i, &raw) in rows.iter().take(available).enumerate() {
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
                    (old, new) = (start, start);
                    in_hunk = true;
                }
                if single_file
                    && first_hunk.is_some_and(|first| i <= first && first + 1 < available)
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
            lines.push(Line {
                terminal,
                diff,
                number: number.filter(|_| numbered).map(|n| n.to_string().into()),
                sign,
                spans: vec![],
                body: value.to_owned().into(),
            });
        }
        if diff {
            let path = if path.is_empty() {
                body.lines()
                    .find_map(|s| s.strip_prefix("+++ "))
                    .unwrap_or_default()
            } else {
                path
            };
            for removed in [false, true] {
                let mut side: Vec<_> = lines
                    .iter_mut()
                    .filter(|line| line.number.is_some() && (line.sign == "−") == removed)
                    .collect();
                if side.is_empty() {
                    continue;
                }
                let text = side
                    .iter()
                    .map(|line| line.body.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                distribute(side.drain(..), source_spans(path, &text));
            }
        } else {
            let spans = match kind {
                Section::Json => tokens::json(&body),
                Section::Command => tokens::command(&body),
                Section::Path => tokens::path(&body),
                Section::Name => vec![(0..body.len(), tokens::color(0xe6b6d2))],
                Section::Source { .. } => source_spans(path, &body),
                _ => ansi,
            };
            distribute(lines.iter_mut(), spans);
        }
        self.lines.extend(lines);
    }
}

pub(super) fn masked(listing: Option<&Listing>, cx: &App) -> Div {
    let ink = rgb(crate::theme::colors(cx).text_muted).opacity(0.48);
    let block = |indent: usize, columns: usize| {
        h_flex()
            .h(mono(cx, LEADING))
            .flex_none()
            .pl(mono(cx, indent.min(16) as f32 * FONT * 0.6))
            .child(
                div()
                    .w(mono(cx, columns.min(120) as f32 * FONT * 0.6))
                    .max_w_full()
                    .h(mono(cx, FONT * 0.78))
                    .rounded(px(2.))
                    .bg(ink),
            )
    };
    let body = v_flex().w_full().py(px(12.)).px(px(16.)).flex_none();
    let Some(listing) = listing.filter(|l| !l.lines.is_empty()) else {
        return body.child(block(0, 24));
    };
    body.children(listing.lines.iter().map(|line| {
        let text = line.body.trim_start();
        block(line.body.len() - text.len(), text.chars().count())
    }))
}

pub(super) fn tool(listing: &Listing, cx: &App) -> AnyElement {
    let colors = crate::theme::colors(cx);
    let light = crate::theme::is_light(cx);
    v_flex()
        .w_full()
        .min_w_0()
        .flex_none()
        .py(px(12.))
        .font(mono_font(cx))
        .text_size(mono(cx, FONT))
        .line_height(mono(cx, LEADING))
        .text_color(rgb(colors.message))
        .children(
            listing
                .lines
                .iter()
                .enumerate()
                .map(|(index, line)| line.render(index, colors, light, listing.failed, cx)),
        )
        .when(listing.clipped, |s| {
            s.child(
                div()
                    .p(px(16.))
                    .text_color(rgb(colors.message_secondary))
                    .child(crate::i18n::tr(
                        "预览已截断，复制可获取完整原文",
                        "Preview truncated. Copy to get the full text.",
                    )),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Listing, Section, ToolDetail};

    use e_runtime::{
        agent::{ActivityState, TimelineFact, ToolActivity, ToolCapability, ToolReference},
        tool_data::{LineSelection, ToolPreview, ToolPreviewPrimary},
    };

    #[test]
    fn snapshot_keeps_command_output_separate_and_strips_terminal_actions_only_for_display() {
        let command = "cargo test --lib '中文 | ok' | head";
        let output = "\x1b]52;c;secret\x07\x1b[31m--- red\r\n+++ red\x1b[0m plain\x1b[2J\x1b[";
        let detail = crate::live::snapshot_detail(vec![
            TimelineFact::ToolCall(ToolActivity {
                metadata: None,
                id: "1".into(),
                capability: ToolCapability::Command,
                label: "bash".into(),
                summary: String::new(),
                state: ActivityState::Running,
                reference: Some(ToolReference::Command {
                    command: command.into(),
                }),
                items: vec![],
                preview: None,
            }),
            TimelineFact::ToolResult {
                activity_id: "1".into(),
                state: ActivityState::Success,
                output: output.into(),
                output_truncated: false,
                execution_metrics: None,
                starts_thinking: false,
                mutation_diff: None,
                mutation_hunks: vec![],
            },
        ]);
        let listing = Listing::new("bash", &detail);
        assert_eq!(detail.raw, format!("{command}\n{output}"));
        let rows = &listing.lines;
        assert_eq!(
            rows.iter()
                .map(|line| line.body.as_str())
                .collect::<Vec<_>>(),
            [command, "--- red", "+++ red plain"]
        );
        let spans = &rows[0].spans;
        assert_eq!(spans.first().unwrap().1, spans.last().unwrap().1);
        assert_ne!(spans[0].1, spans[1].1);
        assert_ne!(spans[1].1, spans[2].1);
        assert!(rows[1].number.is_none());
        assert_eq!(rows[1].spans, rows[2].spans);
        assert_eq!(rows[2].spans[0].0, 0..7);
    }

    #[test]
    fn snapshot_read_numbers_only_source_from_the_selected_line() {
        let detail = crate::live::snapshot_detail(vec![
            TimelineFact::ToolCall(ToolActivity {
                metadata: None,
                id: "1".into(),
                capability: ToolCapability::Read,
                label: "read".into(),
                summary: String::new(),
                state: ActivityState::Running,
                reference: Some(ToolReference::Path {
                    path: "src/脚本.py".into(),
                }),
                items: vec![e_runtime::agent::ToolItem {
                    id: "file".into(),
                    label: "src/脚本.py".into(),
                    reference: ToolReference::Path {
                        path: "src/脚本.py".into(),
                    },
                }],
                preview: Some(ToolPreview {
                    name: "read".into(),
                    secondary: None,
                    primary: ToolPreviewPrimary::Location {
                        path: "src/脚本.py".into(),
                        lines: Some(LineSelection {
                            start: 17,
                            end: None,
                        }),
                    },
                }),
            }),
            TimelineFact::ToolResult {
                activity_id: "1".into(),
                state: ActivityState::Success,
                output: "# 中文\npass".into(),
                output_truncated: false,
                execution_metrics: None,
                starts_thinking: false,
                mutation_diff: None,
                mutation_hunks: vec![],
            },
        ]);
        let listing = Listing::new("read", &detail);
        let rows = &listing.lines;
        assert_eq!(
            rows.iter()
                .map(|line| line.number.as_deref())
                .collect::<Vec<_>>(),
            [None, Some("17"), Some("18")]
        );
        assert_ne!(
            rows[0].spans.first().unwrap().1,
            rows[0].spans.last().unwrap().1
        );
        assert!(!rows[1].spans.is_empty());
    }

    #[test]
    fn incomplete_json_preserves_escaped_strings_and_distinguishes_nested_tokens() {
        let raw = r#"{"key":["a\"b",-1.2e+3,true,null],"尾"#;
        let mut detail = ToolDetail::default();
        detail.push(Section::Json, raw);
        let listing = Listing::new("tool", &detail);
        let row = &listing.lines[0];
        assert_eq!(row.body.as_str(), raw);
        let tone = |token: &str| {
            row.spans
                .iter()
                .find(|(range, _)| &raw[range.clone()] == token)
                .unwrap()
                .1
        };
        let tones = ["{", "\"key\"", r#""a\"b""#, "-1.2e+3", "true", "null"].map(tone);
        for (i, style) in tones.iter().enumerate() {
            assert!(!tones[..i].contains(style));
        }
        assert_eq!(tone("\"尾"), tone("\"key\""));
    }

    #[test]
    fn patch_keeps_markers_and_new_side_coordinates_across_hunks() {
        let listing = Listing::new(
            "编辑 foo.rs",
            &ToolDetail::from("--- a/foo.rs\n+++ b/foo.rs\n@@ -3,2 +3 @@\n-旧\n 保留\n@@ -10 +9,2 @@\n 原文\n+新增".to_owned()),
        );
        let rows: Vec<_> = listing
            .lines
            .iter()
            .filter(|line| matches!(line.body.as_str(), "旧" | "保留" | "原文" | "新增"))
            .map(|line| (line.sign, line.number.as_deref(), line.body.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("−", Some("3"), "旧"),
                ("", Some("3"), "保留"),
                ("", Some("9"), "原文"),
                ("+", Some("10"), "新增")
            ]
        );
    }
}
