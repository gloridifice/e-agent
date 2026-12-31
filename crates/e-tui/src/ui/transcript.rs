use super::*;
use crate::wrap::LayoutLine;
use crate::{
    display::ActivityState,
    render::RenderLine,
    reveal::{apply_reveal, RevealSignature},
    ui::component::{card, text, working},
    wrap::stable_wrap_prefix_graphemes,
};
use unicode_segmentation::UnicodeSegmentation;

/// Generic prompt-injection events render as plain text (no card shell),
/// capped at this many width-aware rows with a trailing ellipsis when
/// overflowing. Skill invocations use their own compact identity row.
const MAX_INJECTION_DISPLAY_LINES: usize = 2;
const ACTIVITY_RIGHT_PAD: usize = 1;
const USER_MESSAGE_EDGE_ROWS: usize = 10;

fn activity_indent(row: &ActivityRow) -> usize {
    2 + usize::from(row.depth) * 2
}

/// First-seen-ordered per-file counts over full paths.
/// `foo.rs x2, bar.rs` — the `xN` suffix appears only for repeats.
fn activity_row_parts(
    row: &ActivityRow,
    state: &TuiApp,
    label_override: Option<Vec<Span<'static>>>,
) -> (Line<'static>, Option<Span<'static>>) {
    let theme = state.theme();
    let color = working::activity_color(&theme, row, None);
    let (label_style, detail_style) = match row.kind {
        ActivityKind::General => (theme.activity.label.style(), theme.activity.detail.style()),
        ActivityKind::Tool | ActivityKind::Skill => (
            theme.activity.label.style().fg(theme.activity.detail.fg),
            theme.activity.detail.style().fg(theme.activity.label.fg),
        ),
    };
    let mut spans = vec![
        Span::styled(" ".repeat(activity_indent(row)), detail_style),
        Span::styled(
            working::activity_indicator(state, row),
            Style::default().fg(color),
        ),
        Span::styled(" ", detail_style),
    ];
    if let Some(label) = label_override {
        spans.extend(label);
    } else {
        spans.push(Span::styled(row.label.clone(), label_style));
    }
    if !row.summary.is_empty() {
        spans.push(Span::styled(" ", detail_style));
        if row.kind == ActivityKind::Skill {
            spans.extend(skill_identity_spans("[skill]", &row.summary, state));
        } else {
            spans.push(Span::styled(row.summary.clone(), detail_style));
        }
    }
    for continuation in &row.continuations {
        spans.push(Span::styled(continuation.separator.clone(), detail_style));
        spans.push(Span::styled(continuation.label.clone(), label_style));
        if !continuation.summary.is_empty() {
            spans.push(Span::styled(" ", detail_style));
            spans.push(Span::styled(continuation.summary.clone(), detail_style));
        }
    }
    if row.kind == ActivityKind::Skill {
        return (Line::from(spans), None);
    }
    if row.count > 1 {
        spans.push(Span::styled(
            format!(" x{}", row.count),
            theme.activity.metadata.style(),
        ));
    }

    let mut metadata = String::new();
    if let Some(lines) = row.output_lines {
        let noun = crate::i18n::tr(
            state.config.language,
            if lines == 1 {
                "transcript.line"
            } else {
                "transcript.lines"
            },
        );
        metadata.push_str(&crate::i18n::tr_args(
            state.config.language,
            "transcript.output_lines",
            &[
                ("count", lines.to_string()),
                (
                    "suffix",
                    if row.output_lines_truncated {
                        "+".to_owned()
                    } else {
                        String::new()
                    },
                ),
                ("noun", noun),
            ],
        ));
    }
    if state.config.show_tool_duration {
        let duration_ms = row.duration_ms.or_else(|| {
            row.live_duration_since
                .map(|started| started.elapsed().as_millis() as u64)
        });
        if let Some(duration_ms) = duration_ms {
            metadata.push_str(&format!(
                " · {}",
                e_runtime::format_duration_ms(duration_ms)
            ));
        }
    }
    let metadata =
        (!metadata.is_empty()).then(|| Span::styled(metadata, theme.activity.metadata.style()));
    (Line::from(spans), metadata)
}

/// Fit a one-row activity by truncating its command/summary first. Tool line
/// count and elapsed time are a stable trailing status and remain visible.
fn fitted_activity_row_line(
    row: &ActivityRow,
    state: &TuiApp,
    label_override: Option<Vec<Span<'static>>>,
    width: usize,
) -> Line<'static> {
    let retry_indent = activity_indent(row).min(width.saturating_sub(1));
    let retry_body_width = (width - retry_indent).saturating_sub(2);
    if let Some((attempt, info)) = row.retry_text(
        state.config.language,
        Some(std::time::Instant::now()),
        retry_body_width,
    ) {
        if width == 0 {
            return Line::default();
        }
        let theme = state.theme();
        let (icon, color) = if row.animating() {
            (
                crate::app_task_strip::RETRY_FRAMES[state.render.retry_frame],
                theme.err,
            )
        } else if row.state.is_active() {
            ("·", theme.activity.detail.fg)
        } else {
            (
                working::activity_indicator(state, row),
                working::activity_color(&theme, row, None),
            )
        };
        let mut line = Line::from(vec![
            Span::styled(" ".repeat(retry_indent), theme.activity.detail.style()),
            Span::styled(icon, Style::default().fg(color)),
        ]);
        if retry_body_width > 0 {
            line.push_span(Span::raw(" "));
            let mut body = Line::default();
            if let Some(attempt) = attempt {
                body.push_span(Span::styled(attempt, theme.activity.label.style()));
                body.push_span(Span::raw(" "));
            }
            body.push_span(Span::styled(info, theme.activity.detail.style()));
            line.spans
                .extend(truncate_activity_line(body, retry_body_width).spans);
        }
        return line;
    }
    let width = width.saturating_sub(ACTIVITY_RIGHT_PAD);
    let (prefix, metadata) = activity_row_parts(row, state, label_override);
    let Some(metadata) = metadata else {
        return truncate_activity_line(prefix, width);
    };
    let metadata_width = metadata.content.width();
    if prefix.width() + metadata_width <= width {
        let mut line = prefix;
        line.push_span(metadata);
        return line;
    }
    if metadata_width >= width {
        return truncate_activity_line(Line::from(metadata), width);
    }
    let mut line = truncate_activity_line(prefix, width - metadata_width);
    line.push_span(metadata);
    line
}

fn transcript_block_lines(block: &TranscriptBlock, state: &TuiApp) -> Vec<Line<'static>> {
    let theme = state.theme();
    let color = text::tone_color(&theme, block.tone);
    let prefix = if block.tone == DisplayTone::Error {
        "✗ "
    } else {
        ""
    };
    block
        .content
        .lines()
        .take(MAX_RENDER_LINES_PER_MSG)
        .map(|line| {
            Line::from(Span::styled(
                format!("{prefix}{line}"),
                Style::default().fg(color),
            ))
        })
        .collect()
}

/// Reasoning content is folded (zero rows) in `Compact`, bounded to the
/// configured first-N DISPLAY rows (after width-aware wrapping) in `Lines`,
/// and shown completely in `Full`.
fn reasoning_block_lines(
    block: &TranscriptBlock,
    state: &TuiApp,
    area_width: usize,
) -> Vec<LayoutLine> {
    reasoning_content_lines(&block.content, state, area_width)
}

/// Render accumulated reasoning text according to the display mode, with the
/// muted (Bark) tone used by the main transcript.
fn reasoning_content_lines(content: &str, state: &TuiApp, area_width: usize) -> Vec<LayoutLine> {
    let limit = match state.config.thinking_display_mode() {
        ThinkingDisplayMode::Compact => return Vec::new(),
        ThinkingDisplayMode::Lines => state.config.thinking_lines.max(1),
        ThinkingDisplayMode::Full => usize::MAX,
    };
    let style = Style::default().fg(state.theme().surface.muted_text.fg);
    let mut out = Vec::new();
    for source_line in content.lines() {
        for mut wrapped in
            LayoutLine::from(Line::from(source_line.to_owned())).wrap(area_width.max(1))
        {
            wrapped.line = wrapped.line.patch_style(style);
            out.push(wrapped);
            if out.len() == limit {
                return out;
            }
        }
    }
    out
}

fn sweeping_activity_line(row: &ActivityRow, state: &TuiApp, width: usize) -> Line<'static> {
    let label = (row.state == ActivityState::Running).then(|| {
        let elapsed = state
            .session
            .activity_epoch
            .map(|epoch| epoch.elapsed())
            .unwrap_or_default();
        working::thinking_label_spans(&row.label, &state.theme(), elapsed)
    });
    fitted_activity_row_line(row, state, label, width)
}

/// Show the reasoning activity in compact mode or its text in lines/full mode.
fn thinking_node_lines(node: &ThinkingNode, state: &TuiApp, area_width: usize) -> Vec<LayoutLine> {
    if state.config.thinking_display_mode().shows_reasoning() && !node.content.is_empty() {
        reasoning_content_lines(&node.content, state, area_width)
    } else {
        vec![sweeping_activity_line(&node.row, state, area_width).into()]
    }
}

fn user_markdown_lines(card: &ContentCard, state: &TuiApp, width: usize) -> Vec<LayoutLine> {
    let theme = state.theme();
    let mut rows = if let Some(layout) = state.render.markdown_layout.lines(&card.id) {
        layout
            .iter()
            .flat_map(|render_line| {
                RenderLine::layout_rows(Some(render_line), render_line.line.clone(), width)
                    .flat_map(|row| row.wrap(width))
                    .map(|mut row| {
                        row.math_image = None;
                        if render_line.fill {
                            let style = theme.markdown.code_block_bg.style();
                            row.line = row.line.patch_style(style);
                            row.line.push_span(Span::styled(
                                " ".repeat(width.saturating_sub(row.line.width())),
                                style,
                            ));
                        }
                        row
                    })
            })
            .collect::<Vec<_>>()
    } else {
        card.content
            .lines()
            .flat_map(|line| {
                LayoutLine::from(Line::styled(line.to_owned(), theme.input.text.style()))
                    .wrap(width)
            })
            .collect()
    };
    let kept = 2 * USER_MESSAGE_EDGE_ROWS;
    if rows.len() > kept {
        let hidden = rows.len() - kept;
        let marker = crate::wrap::clip_line(
            Line::styled(
                format!("...({hidden} lines)"),
                theme.surface.muted_text.style(),
            ),
            width,
        );
        rows.splice(
            USER_MESSAGE_EDGE_ROWS..rows.len() - USER_MESSAGE_EDGE_ROWS,
            [marker.into()],
        );
        rows[USER_MESSAGE_EDGE_ROWS + 1].copy.join_before = None;
    }
    rows
}

fn user_message_lines(card: &ContentCard, state: &TuiApp, area_width: usize) -> Vec<LayoutLine> {
    let theme = state.theme();
    let (gutter, avail) = crate::transcript_layout::user_message_geometry(card, area_width);
    let text_style = theme.input.text.style();
    let content_row = |content: String, bold: bool| {
        Line::from(vec![
            Span::raw(" ".repeat(gutter)),
            Span::styled(
                content,
                if bold {
                    text_style.add_modifier(Modifier::BOLD)
                } else {
                    text_style
                },
            ),
        ])
    };

    let mut out = vec![super::input::ruled_line(area_width, &theme).into()];
    if let Some(header) = &card.header {
        out.push(content_row(header.clone(), true).into());
    }
    for mut row in user_markdown_lines(card, state, avail) {
        let mut spans = vec![Span::raw(" ".repeat(gutter))];
        spans.extend(row.line.spans.into_iter().map(|span| {
            let style = row.line.style.patch(span.style);
            span.style(style)
        }));
        row.line = Line::from(spans);
        row.indent(gutter);
        out.push(row);
    }
    out.push(super::input::ruled_line(area_width, &theme).into());
    out
}

fn content_card_lines(card: &ContentCard, state: &TuiApp, area_width: usize) -> Vec<LayoutLine> {
    if card.role == CardRole::Terminal {
        return terminal_output_lines(card, state, area_width);
    }
    if card.role == CardRole::User {
        return user_message_lines(card, state, area_width);
    }
    if card.role == CardRole::Skill {
        return skill_invocation_lines(card, state)
            .into_iter()
            .map(Into::into)
            .collect();
    }
    if card.role == CardRole::Context {
        return context_injection_lines(card, state, area_width);
    }
    let theme = state.theme();
    let (gutter, avail) = if card.role == CardRole::Attachment {
        crate::transcript_layout::user_message_geometry(card, area_width)
    } else {
        let gutter = card.horizontal_padding.min(area_width);
        (gutter, area_width.saturating_sub(gutter).max(1))
    };
    let style = card::shell_style(&theme, card.role);
    let fg = style.fg;
    let bg = style.bg.unwrap_or(theme.bg_soft);
    let fill_row = || {
        Line::from(Span::styled(
            " ".repeat(area_width),
            Style::default().fg(fg).bg(bg),
        ))
    };
    let content_row = |mut content: LayoutLine| {
        let shell = Style::default().fg(fg).bg(bg);
        let mut row = Line::from(vec![Span::styled(" ".repeat(gutter), shell)]);
        row.spans.extend(content.line.spans.into_iter().map(|span| {
            let style = shell.patch(content.line.style).patch(span.style);
            span.style(style)
        }));
        let used = row.width();
        if used < area_width {
            row.push_span(Span::styled(
                " ".repeat(area_width - used),
                Style::default().fg(fg).bg(bg),
            ));
        }
        content.line = row;
        content.indent(gutter);
        content
    };
    let mut out = vec![fill_row().into()];
    if let Some(header) = &card.header {
        let mut row = Line::from(vec![
            Span::styled(" ".repeat(gutter), Style::default().fg(fg).bg(bg)),
            Span::styled(
                header.clone(),
                Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
            ),
        ]);
        let used = row.width();
        if used < area_width {
            row.push_span(Span::styled(
                " ".repeat(area_width - used),
                Style::default().fg(fg).bg(bg),
            ));
        }
        out.push(row.into());
    }

    if card.role == CardRole::Attachment {
        out.extend(
            user_markdown_lines(card, state, avail)
                .into_iter()
                .map(content_row),
        );
    } else {
        for line in card.content.lines() {
            for row in LayoutLine::from(Line::from(line.to_owned())).wrap(avail) {
                out.push(content_row(row));
            }
        }
    }
    out.push(fill_row().into());
    out
}

fn terminal_output_lines(card: &ContentCard, state: &TuiApp, width: usize) -> Vec<LayoutLine> {
    let theme = state.theme();
    let expanded = state.reading_terminal_owner() == Some(&card.id);
    if state.shell.active.as_ref() == Some(&card.id)
        || (!expanded && !state.shell.unfolded.contains(&card.id))
    {
        return Vec::new();
    }
    if card.content.is_empty() {
        return vec![crate::wrap::clip_line(
            Line::styled(
                crate::i18n::tr(state.config.language, "shell.no_output"),
                theme.surface.muted_text.style(),
            ),
            width,
        )
        .into()];
    }
    let gutter = width.saturating_sub(1).min(4);
    let output = crate::ui::component::ansi::output_lines(
        &card.content,
        theme.surface.muted_text.style(),
        theme.activity.label.style(),
    );
    let mut output: Vec<_> = output
        .into_iter()
        .flat_map(|line| LayoutLine::from(line).wrap(width.saturating_sub(gutter).max(1)))
        .collect();
    if !expanded {
        let hidden = output
            .len()
            .saturating_sub(crate::shell::OUTPUT_DISPLAY_ROWS);
        output.drain(..hidden);
        if let Some(first) = output.first_mut() {
            first.copy.join_before = None;
        }
    }
    let prefix = crate::wrap::clip_text("  │ ", gutter);
    output
        .into_iter()
        .map(|mut row| {
            let mut spans = vec![Span::styled(prefix.clone(), theme.separator.line.style())];
            spans.extend(row.line.spans.into_iter().map(|span| {
                let style = row.line.style.patch(span.style);
                span.style(style)
            }));
            row.line = Line::from(spans);
            row.indent(gutter);
            row
        })
        .collect()
}

fn skill_invocation_lines(card: &ContentCard, state: &TuiApp) -> Vec<Line<'static>> {
    vec![Line::from(skill_identity_spans(
        "[skill]",
        &card.content,
        state,
    ))]
}

fn skill_identity_spans(label: &str, name: &str, state: &TuiApp) -> Vec<Span<'static>> {
    let theme = state.theme();
    vec![
        Span::styled(
            format!("{label} "),
            Style::default().fg(theme.input.placeholder.fg),
        ),
        Span::styled(name.to_owned(), Style::default().fg(theme.input.text.fg)),
    ]
}

/// Generic prompt-injection events render as plain text instead of a card
/// shell. The card's `copy_source` keeps the full original text.
fn context_injection_lines(
    card: &ContentCard,
    state: &TuiApp,
    area_width: usize,
) -> Vec<LayoutLine> {
    let label = format!(
        "{} ",
        crate::i18n::tr(state.config.language, "transcript.context_injection")
    );
    let theme = state.theme();
    let label_style = theme.activity.label.style();
    let content_style = theme.activity.detail.style();
    let avail = area_width.max(1);
    let first_avail = avail
        .saturating_sub(UnicodeWidthStr::width(label.as_str()))
        .max(1);

    let mut rows: Vec<LayoutLine> = Vec::new();
    let mut truncated = false;
    let mut first = true;
    'content: for source_line in card.content.lines() {
        if source_line.is_empty() {
            continue;
        }
        let mut text = source_line.to_owned();
        let mut join_before = None;
        loop {
            if rows.len() == MAX_INJECTION_DISPLAY_LINES {
                truncated = true;
                break 'content;
            }
            // The first row shares its columns with the label; later rows use
            // the full width.
            let budget = if first { first_avail } else { avail };
            let chunks = crate::wrap::wrap_text_chunks(&text, budget);
            let Some(head) = chunks.first() else {
                break;
            };
            let head_text = head.text.clone();
            if first {
                rows.push(
                    Line::from(vec![
                        Span::styled(label.clone(), label_style),
                        Span::styled(head_text.clone(), content_style),
                    ])
                    .into(),
                );
                first = false;
            } else {
                rows.push(Line::from(Span::styled(head_text.clone(), content_style)).into());
            }
            rows.last_mut()
                .expect("emitted context row")
                .copy
                .join_before = join_before.take();
            if chunks.len() <= 1 {
                break;
            }
            // Resume from the next emitted chunk. Whitespace consumed by the
            // row break is deliberately skipped; a hard-split word resumes at
            // exactly the next byte.
            join_before = Some(text[head.byte_end..chunks[1].byte_start].to_owned());
            text = text[chunks[1].byte_start..].to_owned();
        }
    }
    if rows.is_empty() {
        rows.push(Line::from(Span::styled(label, label_style)).into());
    }
    if truncated {
        // End the final permitted row with an explicit ellipsis marker.
        if let Some(last) = rows.last_mut() {
            let text: String = last
                .line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            let kept = trim_text_to_width(&text, avail.saturating_sub(1));
            last.line = Line::from(Span::styled(format!("{kept}…"), content_style));
            last.copy.content.end = last.line.width();
        }
    }
    rows
}

/// Trim `text` to at most `width` display columns without adding a marker.
fn trim_text_to_width(text: &str, width: usize) -> String {
    crate::wrap::clip_text(text, width)
}

fn markdown_block_semantic_lines(block: &TranscriptBlock, state: &TuiApp) -> Vec<Line<'static>> {
    let theme = state.theme();
    let Some(lines) = state.render.markdown_layout.lines(&block.id) else {
        return transcript_block_lines(block, state);
    };
    lines
        .iter()
        .map(|render_line| {
            let mut line = render_line.line.clone();
            if render_line.fill {
                line = line.patch_style(theme.markdown.code_block_bg.style());
            }
            line
        })
        .collect()
}

impl TuiApp {
    /// Seed the visible prefix before the first live update changes a restored answer.
    pub(crate) fn resume_answer_reveal(&mut self, id: &crate::display::DisplayId) {
        let Some(node) = self.transcript.get(id) else {
            return;
        };
        let DisplayItem::Block(block) = &node.item else {
            return;
        };
        if !block.streaming {
            return;
        }
        let (signature, _) = markdown_block_reveal_source(block, self);
        let admitted = signature.grapheme_count();
        let mut track = crate::reveal::RevealTrack::default();
        track.reconcile_append_only_source(
            &block.content,
            signature,
            admitted,
            false,
            std::time::Instant::now(),
            0,
        );
        self.render.transcript_reveals.insert(id.clone(), track);
    }
}

/// Reveal input for a live assistant Markdown block, read from the already
/// rendered layout without cloning the semantic lines. Returns the signature
/// and, for the trailing streaming line, its text and grapheme count.
fn markdown_block_reveal_source(
    block: &TranscriptBlock,
    state: &TuiApp,
) -> (RevealSignature, Option<(String, usize)>) {
    let (signature, last_text) = if let Some(lines) = state.render.markdown_layout.lines(&block.id)
    {
        let signature =
            RevealSignature::from_line_iter(lines.iter().map(|render_line| &render_line.line));
        let last_text = lines.last().map(|render_line| {
            render_line
                .line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        });
        (signature, last_text)
    } else {
        let owned = transcript_block_lines(block, state);
        let last_text = owned.last().map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        });
        let signature = RevealSignature::from_lines(&owned);
        (signature, last_text)
    };
    let last = last_text.map(|text| {
        let count = text.graphemes(true).count();
        (text, count)
    });
    (signature, last)
}

fn pad_visible_markdown_fill_lines(
    block: &TranscriptBlock,
    state: &TuiApp,
    area_width: usize,
    lines: &mut [Line<'static>],
) {
    let Some(layout) = state.render.markdown_layout.lines(&block.id) else {
        return;
    };
    let fill_style = state.theme().markdown.code_block_bg.style();
    for (line, render_line) in lines.iter_mut().zip(layout) {
        if render_line.fill && !render_line.code_body {
            let width = line.width();
            if width < area_width {
                line.push_span(Span::styled(" ".repeat(area_width - width), fill_style));
            }
        }
    }
}

fn markdown_block_lines<'a>(
    block: &TranscriptBlock,
    state: &'a TuiApp,
    area_width: usize,
) -> impl Iterator<Item = (LayoutLine, Option<&'a RenderLine>)> {
    let theme = state.theme();
    let full = markdown_block_semantic_lines(block, state);
    let mut rendered = if let Some(track) = state.render.transcript_reveals.get(&block.id) {
        apply_reveal(
            full,
            track,
            state.config.background_color.color(),
            theme.markdown.text.fg,
            !state.config.plain_color,
        )
    } else {
        full
    };
    // Fill padding is presentation geometry, not rendered source. Add it only
    // after reveal clipping so it neither consumes pacing budget nor changes
    // the logical signature when the terminal width changes.
    pad_visible_markdown_fill_lines(block, state, area_width, &mut rendered);
    if block.streaming {
        if let Some(last) = rendered.last_mut() {
            last.push_span(Span::raw(" "));
            last.push_span(Span::styled(
                state.activity_spinner_frame(),
                Style::default().fg(theme.working_status.running.fg),
            ));
        }
    }
    let layout = state.render.markdown_layout.lines(&block.id);
    let settled = !block.streaming && !state.render.transcript_reveals.contains_key(&block.id);
    rendered
        .into_iter()
        .enumerate()
        .flat_map(move |(index, line)| {
            let source = layout.and_then(|layout| layout.get(index));
            let cache = &state.render.transcript_cache;
            let pictures = source
                .and_then(|source| match &source.graphic {
                    Some(crate::render::InlineGraphic::Picture(reference)) if settled => {
                        let workspace = cache.picture_workspace.clone()?;
                        Some(picture_rows(
                            vec![(
                                crate::transcript_images::ImageSource {
                                    workspace,
                                    reference: reference.clone(),
                                },
                                line.clone(),
                            )],
                            area_width,
                            cache,
                            0,
                        ))
                    }
                    _ => None,
                })
                .unwrap_or_default();
            let replace = !pictures.is_empty();
            pictures.into_iter().map(move |row| (row, source)).chain(
                RenderLine::layout_rows(source, line, area_width)
                    .take(if replace { 0 } else { usize::MAX })
                    .map(move |mut row| {
                        if !settled {
                            row.math_image = None;
                        }
                        (row, source)
                    }),
            )
        })
}

fn centered_notice_lines(text: &str, state: &TuiApp, width: usize) -> Vec<LayoutLine> {
    let style = state.theme().activity.detail.style();
    let mut rows = vec![Line::default().into()];
    for text in text.lines().take(MAX_RENDER_LINES_PER_MSG) {
        for mut row in LayoutLine::from(Line::styled(text.to_owned(), style)).wrap(width) {
            let pad = width.saturating_sub(row.line.width()) / 2;
            if pad != 0 {
                row.line.spans.insert(0, Span::raw(" ".repeat(pad)));
                row.indent(pad);
            }
            rows.push(row);
        }
    }
    rows
}

fn task_return_lines(
    label: &str,
    slot: usize,
    succeeded: bool,
    first_line: &str,
    theme: &Theme,
    width: usize,
) -> Vec<LayoutLine> {
    const ARROW: &str = "↩︎";
    let arrow_width = ARROW.width();
    let width = width
        .saturating_sub(ACTIVITY_RIGHT_PAD)
        .max(width.min(arrow_width));
    let mut line = Line::default();
    if width >= arrow_width {
        let indent = 2.min(width - arrow_width);
        line.push_span(Span::raw(" ".repeat(indent)));
        line.push_span(Span::styled(
            ARROW,
            Style::default().fg(if succeeded {
                theme.task_color(slot)
            } else {
                theme.coral
            }),
        ));
        let label = crate::wrap::ellipsize_text(label, width.saturating_sub(line.width() + 1));
        if !label.is_empty() {
            line.push_span(Span::styled(
                format!(" {label}"),
                theme.surface.primary_text.style(),
            ));
        }
        let preview =
            crate::wrap::ellipsize_text(first_line, width.saturating_sub(line.width() + 1));
        if !preview.is_empty() {
            line.push_span(Span::styled(
                format!(" {preview}"),
                theme.activity.detail.style(),
            ));
        }
    }
    vec![line.into()]
}

fn picture_rows(
    pictures: Vec<(crate::transcript_images::ImageSource, Line<'static>)>,
    width: usize,
    cache: &crate::cache::TranscriptRenderCache,
    indent: u16,
) -> Vec<LayoutLine> {
    use crate::transcript_images::{collage, PictureTile};

    let width = u16::try_from(width).unwrap_or(u16::MAX);
    let height = cache.picture_height;
    let single_max_rows = (pictures.len() == 1).then_some(height.saturating_sub(1));
    let mut tiles = collage(width, height, pictures.len());
    if let (Some(max), [tile], [(source, _)]) =
        (single_max_rows, tiles.as_mut_slice(), pictures.as_slice())
    {
        tile.height = 1 + cache
            .picture_layout
            .as_ref()
            .map_or(1, |layout| layout.rows(source, tile.width, max));
    }
    let mut rows = vec![
        LayoutLine::from(Line::default());
        usize::from(tiles.iter().map(|tile| tile.bottom()).max().unwrap_or(0))
    ];
    for (mut rect, (source, label)) in tiles.into_iter().zip(pictures) {
        let row = &mut rows[usize::from(rect.y)];
        rect.x += indent.min(width / 2);
        let pad = usize::from(rect.x).saturating_sub(row.line.width());
        row.line.push_span(Span::raw(" ".repeat(pad)));
        let columns = usize::from(rect.width);
        let caption = if label.width() > columns {
            Line::styled(source.reference.filename().to_owned(), label.style)
        } else {
            label
        };
        row.line
            .spans
            .extend(crate::wrap::ellipsize_line(caption, columns).spans);
        row.copy.content.end = row.line.width();
        let first_image_row = usize::from(rect.y) + 1;
        rect.y = 0;
        rect.height -= 1;
        rows[first_image_row].pictures.push(PictureTile {
            source,
            rect,
            single_max_rows,
        });
    }
    rows
}

fn display_item_lines(item: &DisplayItem, state: &TuiApp, area_width: usize) -> Vec<LayoutLine> {
    match item {
        DisplayItem::Activity(row) => {
            let mut lines = vec![fitted_activity_row_line(row, state, None, area_width).into()];
            let height = state.render.transcript_cache.picture_height;
            if height != 0 && !row.read_images.is_empty() {
                let style = state.theme().activity.detail.style();
                let pictures = row
                    .read_images
                    .iter()
                    .map(|source| {
                        (
                            source.clone(),
                            Line::styled(source.reference.filename().to_owned(), style),
                        )
                    })
                    .collect();
                lines.extend(picture_rows(
                    pictures,
                    area_width,
                    &state.render.transcript_cache,
                    2,
                ));
            }
            lines
        }
        DisplayItem::Block(block) if block.format == TranscriptFormat::Reasoning => {
            reasoning_block_lines(block, state, area_width)
        }
        DisplayItem::Block(block) if block.format == TranscriptFormat::Markdown => {
            markdown_block_lines(block, state, area_width)
                .map(|(row, _)| row)
                .collect()
        }
        DisplayItem::Block(block) if block.format == TranscriptFormat::CenteredNotice => {
            centered_notice_lines(&block.content, state, area_width)
        }
        DisplayItem::Block(block) => match &block.format {
            TranscriptFormat::TaskReturn {
                label,
                slot,
                succeeded,
                ..
            } => task_return_lines(
                label,
                *slot,
                *succeeded,
                &block.content,
                &state.theme(),
                area_width,
            ),
            _ => transcript_block_lines(block, state)
                .into_iter()
                .map(Into::into)
                .collect(),
        },
        DisplayItem::Card(card) => content_card_lines(card, state, area_width),
        DisplayItem::Thinking(node) => thinking_node_lines(node, state, area_width),
        DisplayItem::Composite { activity, detail } => {
            let label = (detail.role == CardRole::Terminal).then(|| {
                let theme = state.theme();
                let mut spans = vec![Span::styled("!", Style::default().fg(theme.coral))];
                let command = activity.label.strip_prefix('!').unwrap_or(&activity.label);
                for line in crate::ui::component::command::highlight(
                    command,
                    crate::ui::component::command::CommandColors {
                        executable: theme.coral,
                        argument: theme.surface.primary_text.fg,
                        operator: theme.surface.muted_text.fg,
                    },
                ) {
                    if spans.len() > 1 {
                        spans.push(Span::raw(" "));
                    }
                    spans.extend(line.spans);
                }
                spans
            });
            let header = if detail.role == CardRole::Terminal {
                let theme = state.theme();
                let (_, metadata) = activity_row_parts(activity, state, None);
                let mut tail = Line::default();
                if !activity.summary.is_empty() {
                    tail.push_span(Span::styled(
                        format!(" {}", activity.summary),
                        Style::default().fg(working::activity_color(&theme, activity, None)),
                    ));
                }
                if let Some(metadata) = metadata {
                    tail.push_span(metadata);
                }
                let mut row = activity.clone();
                row.summary.clear();
                row.output_lines = None;
                row.duration_ms = None;
                row.live_duration_since = None;
                if tail.width() >= area_width {
                    truncate_activity_line(tail, area_width.saturating_sub(1))
                } else {
                    let mut line =
                        fitted_activity_row_line(&row, state, label, area_width - tail.width());
                    line.spans.extend(tail.spans);
                    line
                }
            } else {
                fitted_activity_row_line(activity, state, label, area_width)
            };
            let mut lines = vec![header.into()];
            lines.extend(content_card_lines(detail, state, area_width));
            lines
        }
    }
}

fn is_activity_item(item: &DisplayItem) -> bool {
    item.is_activity()
}

fn is_hidden_item(item: &DisplayItem, state: &TuiApp) -> bool {
    if state.shell.active.as_ref() == Some(item.id()) {
        return true;
    }
    if state.session.new_conversation.is_some() && !state.shell.draft_ids.contains(item.id()) {
        return true;
    }
    match item {
        DisplayItem::Block(block) if block.format == TranscriptFormat::Reasoning => {
            !state.config.thinking_display_mode().shows_reasoning()
        }
        _ => hidden_image_content(item, state),
    }
}

fn hidden_image_content(item: &DisplayItem, state: &TuiApp) -> bool {
    if state.config.images_enabled() {
        return false;
    }
    match item {
        DisplayItem::Block(block) if block.format == TranscriptFormat::Markdown => state
            .render
            .markdown_layout
            .lines(&block.id)
            .is_some_and(<[_]>::is_empty),
        DisplayItem::Card(card) if matches!(card.role, CardRole::User | CardRole::Attachment) => {
            card.header.is_none()
                && state
                    .render
                    .markdown_layout
                    .lines(&card.id)
                    .is_some_and(<[_]>::is_empty)
        }
        _ => false,
    }
}

fn is_hidden_node(nodes: &[TranscriptNode], index: usize, state: &TuiApp) -> bool {
    is_hidden_item(&nodes[index].item, state)
}

#[path = "transcript/folding.rs"]
mod folding;
#[cfg(test)]
use folding::transcript_presentations_with_folding;
use folding::{folded_activity_line, transcript_presentations, NodePresentation};

fn presentation_lines(
    item: &DisplayItem,
    presentation: NodePresentation,
    state: &TuiApp,
    width: usize,
) -> Vec<LayoutLine> {
    match presentation {
        NodePresentation::Hidden => Vec::new(),
        NodePresentation::Visible => display_item_lines(item, state, width),
        NodePresentation::ActivityFold { hidden } => {
            vec![folded_activity_line(hidden, state).into()]
        }
    }
}

fn presentation_is_activity(item: &DisplayItem, presentation: NodePresentation) -> bool {
    match presentation {
        NodePresentation::Hidden => false,
        NodePresentation::Visible => is_activity_item(item),
        NodePresentation::ActivityFold { .. } => true,
    }
}

fn cached_node_presentation(cache: &TranscriptRenderCache, index: usize) -> NodePresentation {
    if let Some(hidden) = cache
        .activity_fold_hidden_counts
        .get(index)
        .copied()
        .flatten()
    {
        NodePresentation::ActivityFold { hidden }
    } else if cache.message_ranges.get(index).is_some_and(Option::is_some) {
        NodePresentation::Visible
    } else {
        NodePresentation::Hidden
    }
}

fn transcript_gap_after<'a>(
    item: &DisplayItem,
    presentation: NodePresentation,
    mut following: impl Iterator<Item = (&'a TranscriptNode, NodePresentation)>,
) -> bool {
    let Some((next, next_presentation)) =
        following.find(|(_, presentation)| *presentation != NodePresentation::Hidden)
    else {
        return true;
    };
    if let DisplayItem::Block(block) = &next.item {
        match &block.format {
            TranscriptFormat::CenteredNotice => return false,
            TranscriptFormat::TaskReturn { batch, .. } => {
                return !batch.as_ref().is_some_and(|batch| {
                    matches!(item,
                    DisplayItem::Block(block) if matches!(&block.format,
                        TranscriptFormat::TaskReturn { batch: Some(prior), .. } if prior == batch))
                });
            }
            _ => {}
        }
    }
    !(presentation_is_activity(item, presentation)
        && presentation_is_activity(&next.item, next_presentation))
}

/// Copy/navigation provenance derived from the exact same message layout used
/// to build the transcript cache. The shared row contract and wrapping rules
/// live in `transcript_layout`; this renderer supplies message presentation.
pub fn provenance_layout_rows(state: &TuiApp) -> Vec<ProvenanceLayoutRow> {
    if state.session.new_conversation.is_some() && state.shell.draft_ids.is_empty() {
        return Vec::new();
    }
    let mut rows = Vec::new();
    let mut global_row = 0usize;
    let width = state.render.transcript_cache.width.max(1);
    let nodes = state.transcript.nodes();
    let presentations = transcript_presentations(state);
    for (index, node) in nodes.iter().enumerate() {
        let item = &node.item;
        let presentation = presentations[index];
        if presentation == NodePresentation::Hidden {
            continue;
        }
        let markdown = match (presentation, item) {
            (NodePresentation::Visible, DisplayItem::Block(block))
                if block.format == TranscriptFormat::Markdown =>
            {
                Some(block)
            }
            _ => None,
        };
        if let Some(block) = markdown {
            for (row, source) in markdown_block_lines(block, state, width) {
                for wrapped in row.wrap(width) {
                    if let Some(source) = source {
                        rows.push(ProvenanceLayoutRow {
                            unit: source.unit,
                            raw_line: source.raw_line,
                            atomic: source.atomic,
                            text: wrapped.line.to_string(),
                            global_row,
                        });
                    }
                    global_row += 1;
                }
            }
        } else {
            let layout_lines = presentation_lines(item, presentation, state, width)
                .into_iter()
                .map(|row| row.line)
                .collect::<Vec<_>>();
            match (presentation, item) {
                (NodePresentation::ActivityFold { .. }, _) => {
                    global_row += layout_lines
                        .iter()
                        .map(|line| wrapped_rows(line, width))
                        .sum::<usize>();
                }
                (_, DisplayItem::Block(block)) => {
                    append_unit_rows(&mut rows, &mut global_row, block.unit, &layout_lines, width);
                }
                (_, DisplayItem::Card(card)) => {
                    append_unit_rows(&mut rows, &mut global_row, card.unit, &layout_lines, width);
                }
                (_, DisplayItem::Thinking(node)) => {
                    append_unit_rows(&mut rows, &mut global_row, node.unit, &layout_lines, width);
                }
                (_, DisplayItem::Composite { detail, .. }) => {
                    if let Some((activity, detail_lines)) = layout_lines.split_first() {
                        global_row += wrapped_rows(activity, width);
                        let start = rows.len();
                        append_unit_rows(
                            &mut rows,
                            &mut global_row,
                            detail.unit,
                            detail_lines,
                            width,
                        );
                        if detail.role == CardRole::Terminal {
                            for row in &mut rows[start..] {
                                row.atomic = true;
                                row.raw_line = None;
                            }
                        }
                    }
                }
                (_, DisplayItem::Activity(_)) => {
                    global_row += layout_lines
                        .iter()
                        .map(|line| wrapped_rows(line, width))
                        .sum::<usize>();
                }
            }
        }
        if transcript_gap_after(
            item,
            presentation,
            nodes
                .iter()
                .zip(presentations.iter().copied())
                .skip(index + 1),
        ) {
            global_row += 1;
        }
    }
    rows
}

fn append_unit_rows(
    rows: &mut Vec<ProvenanceLayoutRow>,
    global_row: &mut usize,
    unit: Option<u64>,
    layout_lines: &[Line<'static>],
    width: usize,
) {
    let Some(unit) = unit else {
        *global_row += layout_lines
            .iter()
            .map(|line| wrapped_rows(line, width))
            .sum::<usize>();
        return;
    };
    for (raw_line, line) in layout_lines.iter().enumerate() {
        for wrapped in wrap_line(line.clone(), width) {
            rows.push(ProvenanceLayoutRow {
                unit,
                raw_line: Some(raw_line),
                atomic: false,
                text: wrapped
                    .spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect(),
                global_row: *global_row,
            });
            *global_row += 1;
        }
    }
}

#[path = "transcript/cache.rs"]
mod cache;
use cache::refresh_transcript_cache;

pub(super) fn render_transcript(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    state: &mut TuiApp,
    scroll: &mut ScrollState,
    theme: &Theme,
    allow_response_indicator: bool,
) {
    let _ = render_transcript_impl(
        frame,
        area,
        state,
        scroll,
        theme,
        0,
        allow_response_indicator,
    );
}

/// Render transcript with the bottom stack (accessories + input + status +
/// title) participating in the scroll. `area` is the full content viewport;
/// `bottom_rows` is the total height of the stack that follows the transcript.
/// Returns the y offset (within `area`) where that stack begins, so the caller
/// can draw it at the content-bottom position.
#[allow(clippy::too_many_arguments)] // The caller owns the shared viewport contract.
pub(super) fn render_transcript_combined(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    state: &mut TuiApp,
    scroll: &mut ScrollState,
    theme: &Theme,
    bottom_rows: usize,
    allow_response_indicator: bool,
) -> usize {
    render_transcript_impl(
        frame,
        area,
        state,
        scroll,
        theme,
        bottom_rows,
        allow_response_indicator,
    )
}

#[path = "transcript/viewport.rs"]
mod viewport;
use viewport::render_transcript_impl;

pub fn scroll_lines(
    scroll: &mut ScrollState,
    area_height: usize,
    lines_total: usize,
    up: bool,
    rows: usize,
) {
    let rows = rows.max(1);
    if up {
        scroll.follow = false;
        scroll.offset = scroll.offset.saturating_sub(rows);
    } else {
        let max = lines_total.saturating_sub(area_height);
        let next = scroll.offset.saturating_add(rows).min(max);
        scroll.offset = next;
        if next >= max {
            scroll.follow = true;
        }
    }
}

/// One visible transcript page (used by PgUp/PgDn).
pub fn scroll_page(scroll: &mut ScrollState, area_height: usize, lines_total: usize, up: bool) {
    scroll_lines(
        scroll,
        area_height,
        lines_total,
        up,
        area_height.saturating_sub(1),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::{ActivityState, DisplayId};

    #[test]
    fn transcript_images_keep_filenames_outside_the_pixel_placements() {
        use crate::transcript_images::ImageSource;

        let mut state = TuiApp::default();
        state.render.transcript_cache.picture_height = 8;
        for count in [1, 3, 4] {
            let names = ["one.png", "two.png", "three.png", "four.png"];
            let mut row = ActivityRow::tool(DisplayId::correlated("tool", "images"), "read");
            row.read_images = names[..count]
                .iter()
                .map(|name| ImageSource::file("workspace", name).unwrap())
                .collect();
            let lines = display_item_lines(&DisplayItem::Activity(row), &state, 80);
            let mut pixels = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(
                0,
                0,
                80,
                lines.len() as u16,
            ));
            for (y, row) in lines.iter().enumerate() {
                pixels.set_line(0, y as u16, &row.line, 80);
            }
            assert_eq!(
                lines.iter().map(|row| row.pictures.len()).sum::<usize>(),
                count
            );
            for (y, row) in lines.iter().enumerate() {
                for tile in &row.pictures {
                    for dy in 0..tile.rect.height {
                        for x in tile.rect.left()..tile.rect.right() {
                            pixels[(x, y as u16 + dy)].set_symbol(" ");
                        }
                    }
                }
            }
            let text: String = pixels.content.iter().map(|cell| cell.symbol()).collect();
            for name in &names[..count] {
                assert!(text.contains(name), "lost {name}");
            }
        }
    }

    #[test]
    fn disabled_images_leave_no_transcript_gap_for_image_only_messages() {
        use crate::projection::assistant::answer_block;

        let mut state = crate::runtime::RuntimeState::default();
        let mut add_answer = |key, text| {
            let id = DisplayId::correlated("assistant", key);
            state
                .transcript
                .append(DisplayItem::Block(answer_block(id, text, false)), None);
        };
        add_answer("before", "Before");
        add_answer("image", "![hidden](image.png)");
        add_answer("after", "After");
        refresh_transcript_cache(&mut state, 80);
        let rows = &state.render.transcript_cache.lines;
        assert_eq!(
            rows.iter().map(Line::to_string).collect::<Vec<_>>(),
            ["Before", "", "After", ""]
        );
    }

    #[test]
    fn skill_read_row_is_compact_and_retains_failure_feedback() {
        let state = TuiApp::default();
        let mut row = ActivityRow::tool(DisplayId::correlated("tool", "skill"), "read");
        row.kind = ActivityKind::Skill;
        row.summary = "review".into();
        row.duration_ms = Some(123);
        row.output_lines = Some(42);
        row.continuations
            .push(crate::display::ActivityContinuation {
                separator: " ".into(),
                label: "at".into(),
                summary: "skills/review/SKILL.md".into(),
            });
        for outcome in [
            ActivityState::Running,
            ActivityState::Success,
            ActivityState::Failure,
            ActivityState::Cancelled,
        ] {
            row.state = outcome;
            let (line, metrics) = activity_row_parts(&row, &state, None);
            assert_eq!(
                line.to_string(),
                format!(
                    "  {} read [skill] review at skills/review/SKILL.md",
                    working::activity_indicator(&state, &row),
                )
            );
            assert!(metrics.is_none());
        }
        row.summary = "a".repeat(100);
        let line = fitted_activity_row_line(&row, &state, None, 20);
        assert!(line.width() <= 19);
        assert!(line.to_string().contains('…'));
    }

    fn activity(index: usize) -> DisplayItem {
        DisplayItem::Activity(ActivityRow::root(
            DisplayId::correlated("activity", &index.to_string()),
            format!("tool-{index}"),
        ))
    }

    fn block(id: &str, format: TranscriptFormat, tone: DisplayTone) -> DisplayItem {
        DisplayItem::Block(TranscriptBlock {
            id: DisplayId::correlated(id, "test"),
            unit: None,
            content: id.into(),
            format,
            tone,
            copy_source: id.into(),
            streaming: false,
        })
    }

    fn markdown() -> DisplayItem {
        block(
            "assistant-answer",
            TranscriptFormat::Markdown,
            DisplayTone::Normal,
        )
    }

    fn informational_activity(index: usize) -> DisplayItem {
        DisplayItem::Composite {
            activity: ActivityRow::root(
                DisplayId::correlated("rich-activity", &index.to_string()),
                "tool-with-information",
            ),
            detail: ContentCard {
                id: DisplayId::correlated("rich-detail", &index.to_string()),
                unit: None,
                header: Some("Information".into()),
                content: "complete detail".into(),
                role: CardRole::Detail,
                tone: DisplayTone::Info,
                horizontal_padding: 2,
                copy_source: "complete detail".into(),
            },
        }
    }

    fn append_activity_run(state: &mut TuiApp, start: usize, count: usize) {
        for index in start..start + count {
            state.transcript.append(activity(index), None);
        }
    }

    fn fold_counts(presentations: &[NodePresentation]) -> Vec<usize> {
        presentations
            .iter()
            .filter_map(|presentation| match presentation {
                NodePresentation::ActivityFold { hidden } => Some(*hidden),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn callback_returns_are_resizable_rows_separated_only_at_batch_boundaries() {
        let mut state = crate::runtime::RuntimeState::default();
        append_activity_run(&mut state, 0, 1);
        let rows = (0..20)
            .map(|i| e_runtime::shared_session::TaskReturn {
                redacted_command: false,
                task: i.to_string(),
                batch: Some(if i < 16 { "0" } else { "16" }.into()),
                label: if i == 0 {
                    "ServerRoutes".into()
                } else {
                    format!("Probe{i}")
                },
                succeeded: true,
                first_line: Some("界👩‍💻字終".into()),
                command_log: None,
            })
            .collect::<Vec<_>>();
        state.push_callback_batch(&rows[..16]);
        state.push_callback_batch(&rows[16..]);
        state.push_system_message("following");

        for (width, expected) in [(23, "界👩‍💻…"), (40, "界👩‍💻字終")] {
            refresh_transcript_cache(&mut state, width);
            let rows: Vec<_> = state
                .render
                .transcript_cache
                .lines
                .iter()
                .map(Line::to_string)
                .collect();
            let idx = rows.iter().position(|row| row.contains("↩︎")).unwrap();
            assert!(rows[idx - 2].contains("tool-0"));
            assert_eq!(rows[idx - 1], "");
            assert_eq!(rows[idx].trim_start(), format!("↩︎ ServerRoutes {expected}"));
            assert!(rows[idx + 1..idx + 16].iter().all(|row| row.contains("↩︎")));
            assert_eq!(rows[idx + 16], "");
            assert!(rows[idx + 17..idx + 21].iter().all(|row| row.contains("↩︎")));
            assert_eq!(rows[idx + 21], "");
            assert!(rows[idx + 22].contains("following"));
        }
    }

    #[test]
    fn activity_rows_reserve_the_final_display_column() {
        let state = TuiApp::default();
        let mut row = ActivityRow::root(
            DisplayId::correlated("activity", "wide"),
            "读取界面宽字符并保持单行显示",
        );
        row.output_lines = Some(12);
        row.duration_ms = Some(1_200);
        let line = fitted_activity_row_line(&row, &state, None, 20);
        assert!(
            line.width() <= 19,
            "activity must retain a blank right gutter"
        );
    }

    #[test]
    fn tool_display_renders_operands_before_preview_and_retains_detail() {
        use crate::{
            runtime::RuntimeState, PreviewPaneState, PreviewRef, PreviewState, ToolPreview,
            ToolPreviewPrimary,
        };
        use e_runtime::agent::{
            ActivityState as ToolState, TimelineFact, TimelineRecord, ToolActivity, ToolCapability,
        };
        use ratatui::{backend::TestBackend, Terminal};

        let mut state = RuntimeState::default();
        let mut sequence = 0;
        let mut apply = |state: &mut RuntimeState, fact| {
            sequence += 1;
            state.apply_host_event(&TimelineRecord {
                sequence: Some(sequence),
                time_ms: Some(sequence * 10),
                surface: None,
                source_sequences: Vec::new(),
                fact,
            });
        };
        let mut shell = ToolActivity {
            metadata: None,
            id: "shell".into(),
            capability: ToolCapability::Command,
            label: "Command execution".into(),
            summary: String::new(),
            state: ToolState::Running,
            reference: None,
            items: Vec::new(),
            preview: None,
        };
        apply(&mut state, TimelineFact::ToolCall(shell.clone()));
        state.prepend_local_transcript(&[crate::runtime::state::LocalTranscriptEntry::Assistant {
            sequence: 10,
            text: "**same** reply".into(),
        }]);
        refresh_transcript_cache(&mut state, 64);
        let old_owner = state.transcript.nodes()[0].id().clone();
        let old_revision = state.transcript.get(&old_owner).unwrap().revision();
        let rebuilds = state.render.transcript_cache.work.rebuilds;
        let shell_id = DisplayId::correlated("tool-call", "shell");
        let DisplayItem::Activity(row) = &state.transcript.get(&shell_id).unwrap().item else {
            panic!("expected shell row")
        };
        assert!(fitted_activity_row_line(row, &state, None, 64)
            .to_string()
            .contains("Command execution"));
        let command = format!("git status --short {}", "界".repeat(40));
        for (id, capability, label, primary, collapsed, detail) in [
            (
                "shell",
                ToolCapability::Command,
                "Command execution",
                ToolPreviewPrimary::Command {
                    command,
                    metrics: Default::default(),
                },
                "git status --short",
                "fixture status",
            ),
            (
                "files",
                ToolCapability::Edit,
                "File changes",
                ToolPreviewPrimary::Locations {
                    paths: vec!["src/a.rs".into(), "src/b.rs".into()],
                    omitted: false,
                },
                "src/a.rs (+1)",
                "src/b.rs",
            ),
            (
                "named",
                ToolCapability::Generic,
                "MCP tool call",
                ToolPreviewPrimary::Named {
                    tool: "inspect".into(),
                    server: Some("fixture-server".into()),
                },
                "inspect · fixture-server",
                "fixture-server",
            ),
            (
                "search",
                ToolCapability::Search,
                "Web search",
                ToolPreviewPrimary::Search {
                    query: "cargo profiles".into(),
                    path: None,
                },
                "cargo profiles",
                "cargo profiles",
            ),
        ] {
            shell.id = id.into();
            shell.capability = capability;
            shell.label = label.into();
            shell.summary = primary.activity_operand().unwrap();
            shell.preview = Some(ToolPreview {
                name: label.into(),
                primary,
                secondary: None,
            });
            apply(&mut state, TimelineFact::ToolCall(shell.clone()));
            apply(
                &mut state,
                TimelineFact::ToolResult {
                    activity_id: id.into(),
                    output: if id == "shell" {
                        detail.into()
                    } else {
                        String::new()
                    },
                    state: ToolState::Success,
                    output_truncated: false,
                    execution_metrics: None,
                    starts_thinking: false,
                    mutation_diff: None,
                    mutation_hunks: Vec::new(),
                },
            );
            refresh_transcript_cache(&mut state, 64);
            if id == "shell" {
                assert_eq!(state.render.transcript_cache.work.rebuilds, rebuilds);
                assert_eq!(
                    state.transcript.get(&old_owner).unwrap().revision(),
                    old_revision
                );
                let lines = state.render.transcript_cache.lines.clone();
                assert!(lines
                    .iter()
                    .any(|line| line.to_string().contains(collapsed)));
                state.render.transcript_cache.invalidate();
                refresh_transcript_cache(&mut state, 64);
                assert_eq!(lines, state.render.transcript_cache.lines);
            }
            let row_id = DisplayId::correlated("tool-call", id);
            let DisplayItem::Activity(row) = &state.transcript.get(&row_id).unwrap().item else {
                panic!("expected tool row")
            };
            let line = fitted_activity_row_line(row, &state, None, 64);
            assert!(line.to_string().contains(collapsed), "{id}: {line}");
            assert_eq!(row.state, ActivityState::Success);
            if id == "shell" {
                assert!(line.width() <= 63 && line.to_string().contains('…'));
            }
            let PreviewRef::Inline { content, .. } = &state.preview_refs[&row_id] else {
                panic!("expected inline detail")
            };
            let mut pane = PreviewPaneState::default();
            pane.state = PreviewState::Ready(content.clone());
            let mut terminal = Terminal::new(TestBackend::new(100, 10)).unwrap();
            terminal
                .draw(|frame| {
                    crate::ui::region::preview::render(
                        frame,
                        frame.area(),
                        &mut pane,
                        &state.config,
                        &state.theme(),
                        0,
                        0,
                    )
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let visible = (0..10)
                .map(|y| {
                    (0..100)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>();
            assert!(
                visible.iter().any(|line| line.contains(detail)),
                "{id}: {visible:?}"
            );
        }
        assert_eq!(state.transcript.len(), 5);
        assert_eq!(state.transcript.nodes()[0].id(), &old_owner);
        assert!(state.transcript.nodes()[1..]
            .iter()
            .all(|node| matches!(node.item, DisplayItem::Activity(_))));
    }

    #[test]
    fn activity_run_folds_only_after_markdown_and_only_above_threshold() {
        let mut within_threshold = TuiApp::default();
        append_activity_run(&mut within_threshold, 0, 6);
        within_threshold.transcript.append(markdown(), None);
        assert!(fold_counts(&transcript_presentations(&within_threshold)).is_empty());

        let mut long = TuiApp::default();
        append_activity_run(&mut long, 0, 7);
        assert!(
            fold_counts(&transcript_presentations(&long)).is_empty(),
            "a live trailing run stays expanded"
        );
        long.transcript.append(markdown(), None);
        let presentations = transcript_presentations(&long);
        assert_eq!(fold_counts(&presentations), vec![1]);
        assert_eq!(
            presentations[3],
            NodePresentation::ActivityFold { hidden: 1 }
        );
    }

    #[test]
    fn informational_activity_does_not_trigger_a_pending_fold() {
        let mut state = TuiApp::default();
        append_activity_run(&mut state, 0, 8);
        state.transcript.append(informational_activity(8), None);
        assert!(fold_counts(&transcript_presentations(&state)).is_empty());

        state.transcript.append(markdown(), None);
        let presentations = transcript_presentations(&state);
        assert_eq!(fold_counts(&presentations), vec![2]);
        assert_eq!(presentations[8], NodePresentation::Visible);
    }

    #[test]
    fn interruption_and_error_outcomes_trigger_pending_folds() {
        let mut interrupted = TuiApp::default();
        append_activity_run(&mut interrupted, 0, 7);
        interrupted.transcript.append(
            DisplayItem::Block(TranscriptBlock {
                id: DisplayId::event(9, "turn-outcome"),
                unit: None,
                content: "Interrupted".into(),
                format: TranscriptFormat::Plain,
                tone: DisplayTone::Warning,
                copy_source: "Interrupted".into(),
                streaming: false,
            }),
            None,
        );
        assert_eq!(
            fold_counts(&transcript_presentations(&interrupted)),
            vec![1]
        );

        let mut network_error = TuiApp::default();
        append_activity_run(&mut network_error, 0, 8);
        network_error.transcript.append(
            block("error", TranscriptFormat::Plain, DisplayTone::Error),
            None,
        );
        assert_eq!(
            fold_counts(&transcript_presentations(&network_error)),
            vec![2]
        );
    }

    #[test]
    fn ordinary_content_does_not_trigger_or_defer_a_fold_across_it() {
        let mut state = TuiApp::default();
        append_activity_run(&mut state, 0, 7);
        state.transcript.append(
            block("notice", TranscriptFormat::Plain, DisplayTone::Normal),
            None,
        );
        state.transcript.append(markdown(), None);
        assert!(fold_counts(&transcript_presentations(&state)).is_empty());
    }

    #[test]
    fn completed_runs_fold_independently_and_reading_expands_them() {
        let mut state = TuiApp::default();
        append_activity_run(&mut state, 0, 7);
        state.transcript.append(markdown(), None);
        append_activity_run(&mut state, 10, 8);
        state.transcript.append(
            block("error", TranscriptFormat::Plain, DisplayTone::Error),
            None,
        );

        assert_eq!(fold_counts(&transcript_presentations(&state)), vec![1, 2]);
        assert!(transcript_presentations_with_folding(&state, false)
            .iter()
            .all(|presentation| *presentation == NodePresentation::Visible));
    }

    #[test]
    fn hidden_reasoning_does_not_split_a_completed_activity_run() {
        let mut state = TuiApp::default();
        append_activity_run(&mut state, 0, 3);
        state.transcript.append(
            block("reasoning", TranscriptFormat::Reasoning, DisplayTone::Dim),
            None,
        );
        append_activity_run(&mut state, 3, 4);
        state.transcript.append(markdown(), None);

        let presentations = transcript_presentations(&state);
        assert_eq!(fold_counts(&presentations), vec![1]);
        assert_eq!(presentations[3], NodePresentation::Hidden);
        assert_eq!(
            presentations[4],
            NodePresentation::ActivityFold { hidden: 1 }
        );
    }
}
