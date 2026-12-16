use super::*;
use crate::{
    input_page::picker::{Column, ModelPicker},
    model_picker::{ModelDiscovery, ModelRouteTarget},
};
use ratatui::{style::Color, widgets::Wrap};
use unicode_width::UnicodeWidthStr;

const INFO_ROWS: u16 = 2;

pub(super) fn preferred_body_rows(page: &ModelPicker) -> usize {
    page.list_rows() + usize::from(INFO_ROWS)
}

pub(super) fn render_picker(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    page: &ModelPicker,
    config: &crate::Config,
    theme: &Theme,
) {
    let regions = input_page_shell(frame, area, theme);
    let tr = |key| crate::i18n::tr(config.language, key);
    let title = if page.show_providers() {
        tr("input_page.picker.three_columns")
    } else {
        tr("input_page.picker.two_columns")
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("❯ ", Style::default().fg(theme.input.hint.fg)),
            Span::styled("/model  ", Style::default().fg(theme.fg)),
            Span::styled(safe_label(&title), Style::default().fg(theme.dim)),
        ])),
        regions.header,
    );

    let info_height = regions.body.height.saturating_sub(1).min(INFO_ROWS);
    let rows =
        Layout::vertical([Constraint::Min(0), Constraint::Length(info_height)]).split(regions.body);
    let agent_width = if page.show_providers() {
        rows[0].width / 4
    } else {
        rows[0].width / 3
    }
    .clamp(1, 17);
    let provider_width = (rows[0].width / 3).clamp(1, 28);
    let columns = if page.show_providers() {
        Layout::horizontal([
            Constraint::Length(agent_width),
            Constraint::Length(1),
            Constraint::Length(provider_width),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(rows[0])
    } else {
        Layout::horizontal([
            Constraint::Length(agent_width),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(rows[0])
    };
    if page.backends.is_empty() {
        frame.render_widget(
            Paragraph::new(tr("input_page.picker.no_agents")),
            regions.body,
        );
        return;
    }
    let agent_index = page
        .backends
        .iter()
        .position(|id| *id == page.backend)
        .unwrap_or(0);
    render_list(
        frame,
        columns[0],
        theme,
        page.backends.len(),
        agent_index,
        |index| {
            let backend = page.backends[index];
            let selected = backend == page.current_backend;
            let browsed = backend == page.backend;
            let focused = browsed && page.column == Column::Agent;
            let style = browse_style(theme, browsed, focused, selected);
            let dot = match page.status(backend) {
                ModelDiscovery::Checking | ModelDiscovery::Cached { .. } => Color::Gray,
                ModelDiscovery::Unavailable { .. } => theme.err,
                ModelDiscovery::Available { .. } => theme.ok,
            };
            let width = usize::from(columns[0].width);
            let prefix = match width {
                0 | 1 => "",
                2 if focused => "›",
                2 => " ",
                _ => cursor(focused),
            };
            let name = label(
                backend.display_name(),
                width.saturating_sub(prefix.width() + 2),
            );
            let padding = width.saturating_sub(prefix.width() + name.width() + 1);
            Line::from(vec![
                Span::styled(prefix, style),
                Span::styled(name, style),
                Span::raw(" ".repeat(padding)),
                Span::styled("•", Style::default().fg(dot)),
            ])
        },
    );

    if page.show_providers() {
        let selected_index = page
            .providers
            .iter()
            .position(|p| Some(&p.id) == page.provider.as_ref())
            .unwrap_or(0);
        render_list(
            frame,
            columns[2],
            theme,
            page.providers.len(),
            selected_index,
            |index| {
                let p = &page.providers[index];
                let browsed = Some(&p.id) == page.provider.as_ref();
                let focused = browsed && page.column == Column::Provider;
                let style = browse_style(theme, browsed, focused, false);
                choice_row(&p.name, columns[2].width, focused, style)
            },
        );
    }
    for separator in columns
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|area| area.width > 0)
    {
        for y in rows[0].y..rows[0].bottom() {
            if let Some(cell) = frame.buffer_mut().cell_mut(Position::new(separator.x, y)) {
                cell.set_symbol("│").set_fg(theme.diff.separator.fg);
            }
        }
    }
    let model_area = columns[columns.len() - 1];
    {
        let models = page.models();
        let offset = usize::from(page.has_backend_default());
        let index = models
            .iter()
            .position(|m| Some(&m.id) == page.model.as_ref())
            .map_or(0, |i| i + offset);
        let provider = page.provider.as_deref().unwrap_or_default();
        render_list(
            frame,
            model_area,
            theme,
            models.len() + offset,
            index,
            |i| {
                let Some(model) = i.checked_sub(offset).and_then(|i| models.get(i)) else {
                    let selected = page.backend == page.current_backend
                        && page.current_target == Some(ModelRouteTarget::BackendDefault);
                    let focused = page.column == Column::Model && page.backend_default();
                    return choice_row(
                        &tr("input_page.picker.backend_default"),
                        model_area.width,
                        focused,
                        input_page_item_style(theme, focused, selected),
                    );
                };
                let selected = page.backend == page.current_backend
                    && matches!(&page.current_target, Some(ModelRouteTarget::Exact(route)) if route.provider == provider && route.model == model.id);
                let focused =
                    page.column == Column::Model && Some(&model.id) == page.model.as_ref();
                let style = input_page_item_style(theme, focused, selected);
                let mark = config
                    .route_letter(page.backend, provider, &model.id)
                    .filter(|&letter| {
                        config
                            .key_mapping
                            .model_letter_available_in(KeyScope::PageModel, letter)
                    })
                    .map(|letter| format!(" [{letter}]"))
                    .unwrap_or_default();
                let text_width = usize::from(model_area.width).saturating_sub(2 + mark.width());
                let startup = if config.startup_model.route()
                    == Some((page.backend, provider, model.id.as_str()))
                {
                    label(
                        &format!(" {}", tr("input_page.picker.startup_model")),
                        text_width.saturating_sub(1),
                    )
                } else {
                    String::new()
                };
                let text_width = text_width.saturating_sub(startup.width());
                let effort = config
                    .route_effort(page.backend, provider, model)
                    .map(|effort| label(&format!(" {effort}"), text_width.saturating_sub(1)))
                    .unwrap_or_default();
                let name_width = text_width.saturating_sub(effort.width());
                Line::from(vec![
                    Span::styled(cursor(focused), style),
                    Span::styled(label(&model.name, name_width), style),
                    Span::styled(effort, Style::default().fg(theme.activity.label.fg)),
                    Span::styled(startup, Style::default().fg(theme.ok)),
                    Span::styled(mark, Style::default().fg(theme.dim)),
                ])
            },
        );
    }

    let (status, detail) = match page.status(page.backend) {
        ModelDiscovery::Checking => ("input_page.picker.checking", None),
        ModelDiscovery::Available { note, .. } => (
            if page.providers.is_empty() {
                "input_page.picker.no_catalog"
            } else {
                "input_page.picker.available"
            },
            note.as_deref(),
        ),
        ModelDiscovery::Cached { refresh_error, .. } => (
            if refresh_error.is_some() {
                "input_page.picker.cached_failed"
            } else {
                "input_page.picker.cached"
            },
            refresh_error.as_deref(),
        ),
        ModelDiscovery::Unavailable { reason } => {
            ("input_page.picker.unavailable", Some(reason.as_str()))
        }
    };
    let current = if page.current_backend == page.backend {
        format!(" {}", tr("input_page.picker.next_send"))
    } else {
        String::new()
    };
    let mut explanation = format!("{}{current} · {}", page.backend.display_name(), tr(status));
    if let Some(note) = detail.filter(|note| !note.is_empty()) {
        explanation.push_str(": ");
        explanation.push_str(&safe_label(note));
    }
    if let (Column::Model, Some(provider), Some(model)) = (page.column, &page.provider, &page.model)
    {
        let available = usize::from(rows[1].width);
        explanation = label(&explanation, available);
        explanation.push('\n');
        explanation.push_str(&safe_label(&format!("{provider}/{model}")));
    }
    frame.render_widget(
        Paragraph::new(explanation)
            .wrap(Wrap { trim: true })
            .style(Style::default().fg(theme.dim)),
        rows[1],
    );
    let hint = page_key_hints(config, KeyScope::Page);
    let startup = if page.backend != e_runtime::BackendId::Dsh {
        crate::help::key_hints(
            config,
            KeyScope::PageModel,
            &[KeyAction::ToggleStartupModel],
        )
    } else {
        String::new()
    };
    let hint = format!("{hint}   {startup}   {}", tr("input_page.model.marks_hint"));
    frame.render_widget(
        Paragraph::new(hint).style(Style::default().fg(theme.dim)),
        regions.footer,
    );
}

fn safe_label(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn label(value: &str, width: usize) -> String {
    if width == 0 {
        String::new()
    } else {
        trim_to_width(&safe_label(value), width)
    }
}

fn render_list(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    theme: &Theme,
    count: usize,
    index: usize,
    row: impl FnMut(usize) -> Line<'static>,
) {
    let visible = usize::from(area.height);
    let can_show_more = visible >= 2 && area.width >= 3;
    let cursor_limit = visible.saturating_sub(1 + usize::from(can_show_more));
    let start = index
        .saturating_sub(cursor_limit)
        .min(count.saturating_sub(visible));
    let end = (start + visible).min(count);
    let more = can_show_more && end < count;
    let mut lines: Vec<_> = (start..end - usize::from(more)).map(row).collect();
    if more {
        let marker = if area.width >= 5 { "  ..." } else { "..." };
        lines.push(Line::styled(marker, Style::default().fg(theme.dim)));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn cursor(focused: bool) -> &'static str {
    if focused {
        "› "
    } else {
        "  "
    }
}

fn choice_row(name: &str, width: u16, focused: bool, style: Style) -> Line<'static> {
    Line::from(vec![
        Span::styled(cursor(focused), style),
        Span::styled(label(name, usize::from(width.saturating_sub(2))), style),
    ])
}

fn browse_style(theme: &Theme, browsed: bool, focused: bool, selected: bool) -> Style {
    if browsed && !focused && !selected {
        Style::default().fg(theme.ok)
    } else {
        input_page_item_style(theme, focused, selected)
    }
}
