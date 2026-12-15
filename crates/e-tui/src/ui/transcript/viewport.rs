//! Visible transcript row materialization and viewport painting.

use super::refresh_transcript_cache;
use super::*;

#[allow(clippy::too_many_arguments)] // Internal implementation mirrors the public viewport contract.
pub(super) fn render_transcript_impl(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    state: &mut TuiApp,
    scroll: &mut ScrollState,
    theme: &Theme,
    bottom_rows: usize,
    allow_response_indicator: bool,
) -> usize {
    let screen_height = area.height as usize;
    let width = area.width as usize;
    if let Some(draft) = state
        .session
        .new_conversation
        .as_ref()
        .filter(|draft| state.shell.draft_ids.is_empty() || draft.pending_input.is_some())
    {
        let cards: Vec<_> = draft
            .pending_card
            .iter()
            .cloned()
            .flat_map(|card| {
                let message = draft.pending_input.as_ref().and_then(|prompt| {
                    crate::runtime::RuntimeState::submission_message_card(prompt, &card)
                });
                std::iter::once(card).chain(message)
            })
            .collect();
        for card in &cards {
            if matches!(card.role, CardRole::User | CardRole::Attachment) {
                let (_, content_width) =
                    crate::transcript_layout::user_message_geometry(card, width);
                let options = crate::render::transcript_options(&state.config, content_width);
                state
                    .render
                    .markdown_layout
                    .materialize_card(card, theme, &options);
            }
        }
        let bottom_rows = bottom_rows.min(screen_height);
        let bottom_y = if bottom_rows == 0 {
            screen_height
        } else {
            screen_height.saturating_sub(bottom_rows).max(1)
        };
        let mut display: Vec<_> = cards
            .into_iter()
            .map(DisplayItem::Card)
            .filter(|item| !hidden_image_content(item, state))
            .flat_map(|item| display_item_lines(&item, state, width))
            .collect();
        if let Some(notice) = &draft.notice {
            display
                .push(Line::from(Span::styled(notice.clone(), theme.log.warning.style())).into());
        }
        display.truncate(bottom_y);
        for (index, row) in display.iter().enumerate() {
            state.render.selection_layout.push_transcript(
                area.x,
                area.y + index as u16,
                area.width,
                row,
            );
        }
        frame.render_widget(
            Paragraph::new(Text::from(
                display.into_iter().map(|row| row.line).collect::<Vec<_>>(),
            ))
            .style(Style::default().fg(theme.fg)),
            area,
        );
        if state.reading.is_some() {
            state.rebuild_reading_model();
        }
        return bottom_y;
    }
    let picture_layout = crate::math_graphics::picture_layout();
    let picture_workspace = if picture_layout.is_some() {
        state.session.session_cwd.as_deref()
    } else {
        None
    };
    let picture_height = if picture_workspace.is_some() {
        (area
            .height
            .saturating_sub(bottom_rows.min(screen_height) as u16)
            / 2)
        .min(12)
    } else {
        0
    };
    let cache = &mut state.render.transcript_cache;
    if cache.picture_layout != picture_layout {
        if picture_layout.as_ref().is_some_and(|layout| {
            cache.pictures.values().flatten().any(|tile| {
                tile.single_max_rows.is_some_and(|max| {
                    layout.rows(&tile.source, tile.rect.width, max) != tile.rect.height
                })
            })
        }) {
            cache.invalidate();
        }
        cache.picture_layout = picture_layout;
    }
    if cache.picture_height != picture_height
        || cache.picture_workspace.as_deref() != picture_workspace
    {
        cache.picture_height = picture_height;
        cache.picture_workspace = picture_workspace.map(std::sync::Arc::from);
        cache.invalidate();
    }
    let replacement = cache.replacement_anchor.take();
    let anchor = if scroll.follow {
        None
    } else {
        replacement.or_else(|| {
            if state.reading.is_some() {
                None
            } else {
                cache.anchor(scroll.offset, false)
            }
        })
    };
    refresh_transcript_cache(state, width);
    state
        .render
        .transcript_cache
        .ensure_layout(width, wrapped_rows);
    if state.reading.is_some() {
        state.rebuild_reading_model();
    }
    if let Some(anchor) = anchor {
        scroll.offset = anchor.restore(state).unwrap_or_default();
    }
    state.reconcile_reading_layout_anchor(scroll);
    let len = state.render.transcript_cache.layout.total_rows();
    let bottom_rows = bottom_rows.min(screen_height);
    let follow = scroll.follow;
    let show_hint = !follow && scroll.offset == 0;
    let attached = state.shell.active.as_ref().and_then(|id| {
        let node = state.transcript.get(id)?;
        if state.session.new_conversation.is_some() && !state.shell.draft_ids.contains(id) {
            return None;
        }
        display_item_lines(&node.item, state, width)
            .into_iter()
            .next()
    });
    // The running command owns a viewport row, not a second transcript node.
    let attached_rows = usize::from(attached.is_some());
    let bottom_y = if bottom_rows == 0 {
        screen_height
    } else if follow {
        screen_height.saturating_sub(bottom_rows).max(1)
    } else {
        len.saturating_sub(scroll.offset)
            .saturating_add(attached_rows)
            .min(screen_height)
    };
    let content_height = bottom_y.saturating_sub(attached_rows);
    let indicator = state.response_indicator_key().filter(|_| {
        allow_response_indicator && follow && content_height > 0 && width > ACTIVITY_RIGHT_PAD + 2
    });
    let show_response_indicator = indicator.is_some();
    // Consecutive activities share no separator. Omit only the cached tail gap
    // from this live viewport; scrollback and message provenance still own it.
    let join_activity = show_response_indicator
        && state
            .render
            .transcript_cache
            .message_ranges
            .iter()
            .zip(state.transcript.nodes())
            .rev()
            .find_map(|(range, node)| range.map(|r| r.owns_gap && node.item.is_activity()))
            .unwrap_or(false);
    let len = len.saturating_sub(usize::from(join_activity));
    let response_rows = if show_response_indicator {
        content_height.min(2)
    } else {
        0
    };
    let transcript_height = content_height - response_rows;
    let available = transcript_height.saturating_sub(usize::from(show_hint));
    let start = if follow {
        len.saturating_sub(transcript_height)
    } else {
        scroll.offset.min(len.saturating_sub(1))
    };
    scroll.offset = start;
    let end = start.saturating_add(available).min(len);
    let (mut base_index, _) = state.render.transcript_cache.layout.locate(start);
    let first_base = base_index;
    let mut display: Vec<Line<'static>> = Vec::with_capacity(available);
    let visual_row_offset = usize::from(show_hint);
    let reading_rows = state
        .reading
        .as_ref()
        .and_then(|reading| state.reading_layout.block(&reading.block_cursor))
        .map(|block| &block.rows);
    let mut reading_rail_rows = Vec::new();
    while base_index < state.render.transcript_cache.lines.len() && display.len() < available {
        let base_start = state.render.transcript_cache.layout.prefix[base_index];
        let mut source = LayoutLine::from(state.render.transcript_cache.lines[base_index].clone());
        if let Some(copy) = state.render.transcript_cache.copy_rows.get(base_index) {
            source.copy = copy.clone();
        }
        let wrapped = source.wrap(width);
        for (row_index, mut row) in wrapped.into_iter().enumerate() {
            let global_row = base_start + row_index;
            if global_row < start {
                continue;
            }
            if global_row >= end {
                break;
            }
            if reading_rows.is_some_and(|rows| rows.contains(&global_row)) {
                // A line-level Night background leaves explicit span-local
                // backgrounds (inline code, diff chips) authoritative.
                row.line = row.line.patch_style(Style::default().bg(theme.bg));
                reading_rail_rows.push(display.len() + visual_row_offset);
            }
            // Only an explicit row-level background makes a solid row.
            // Span backgrounds (notably inline-code chips) must stay local;
            // treating any span bg as a row fill leaks that color through the
            // source separator and every trailing terminal cell.
            if let Some(bg) = row.line.style.bg {
                let used = row.line.width();
                if used < width {
                    row.line.push_span(Span::styled(
                        " ".repeat(width - used),
                        Style::default().fg(theme.fg).bg(bg),
                    ));
                }
            }
            state.render.selection_layout.push_transcript(
                area.x,
                area.y + (display.len() + visual_row_offset) as u16,
                area.width,
                &row,
            );
            display.push(row.line);
        }
        base_index += 1;
    }
    state
        .render
        .transcript_cache
        .record_materialized_rows(display.len());
    // Lazy scroll-back hint at the top of the transcript (display-only).
    if show_hint {
        let hint = if state.session.history_loading {
            crate::i18n::tr(state.config.language, "transcript.history_loading")
        } else if state.session.history_exhausted {
            crate::i18n::tr(state.config.language, "transcript.history_exhausted")
        } else {
            crate::i18n::tr(state.config.language, "transcript.history_load_hint")
        };
        display.insert(
            0,
            Line::from(Span::styled(hint, Style::default().fg(theme.dim))),
        );
    }
    // In combined mode the bottom stack owns the rows below `bottom_y`, so the
    // transcript/hint paragraph must never paint into that area.
    display.truncate(transcript_height);
    if let Some(key) = indicator {
        let row = ActivityRow::root(
            crate::display::DisplayId::correlated("presentation", "responding"),
            crate::i18n::tr(state.config.language, key),
        );
        state
            .render
            .selection_layout
            .excluded
            .push(crate::mouse_selection::SelectionCellRange {
                x: area.x,
                y: area.y + display.len() as u16,
                width: area.width,
            });
        display.push(sweeping_activity_line(&row, state, width));
    }
    let paragraph = Paragraph::new(Text::from(display)).style(Style::default().fg(theme.fg));
    frame.render_widget(paragraph, area);
    if crate::math_graphics::enabled() && first_base < base_index {
        let body = ratatui::layout::Rect::new(area.x, area.y, area.width, content_height as u16);
        let cache = &state.render.transcript_cache;
        for (&base, image) in cache.math_images.range(first_base..base_index) {
            let first = cache.layout.prefix[base];
            let height = usize::from(image.height);
            if first < start
                || first + height > end
                || cache.layout.prefix.get(base + height) != Some(&(first + height))
            {
                continue;
            }
            if let Some(rect) = image.area(body, first - start + visual_row_offset) {
                crate::math_graphics::offer(image, rect, frame.buffer_mut());
            }
        }
    }
    if state.render.transcript_cache.picture_layout.is_some() && first_base < base_index {
        let cache = &state.render.transcript_cache;
        for (&base, pictures) in cache.pictures.range(first_base..base_index) {
            let row = cache.layout.prefix[base];
            if row < start {
                continue;
            }
            for picture in pictures {
                let rect = picture.rect;
                let height = usize::from(rect.height);
                if row + height <= end
                    && cache.layout.prefix.get(base + height) == Some(&(row + height))
                {
                    let screen = ratatui::layout::Rect::new(
                        area.x + rect.x,
                        area.y + (row - start + visual_row_offset) as u16,
                        rect.width,
                        rect.height,
                    );
                    crate::math_graphics::offer_picture(
                        &picture.source,
                        picture.single_max_rows,
                        screen,
                        frame.buffer_mut(),
                    );
                }
            }
        }
    }
    if let Some(line) = attached.filter(|_| bottom_y > 0) {
        frame.render_widget(
            Paragraph::new(line.line),
            ratatui::layout::Rect::new(area.x, area.y + bottom_y as u16 - 1, area.width, 1),
        );
    }
    if area.x > 0 {
        let rail_x = area.x - 1;
        let buffer = frame.buffer_mut();
        for row in reading_rail_rows {
            let y = area.y.saturating_add(row as u16);
            if y < area.y.saturating_add(area.height) {
                buffer[(rail_x, y)]
                    .set_symbol("│")
                    .set_fg(theme.overlay.border.fg)
                    .set_bg(theme.bg);
            }
        }
    }
    bottom_y
}
