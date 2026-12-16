use super::*;
use crate::input_page::EffortPage;

pub(super) fn render_effort_page(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    page: &EffortPage,
    focus: &crate::input_page::FocusState,
    viewport: &mut crate::input_page::ViewportState,
    theme: &Theme,
    config: &crate::Config,
) {
    let language = config.language;
    let mut regions = input_page_shell(frame, area, theme);
    regions.body.height = regions.body.height.saturating_sub(1);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("❯ ", Style::default().fg(theme.input.hint.fg)),
            Span::styled("/effort", Style::default().fg(theme.fg)),
            Span::styled(
                format!("  {}", crate::i18n::tr(language, "input_page.effort.title")),
                Style::default().fg(theme.dim),
            ),
        ])),
        regions.header,
    );
    if page.loading {
        frame.render_widget(
            Paragraph::new(crate::i18n::tr(language, "input_page.effort.loading"))
                .style(Style::default().fg(theme.dim)),
            regions.body,
        );
    } else if page.unavailable || page.efforts.is_empty() {
        frame.render_widget(
            Paragraph::new(crate::i18n::tr(language, "input_page.effort.unavailable"))
                .style(Style::default().fg(theme.dim)),
            regions.body,
        );
    } else {
        let show_default = page.shows_current_default();
        let visible = (regions.body.height as usize).saturating_sub(usize::from(show_default));
        let focus_index = focus.current.as_ref().and_then(|id| {
            id.0.strip_prefix("effort:").and_then(|effort_id| {
                page.efforts
                    .iter()
                    .position(|effort| effort.id == effort_id)
            })
        });
        if let Some(index) = focus_index {
            viewport.ensure_visible(index, visible, page.efforts.len());
        }
        let explicit = page
            .current
            .as_ref()
            .and_then(|current| current.reasoning_effort.as_deref());
        let mut rows = Vec::new();
        for effort in page.efforts.iter().skip(viewport.start).take(visible) {
            let id = FocusId::new(format!("effort:{}", effort.id));
            let selected = explicit == Some(effort.id.as_str());
            let style = input_page_item_style(theme, focus.is(&id), selected);
            let default =
                explicit.is_none() && page.default_effort.as_deref() == Some(effort.id.as_str());
            let mut label = effort.name.clone();
            if default {
                label.push_str(&crate::i18n::tr(language, "input_page.effort.default"));
            }
            if page.backend == Some(e_runtime::BackendId::Codex) && effort.id == "persistent" {
                label.push_str("  ∞ ");
                label.push_str(&crate::i18n::tr(language, "input_page.effort.long_tasks"));
            }
            rows.push(Line::from(vec![
                Span::styled(if selected { "● " } else { "○ " }, style),
                Span::styled(
                    trim_to_width(&label, regions.body.width.saturating_sub(2) as usize),
                    style,
                ),
            ]));
        }
        if show_default {
            rows.insert(
                0,
                Line::from(Span::styled(
                    crate::i18n::tr(language, "input_page.effort.current_default"),
                    Style::default().fg(theme.dim),
                )),
            );
        }
        frame.render_widget(Paragraph::new(rows), regions.body);
    }
    frame.render_widget(
        Paragraph::new(page_key_hints(config, KeyScope::Page))
            .style(Style::default().fg(theme.dim)),
        regions.footer,
    );
}
