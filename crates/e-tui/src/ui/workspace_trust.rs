use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use ratatui::{
    layout::Rect,
    text::Line,
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::{i18n::tr, wrap::wrap_text, Config, Theme};

#[derive(Default)]
pub struct WorkspaceTrustView {
    offset: usize,
    max_offset: usize,
    visible: usize,
}

impl WorkspaceTrustView {
    pub fn render(
        &mut self,
        frame: &mut Frame<'_>,
        workspace: &str,
        config: &Config,
        theme: &Theme,
    ) {
        let language = config.language;
        let area = frame.area();
        let width = area.width.min(86);
        let height = area.height.min(24);
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        super::suppress_graphics(rect);
        frame.render_widget(Clear, rect);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(tr(language, "workspace_trust.title"))
            .style(theme.surface.base.style());
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        self.visible = 0;
        if inner.width < 2 {
            return;
        }
        let width = usize::from(inner.width);
        let controls = wrap_text(&tr(language, "workspace_trust.actions"), width);
        let controls_height = controls.len().min(usize::from(inner.height)) as u16;
        let body = Rect {
            height: inner.height - controls_height,
            ..inner
        };
        let footer = Rect {
            y: body.bottom(),
            height: controls_height,
            ..inner
        };
        frame.render_widget(
            Paragraph::new(controls.into_iter().map(Line::from).collect::<Vec<_>>()),
            footer,
        );
        let mut lines = wrap_text(&tr(language, "workspace_trust.warning"), width);
        lines.push(String::new());
        lines.extend(path_rows(workspace, width));
        self.visible = usize::from(body.height);
        self.max_offset = lines.len().saturating_sub(self.visible);
        self.offset = self.offset.min(self.max_offset);
        frame.render_widget(
            Paragraph::new(
                lines
                    .into_iter()
                    .skip(self.offset)
                    .take(self.visible)
                    .map(Line::from)
                    .collect::<Vec<_>>(),
            ),
            body,
        );
    }

    pub fn input(&mut self, event: Event) -> Option<bool> {
        let page = self.visible.saturating_sub(1).max(1);
        let down = match event {
            Event::Key(key)
                if key.kind == KeyEventKind::Press
                    && ((key.code == KeyCode::Char('T')
                        && (key.modifiers - KeyModifiers::SHIFT).is_empty())
                        || (key.code == KeyCode::Char('t')
                            && key.modifiers == KeyModifiers::SHIFT))
                    && self.visible > 0 =>
            {
                return Some(true)
            }
            Event::Key(key) if key.kind != KeyEventKind::Release && key.modifiers.is_empty() => {
                match key.code {
                    KeyCode::Enter | KeyCode::Esc if key.kind == KeyEventKind::Press => {
                        return Some(false)
                    }
                    KeyCode::Up => {
                        self.offset = self.offset.saturating_sub(1);
                        return None;
                    }
                    KeyCode::PageUp => {
                        self.offset = self.offset.saturating_sub(page);
                        return None;
                    }
                    KeyCode::Home => {
                        self.offset = 0;
                        return None;
                    }
                    KeyCode::Down => 1,
                    KeyCode::PageDown => page,
                    KeyCode::End => self.max_offset,
                    _ => return None,
                }
            }
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::ScrollUp => {
                self.offset = self.offset.saturating_sub(3);
                return None;
            }
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::ScrollDown => 3,
            _ => return None,
        };
        self.offset = self.offset.saturating_add(down).min(self.max_offset);
        None
    }
}

fn path_rows(path: &str, width: usize) -> impl Iterator<Item = String> + '_ {
    let mut start = 0;
    let mut cells: usize = 0;
    path.grapheme_indices(true)
        .chain(std::iter::once((path.len(), "")))
        .filter_map(move |(offset, cluster)| {
            let next = cluster.width();
            let row = (cells + next > width || offset == path.len()).then(|| {
                let row = &path[start..offset];
                start = offset;
                cells = 0;
                row.to_owned()
            });
            cells += next;
            row
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn workspace_trust_reviews_long_literal_paths_and_defaults_to_cancel() {
        let prompt = format!("C:\\庭園\\{}\\最后目录", "道路 with spaces\\".repeat(24));
        let mut view = WorkspaceTrustView::default();
        let key = |code, modifiers| Event::Key(KeyEvent::new(code, modifiers));
        let plain = KeyModifiers::NONE;
        let deliberate = || key(KeyCode::Char('T'), KeyModifiers::SHIFT);
        assert_eq!(
            view.input(deliberate()),
            None,
            "no affirmative action before a review is visible"
        );
        let mut terminal = Terminal::new(TestBackend::new(44, 13)).unwrap();
        let config = Config::default();
        let theme = config.theme();
        let draw = |terminal: &mut Terminal<TestBackend>, view: &mut WorkspaceTrustView| {
            terminal
                .draw(|frame| view.render(frame, &prompt, &config, &theme))
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
                .replace(' ', "")
        };
        let first = draw(&mut terminal, &mut view);
        assert!(first.contains("Cursorcanreadfilesandexecutecode"));
        assert!(!first.contains("最后目录"));
        assert_eq!(view.input(key(KeyCode::End, plain)), None);
        let last = draw(&mut terminal, &mut view);
        assert_eq!(
            last.chars()
                .filter(|&c| "最后目录".contains(c))
                .collect::<String>(),
            "最后目录"
        );
        assert_eq!(view.input(key(KeyCode::Char('t'), plain)), None);
        assert_eq!(view.input(key(KeyCode::Enter, plain)), Some(false));
        assert_eq!(view.input(key(KeyCode::Esc, plain)), Some(false));
        assert_eq!(view.input(deliberate()), Some(true));
    }
}
