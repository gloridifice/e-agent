use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use ratatui::layout::Rect;

use crate::{i18n::Language, PointerEvent, SelectionFrame, UiAction};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    Link(Arc<str>),
    ClosePanes,
}

impl Target {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Link(a), Self::Link(b)) => Arc::ptr_eq(a, b),
            (Self::ClosePanes, Self::ClosePanes) => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub enum FileOpenerAction {
    Open { destination: Arc<str>, cwd: String },
    ClosePrompt,
}

#[derive(Clone, Copy)]
pub enum Prompt {
    Editor { selected: usize },
    Close { count: usize },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Editor(crate::file_opener::Editor),
    Close,
    Cancel,
}

#[derive(Default)]
pub struct PromptHits(Vec<(Rect, Decision)>);

impl PromptHits {
    pub fn hit(&self, column: u16, row: u16) -> Option<(Rect, Decision)> {
        self.0
            .iter()
            .copied()
            .find(|(rect, _)| rect.contains((column, row).into()))
    }
}

impl Prompt {
    pub fn editor() -> Self {
        Self::Editor { selected: 0 }
    }

    pub fn key(
        &mut self,
        key: crossterm::event::KeyEvent,
        mapping: &crate::key_mapping::KeyMapping,
    ) -> Option<Decision> {
        use crate::key_mapping::{Action, Scope};
        use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
        if key.kind == KeyEventKind::Release {
            return None;
        }
        match self {
            Self::Editor { selected } => {
                let editors = crate::file_opener::Editor::ALL;
                match mapping.resolve(Scope::Page, &key) {
                    Some(Action::MoveUp) => *selected = selected.saturating_sub(1),
                    Some(Action::MoveDown) => *selected = (*selected + 1).min(editors.len()),
                    Some(Action::Confirm) => {
                        return Some(
                            editors
                                .get(*selected)
                                .copied()
                                .map_or(Decision::Cancel, Decision::Editor),
                        )
                    }
                    Some(Action::Back | Action::Close) => return Some(Decision::Cancel),
                    _ if key.code == KeyCode::Esc => return Some(Decision::Cancel),
                    _ => {}
                }
                None
            }
            Self::Close { .. } => match key.code {
                KeyCode::Esc | KeyCode::Enter => Some(Decision::Cancel),
                KeyCode::Char('n' | 'N') if (key.modifiers - KeyModifiers::SHIFT).is_empty() => {
                    Some(Decision::Cancel)
                }
                KeyCode::Char('y' | 'Y') if (key.modifiers - KeyModifiers::SHIFT).is_empty() => {
                    Some(Decision::Close)
                }
                _ => None,
            },
        }
    }

    pub fn render(
        self,
        frame: &mut ratatui::Frame,
        theme: &crate::Theme,
        language: Language,
    ) -> PromptHits {
        use crate::{
            file_opener::Editor,
            i18n::{tr, tr_args},
        };
        use ratatui::{
            style::Modifier,
            text::Line,
            widgets::{Block, Borders, Clear},
        };

        let area = frame.area();
        let (title, height) = match self {
            Self::Editor { .. } => ("file_opener.editor_title", Editor::ALL.len() as u16 + 3),
            Self::Close { .. } => ("file_opener.close_title", 5),
        };
        let width = area.width.min(52);
        let height = area.height.min(height);
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let base = theme.surface.base.style();
        let accent = theme.activity.label.style();
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" {} ", tr(language, title)))
            .style(base);
        let body = block.inner(rect);
        crate::math_graphics::suppress(rect);
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);

        let mut hits = PromptHits::default();
        if body.width == 0 || body.height == 0 {
            return hits;
        }
        let row_at = |row| Rect {
            y: body.y + row,
            height: 1,
            ..body
        };
        match self {
            Self::Editor { selected } if body.width >= 4 => {
                let editors = Editor::ALL;
                let visible = usize::from(body.height);
                let first = selected
                    .saturating_sub(visible.saturating_sub(2))
                    .min(editors.len() + 1 - visible);
                for row in 0..visible {
                    let index = if visible == 1 {
                        selected
                    } else if row == visible - 1 {
                        editors.len()
                    } else {
                        first + row
                    };
                    let (label, decision) = match editors.get(index).copied() {
                        Some(editor) => (editor.label().to_owned(), Decision::Editor(editor)),
                        None => (tr(language, "common.cancel"), Decision::Cancel),
                    };
                    let (prefix, style) = if index == selected {
                        ("› ", accent)
                    } else {
                        ("  ", base)
                    };
                    let row = row_at(row as u16);
                    frame.render_widget(Line::styled(format!("{prefix}{label}"), style), row);
                    hits.0.push((row, decision));
                }
            }
            Self::Editor { .. } => {}
            Self::Close { count } => {
                let question = Line::styled(
                    tr_args(
                        language,
                        "file_opener.close_count",
                        &[("count", count.to_string())],
                    ),
                    base,
                );
                let warning = Line::styled(tr(language, "file_opener.close_warning"), base);
                let width = usize::from(body.width);
                let review_visible =
                    body.height >= 3 && question.width() <= width && warning.width() <= width;
                if body.height >= 2 {
                    frame.render_widget(question, row_at(0));
                }
                if body.height >= 3 {
                    frame.render_widget(warning, row_at(1));
                }
                let buttons = row_at(body.height - 1);
                let no = Line::styled(
                    tr(language, "file_opener.close_no"),
                    accent.add_modifier(Modifier::BOLD),
                );
                if no.width() <= width {
                    let no_area = Rect {
                        width: no.width() as u16,
                        ..buttons
                    };
                    frame.render_widget(no, no_area);
                    hits.0.push((no_area, Decision::Cancel));
                    let yes = Line::styled(tr(language, "file_opener.close_yes"), base);
                    let offset = usize::from(no_area.width) + 2;
                    if review_visible && offset + yes.width() <= width {
                        let yes_area = Rect {
                            x: buttons.x + offset as u16,
                            width: yes.width() as u16,
                            ..buttons
                        };
                        frame.render_widget(yes, yes_area);
                        hits.0.push((yes_area, Decision::Close));
                    }
                }
            }
        }
        hits
    }
}

struct Press {
    column: u16,
    row: u16,
    epoch: u64,
    target: Target,
    double: bool,
}

#[derive(Default)]
pub(crate) struct Gesture {
    press: Option<Press>,
    pending: Option<(Instant, u64, Arc<str>)>,
}

impl Gesture {
    pub fn cancel(&mut self) {
        *self = Self::default();
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|(at, _, _)| *at)
    }

    pub fn tick(&mut self, now: Instant, context: u64) -> Option<UiAction> {
        let (at, captured, _) = self.pending.as_ref()?;
        if *captured != context {
            self.pending = None;
            return None;
        }
        if *at > now {
            return None;
        }
        self.take_copy()
    }

    fn take_copy(&mut self) -> Option<UiAction> {
        self.pending
            .take()
            .map(|(_, _, target)| UiAction::WriteClipboard(target.to_string()))
    }

    pub fn pointer(
        &mut self,
        pointer: PointerEvent,
        frame: &SelectionFrame,
        context: u64,
        cwd: &str,
        now: Instant,
    ) -> Vec<UiAction> {
        let mut effects: Vec<_> = self.tick(now, context).into_iter().collect();
        let open = |destination| {
            UiAction::FileOpener(FileOpenerAction::Open {
                destination,
                cwd: cwd.to_owned(),
            })
        };
        match pointer {
            PointerEvent::PrimaryPress { column, row } => {
                self.press = frame.hit(column, row).map(|target| {
                    let double = matches!(target, Target::Link(destination)
                        if self.pending.as_ref().is_some_and(|(_, _, last)| Arc::ptr_eq(last, destination)));
                    if double { self.pending = None; }
                    Press { column, row, epoch: frame.epoch(), target: target.clone(), double }
                });
            }
            PointerEvent::PrimaryDrag { .. } => self.press = None,
            PointerEvent::PrimaryRelease { column, row } => {
                let Some(press) = self.press.take() else {
                    return effects;
                };
                if (press.column, press.row) != (column, row)
                    || press.epoch != frame.epoch()
                    || !frame
                        .hit(column, row)
                        .is_some_and(|hit| press.target.same(hit))
                {
                    return effects;
                }
                match press.target {
                    Target::ClosePanes => {
                        effects.push(UiAction::FileOpener(FileOpenerAction::ClosePrompt))
                    }
                    Target::Link(destination) if press.double => effects.push(open(destination)),
                    Target::Link(destination) => {
                        effects.extend(self.take_copy());
                        self.pending =
                            Some((now + Duration::from_millis(400), context, destination));
                    }
                }
            }
            PointerEvent::MiddlePress { column, row } => {
                self.press = None;
                if let Some(Target::Link(destination)) = frame.hit(column, row) {
                    if self
                        .pending
                        .as_ref()
                        .is_some_and(|(_, _, last)| Arc::ptr_eq(last, destination))
                    {
                        self.pending = None;
                    }
                    effects.push(open(destination.clone()));
                }
            }
            PointerEvent::FocusLost | PointerEvent::Wheel { .. } => self.cancel(),
        }
        effects
    }
}
