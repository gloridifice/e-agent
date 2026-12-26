use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

use crate::{
    agent::{DelegatedStatus, DelegatedTask},
    theme::Theme,
};

pub(super) struct Strip<'a> {
    entries: Vec<&'a DelegatedTask>,
    hidden: usize,
    pub width: usize,
}

pub(super) fn fit<'a>(entries: &[&'a DelegatedTask], budget: usize) -> Strip<'a> {
    let mut strip = Strip {
        entries: Vec::new(),
        hidden: entries.len(),
        width: 0,
    };
    if entries.is_empty() || budget < 4 {
        return strip;
    }
    // Outer padding, square, inner space, and one separator between entries.
    let width = |e: &DelegatedTask| 3 + e.label.width();
    let total = 1 + entries.iter().copied().map(width).sum::<usize>();
    if total <= budget {
        strip.entries.extend(entries.iter().copied());
        strip.width = total;
        strip.hidden = 0;
    } else {
        strip.width = 3 + strip.hidden.ilog10() as usize + 1; // space, +N, space
        if strip.width > budget {
            strip.width = 0;
            return strip;
        }
        for running in [true, false] {
            for entry in entries.iter().copied().filter(|e| {
                matches!(
                    e.status,
                    DelegatedStatus::Running
                        | DelegatedStatus::Retrying
                        | DelegatedStatus::Watching
                ) == running
            }) {
                if strip.width + width(entry) <= budget {
                    strip.entries.push(entry);
                    strip.hidden -= 1;
                    strip.width += width(entry);
                }
            }
        }
        strip
            .entries
            .sort_by_key(|e| entries.iter().position(|x| x.slot == e.slot));
    }
    strip
}

impl Strip<'_> {
    pub fn line(&self, theme: &Theme, retry_frame: &'static str) -> Line<'_> {
        let mut spans = vec![Span::raw(" ")];
        for e in &self.entries {
            if e.status == DelegatedStatus::Retrying {
                spans.push(Span::styled(retry_frame, Style::default().fg(theme.err)));
                spans.push(Span::raw(" "));
            } else {
                spans.push(Span::styled(
                    match e.status {
                        DelegatedStatus::Watching => "◉ ",
                        DelegatedStatus::WatchQueued => "↩ ",
                        _ => "■ ",
                    },
                    Style::default().fg(theme.task_color(e.slot)),
                ));
            }
            let style = match e.status {
                DelegatedStatus::Running
                | DelegatedStatus::Retrying
                | DelegatedStatus::Watching => {
                    Style::default().fg(theme.fg).add_modifier(Modifier::BOLD)
                }
                DelegatedStatus::Done | DelegatedStatus::WatchQueued => {
                    Style::default().fg(theme.dim)
                }
                DelegatedStatus::Failed => Style::default()
                    .fg(theme.err)
                    .add_modifier(Modifier::UNDERLINED),
            };
            spans.extend([Span::styled(e.label.as_str(), style), Span::raw(" ")]);
        }
        if self.hidden > 0 {
            spans.push(Span::styled(
                format!("+{} ", self.hidden),
                Style::default().fg(theme.dim),
            ));
        }
        Line::from(spans)
    }
}
