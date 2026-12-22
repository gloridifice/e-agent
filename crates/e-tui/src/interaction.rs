//! Kernel-neutral interaction state and blocking-input ownership.

use crate::{
    action::AgentRequest,
    config::{Config, PaneWidthPercent},
    input::InputState,
    input_page::InputPageSession,
    mouse_selection::MouseSelection,
    notice::NoticeState,
};

/// Minimum usable Preview content width at which the split remains useful.
pub const MIN_PREVIEW_COLUMNS: u16 = 16;
/// The split Preview rectangle reserves one separator column, one blank
/// column after it, the usable content width, and one right margin.
pub const PREVIEW_SEPARATOR_COLUMNS: u16 = 1;
pub const PREVIEW_SEPARATOR_GAP_COLUMNS: u16 = 1;
pub const PREVIEW_RIGHT_MARGIN_COLUMNS: u16 = 1;
pub const MIN_PREVIEW_PANE_WIDTH: u16 = PREVIEW_SEPARATOR_COLUMNS
    + PREVIEW_SEPARATOR_GAP_COLUMNS
    + MIN_PREVIEW_COLUMNS
    + PREVIEW_RIGHT_MARGIN_COLUMNS;

/// Transient state for the captured primary-button pane separator gesture.
/// Pending values are presentation-only until `finish` commits the gesture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PaneResizeState {
    drag: Option<PaneResizeDrag>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneResizeDrag {
    pub start_column: u16,
    pub started_collapsed: bool,
    pub pending_percent: PaneWidthPercent,
    pub pending_collapsed: bool,
}

impl PaneResizeState {
    pub fn is_active(self) -> bool {
        self.drag.is_some()
    }

    pub fn drag(self) -> Option<PaneResizeDrag> {
        self.drag
    }

    pub fn begin(
        &mut self,
        start_column: u16,
        committed_percent: PaneWidthPercent,
        collapsed: bool,
    ) -> bool {
        if self.drag.is_some() {
            return false;
        }
        self.drag = Some(PaneResizeDrag {
            start_column,
            started_collapsed: collapsed,
            pending_percent: committed_percent,
            pending_collapsed: collapsed,
        });
        true
    }

    /// Update the pending split from a terminal column. The same arithmetic is
    /// used for expanded and collapsed gestures so the placeholder guide and
    /// the eventual committed layout cannot diverge by more than rounding.
    pub fn update(&mut self, column: u16, total_columns: u16) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        if total_columns == 0 {
            return;
        }

        let min_main = PaneWidthPercent::from_basis_points(PaneWidthPercent::MIN_BASIS_POINTS)
            .expect("percentage minimum is valid")
            .columns(total_columns);
        let can_split = total_columns >= min_main.saturating_add(MIN_PREVIEW_PANE_WIDTH);

        let (pending_percent, pending_collapsed) = if drag.started_collapsed {
            let leftward = drag.start_column.saturating_sub(column);
            if leftward == 0 || !can_split {
                (drag.pending_percent, true)
            } else {
                let preview_width =
                    MIN_PREVIEW_PANE_WIDTH.saturating_add(leftward.saturating_sub(1));
                if preview_width > total_columns.saturating_sub(min_main) {
                    (drag.pending_percent, true)
                } else {
                    let main_width = total_columns.saturating_sub(preview_width);
                    (
                        PaneWidthPercent::from_columns(main_width, total_columns),
                        false,
                    )
                }
            }
        } else {
            let main_width = column.min(total_columns);
            let percent = PaneWidthPercent::from_columns(main_width, total_columns);
            let rendered_main = percent.columns(total_columns);
            let preview_width = total_columns.saturating_sub(rendered_main);
            if !can_split || preview_width < MIN_PREVIEW_PANE_WIDTH {
                (
                    PaneWidthPercent::from_basis_points(PaneWidthPercent::MAX_BASIS_POINTS)
                        .expect("percentage maximum is valid"),
                    true,
                )
            } else {
                (percent, false)
            }
        };

        drag.pending_percent = pending_percent;
        drag.pending_collapsed = pending_collapsed;
    }

    pub fn finish(&mut self) -> Option<PaneResizeDrag> {
        self.drag.take()
    }

    pub fn cancel(&mut self) {
        self.drag = None;
    }
}

/// One pending approval prompt owned by the frontend interaction lifecycle.
#[derive(Debug, Clone)]
pub struct ApprovalCard {
    pub id: String,
    pub tool_name: String,
    pub reason: String,
    pub review: Option<e_runtime::ApprovalReview>,
    pub review_offset: usize,
}

impl ApprovalCard {
    pub fn answer(self, allow: bool) -> AgentRequest {
        use e_runtime::ApprovalDecision;
        match self.review {
            Some(review) => AgentRequest::DecideApproval {
                key: review.key,
                decision: if allow {
                    ApprovalDecision::Approve
                } else {
                    ApprovalDecision::Deny
                },
            },
            None => AgentRequest::ApprovalAnswer { id: self.id, allow },
        }
    }

    pub(crate) fn review_rows(&self, width: usize) -> Vec<String> {
        let Some(review) = &self.review else {
            return Vec::new();
        };
        use e_runtime::{ApprovalAction, ApprovalScope};
        let action = match review.action {
            ApprovalAction::Command => "Command",
            ApprovalAction::FileChange => "File change",
            ApprovalAction::Permission => "Permission",
        };
        let scope = match review.scope {
            ApprovalScope::Once => "Once",
            ApprovalScope::Turn => "This turn only",
        };
        let mut text = format!("{action}: {}\nScope: {scope}", self.tool_name);
        let mut append = |label: &str, value: &str| {
            text.push_str(&format!("\n{label}:"));
            for line in value.split('\n') {
                text.push_str("\n  ");
                text.push_str(line);
            }
        };
        if let Some(reason) = review.policy_reason {
            append("Why review is needed", reason.explanation(false));
        }
        if let Some(reason) = &review.reason {
            append("Reason", reason);
        }
        if let Some(task) = &review.child_task {
            append("Child task", task);
        }
        for field in &review.fields {
            append(&field.label, &field.value);
        }
        literal_review_rows(&text, width.max(1))
    }

    pub(crate) fn review_viewport(width: u16, height: u16) -> (usize, usize) {
        (
            usize::from(width.saturating_sub(2)),
            usize::from(height.saturating_sub(3)),
        )
    }
}

fn literal_review_rows(text: &str, width: usize) -> Vec<String> {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;
    let mut rows = Vec::new();
    for line in text.split('\n') {
        let mut row = String::new();
        let mut used = 0;
        for grapheme in line.graphemes(true) {
            let cells = grapheme.width();
            if (used + cells > width) && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                used = 0;
            }
            row.push_str(grapheme);
            used += cells;
        }
        rows.push(row);
    }
    rows
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollState {
    pub follow: bool,
    pub offset: usize,
}

impl Default for ScrollState {
    fn default() -> Self {
        Self {
            follow: true,
            offset: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HelpScrollState {
    offset: usize,
    max_offset: usize,
    viewport_rows: usize,
}

impl HelpScrollState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn offset(self) -> usize {
        self.offset
    }

    pub fn viewport_rows(self) -> usize {
        self.viewport_rows
    }

    pub fn update_viewport(&mut self, total_rows: usize, viewport_rows: usize) {
        self.viewport_rows = viewport_rows;
        self.max_offset = total_rows.saturating_sub(viewport_rows);
        self.offset = self.offset.min(self.max_offset);
    }

    pub fn scroll_lines(&mut self, up: bool, rows: usize) {
        self.offset = if up {
            self.offset.saturating_sub(rows.max(1))
        } else {
            self.offset.saturating_add(rows.max(1)).min(self.max_offset)
        };
    }
}

pub use e_runtime::prompt_queue::{
    PendingPrompt, PendingPromptQueue, PromptDelivery, PromptState, Record,
};

/// State whose lifetime follows local user interaction rather than a wire
/// message family. It is the only production owner for composer, focus,
/// blocking pages, queue, and legacy copy-navigation state.
pub struct InteractionModel {
    pub input: InputState,
    pub scroll: ScrollState,
    pub input_page: Option<InputPageSession>,
    pub help_visible: bool,
    pub help_scroll: HelpScrollState,
    pub approval: Option<ApprovalCard>,
    pub question: Option<String>,
    pub queue: PendingPromptQueue,
    pub notice: NoticeState,
    pub mouse_selection: MouseSelection,
    pub pane_resize: PaneResizeState,
}

impl InteractionModel {
    pub fn new(config: &Config) -> Self {
        Self {
            input: InputState::new(config),
            scroll: ScrollState::default(),
            input_page: None,
            help_visible: false,
            help_scroll: HelpScrollState::default(),
            approval: None,
            question: None,
            queue: PendingPromptQueue::default(),
            notice: NoticeState::default(),
            mouse_selection: MouseSelection::default(),
            pane_resize: PaneResizeState::default(),
        }
    }
}

impl Default for InteractionModel {
    fn default() -> Self {
        Self::new(&Config::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanded_drag_clamps_the_message_minimum_and_collapses_preview() {
        let mut resize = PaneResizeState::default();
        assert!(resize.begin(60, PaneWidthPercent::default(), false));
        resize.update(10, 100);
        let drag = resize.drag().unwrap();
        assert_eq!(drag.pending_percent.basis_points(), 2_500);
        assert!(!drag.pending_collapsed);

        resize.update(99, 100);
        let drag = resize.drag().unwrap();
        assert_eq!(drag.pending_percent.basis_points(), 10_000);
        assert!(drag.pending_collapsed);
    }

    #[test]
    fn collapsed_drag_restores_at_sixteen_content_columns_and_continues_left() {
        let mut resize = PaneResizeState::default();
        resize.begin(98, PaneWidthPercent::default(), true);
        resize.update(97, 100);
        let drag = resize.drag().unwrap();
        assert!(!drag.pending_collapsed);
        assert_eq!(drag.pending_percent.columns(100), 81);

        resize.update(80, 100);
        let drag = resize.drag().unwrap();
        assert!(!drag.pending_collapsed);
        assert_eq!(drag.pending_percent.columns(100), 64);
    }

    #[test]
    fn impossible_small_width_stays_collapsed_without_violating_minimum() {
        let mut resize = PaneResizeState::default();
        resize.begin(12, PaneWidthPercent::default(), false);
        resize.update(5, 20);
        let drag = resize.drag().unwrap();
        assert!(drag.pending_collapsed);
        assert_eq!(drag.pending_percent.basis_points(), 10_000);
    }

    #[test]
    fn cancellation_discards_pending_resize() {
        let mut resize = PaneResizeState::default();
        resize.begin(60, PaneWidthPercent::default(), false);
        resize.update(40, 100);
        resize.cancel();
        assert!(!resize.is_active());
    }
}
