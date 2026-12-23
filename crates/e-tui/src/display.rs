//! Owned presentation contracts shared by agent-event projection and the TUI.
//! Event reducers emit these models; ratatui rendering remains in `ui`.

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DisplayId(pub String);

impl DisplayId {
    pub fn event(seq: u64, role: &str) -> Self {
        Self(format!("event:{seq}:{role}"))
    }

    pub fn correlated(kind: &str, id: &str) -> Self {
        Self(format!("{kind}:{id}"))
    }

    pub fn legacy(index: usize, role: &str) -> Self {
        Self(format!("legacy:{index}:{role}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedLink {
    pub target: String,
    pub tag: char,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityState {
    RecordedStart,
    Unknown,
    Waiting,
    Running,
    Success,
    Failure,
    Cancelled,
}

impl ActivityState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Waiting | Self::Running)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityKind {
    General,
    Tool,
    Skill,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityContinuation {
    pub separator: String,
    pub label: String,
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryWait {
    Until {
        deadline: std::time::Instant,
        delay: u64,
    },
    Seconds(u64),
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RetryActivity {
    pub attempt: Option<u64>,
    pub maximum: Option<u64>,
    pub wait: Option<RetryWait>,
    pub step: Option<crate::agent::timeline::RetryStep>,
    pub covered_turn_end: Option<u64>,
    pub live: bool,
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityRow {
    pub id: DisplayId,
    pub kind: ActivityKind,
    pub label: String,
    pub summary: String,
    pub continuations: Vec<ActivityContinuation>,
    pub(crate) read_images: Vec<crate::transcript_images::ImageSource>,
    pub retry: Option<Box<RetryActivity>>,
    pub state: ActivityState,
    pub start_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    /// Output line count shown as trailing tool metadata from the moment a
    /// generic tool starts. `None` keeps non-tool activities concise.
    pub output_lines: Option<usize>,
    pub output_lines_truncated: bool,
    /// Monotonic start used only while a tool is running so elapsed metadata
    /// can update on animation patches without mutating the transcript model.
    pub live_duration_since: Option<std::time::Instant>,
    pub parent_id: Option<DisplayId>,
    pub depth: u16,
    pub count: usize,
}

impl ActivityRow {
    pub fn root(id: DisplayId, label: impl Into<String>) -> Self {
        Self {
            id,
            kind: ActivityKind::General,
            label: label.into(),
            summary: String::new(),
            continuations: Vec::new(),
            read_images: Vec::new(),
            retry: None,
            state: ActivityState::Running,
            start_ms: None,
            duration_ms: None,
            output_lines: None,
            output_lines_truncated: false,
            live_duration_since: None,
            parent_id: None,
            depth: 0,
            count: 1,
        }
    }

    pub fn animating(&self) -> bool {
        self.state.is_active()
            && self
                .retry
                .as_ref()
                .is_none_or(|retry| retry.live && !retry.paused)
    }

    pub fn retry_text(
        &self,
        language: crate::i18n::Language,
        now: Option<std::time::Instant>,
        width: usize,
    ) -> Option<(Option<String>, String)> {
        use crate::i18n::{tr, tr_args};
        use unicode_segmentation::UnicodeSegmentation;
        use unicode_width::UnicodeWidthStr;
        let retry = self.retry.as_ref()?;
        let attempt = retry.attempt.map(|attempt| match retry.maximum {
            Some(maximum) => format!("{attempt}/{maximum}"),
            None => attempt.to_string(),
        });
        let status = match self.state {
            ActivityState::Success => Some("retry.succeeded"),
            ActivityState::Cancelled => Some("retry.cancelled"),
            ActivityState::Failure => Some("retry.failed"),
            _ if retry.paused => Some("retry.stopped"),
            _ if !retry.live => Some("retry.unconfirmed"),
            _ => None,
        };
        let seconds = now
            .filter(|_| self.animating())
            .and_then(|now| match retry.wait? {
                RetryWait::Until { deadline, .. } => {
                    let left = deadline.saturating_duration_since(now);
                    Some(left.as_secs() + u64::from(left.subsec_nanos() != 0))
                }
                RetryWait::Seconds(seconds) => Some(seconds),
            });
        let clock = seconds
            .filter(|seconds| *seconds > 0)
            .map(|seconds| format!("{:02}:{:02}", seconds / 60, seconds % 60));
        let prefix = status.map(|key| tr(language, key)).or_else(|| {
            Some(tr_args(
                language,
                "retry.wait",
                &[("time", clock.as_ref()?.clone())],
            ))
        });
        let info = if !self.summary.is_empty()
            && (self.state.is_active() || self.state == ActivityState::Failure)
        {
            let width = width.saturating_sub(attempt.as_ref().map_or(0, |part| part.len() + 1));
            let reason_width = self
                .summary
                .graphemes(true)
                .next()
                .map_or(0, UnicodeWidthStr::width);
            let separator = " · ";
            let fits =
                |part: &String| part.as_str().width() + separator.width() + reason_width < width;
            match prefix.filter(fits).or_else(|| clock.filter(fits)) {
                Some(prefix) => format!("{prefix}{separator}{}", self.summary),
                None => self.summary.clone(),
            }
        } else {
            prefix.unwrap_or_else(|| tr(language, "retry.reason_unknown"))
        };
        Some((attempt, info))
    }

    pub fn source_text(&self, language: crate::i18n::Language) -> String {
        if let Some((attempt, info)) = self.retry_text(language, None, usize::MAX) {
            return match attempt {
                Some(attempt) => format!("{attempt} {info}"),
                None => info,
            };
        }
        [self.label.as_str(), self.summary.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn tool(id: DisplayId, label: impl Into<String>) -> Self {
        Self {
            kind: ActivityKind::Tool,
            ..Self::root(id, label)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptFormat {
    Plain,
    CenteredNotice,
    TaskReturn {
        batch: Option<String>,
        label: String,
        slot: usize,
        succeeded: bool,
    },
    Markdown,
    Reasoning,
    UnknownFallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayTone {
    Normal,
    Dim,
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptBlock {
    pub id: DisplayId,
    pub unit: Option<u64>,
    pub content: String,
    pub format: TranscriptFormat,
    pub tone: DisplayTone,
    pub copy_source: String,
    pub streaming: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardRole {
    User,
    Skill,
    Context,
    Detail,
    Attachment,
    Terminal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentCard {
    pub id: DisplayId,
    pub unit: Option<u64>,
    pub header: Option<String>,
    pub content: String,
    pub role: CardRole,
    pub tone: DisplayTone,
    pub horizontal_padding: usize,
    pub copy_source: String,
}

/// Received reasoning and its activity row share one transcript node.
/// Compact mode renders the indicator; Reading and Preview retain the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinkingNode {
    /// Animated indicator row (id `thinking:N`, label `Thinking...`).
    pub row: ActivityRow,
    /// Copy unit for the accumulated reasoning content.
    pub unit: Option<u64>,
    /// Streamed reasoning text.
    pub content: String,
    pub copy_source: String,
    /// Whether reasoning chunks are still streaming into this node.
    pub streaming: bool,
    /// Turn reported with this node's reasoning, if available.
    pub turn: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayItem {
    Activity(ActivityRow),
    Block(TranscriptBlock),
    Card(ContentCard),
    Composite {
        activity: ActivityRow,
        detail: ContentCard,
    },
    Thinking(ThinkingNode),
}

impl DisplayItem {
    pub fn id(&self) -> &DisplayId {
        match self {
            Self::Activity(row) => &row.id,
            Self::Block(block) => &block.id,
            Self::Card(card) => &card.id,
            Self::Composite { activity, .. } => &activity.id,
            Self::Thinking(node) => &node.row.id,
        }
    }

    pub fn is_activity(&self) -> bool {
        matches!(
            self,
            Self::Activity(_) | Self::Composite { .. } | Self::Thinking(_)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputAccessoryKind {
    Approval,
    Queue,
    Todo,
    Goal,
    Plan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputAccessory {
    pub kind: InputAccessoryKind,
    pub priority: u16,
    pub desired_rows: u16,
    pub minimum_rows: u16,
    pub blocking: bool,
    pub insertion_order: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessoryAllocation {
    pub kind: InputAccessoryKind,
    pub rows: u16,
    pub focused: bool,
}

/// Allocate the bounded strip above the editor. Blocking accessories retain
/// their minimum before informational rows; focus belongs to the highest
/// priority blocking accessory only.
pub fn allocate_accessories(
    accessories: &[InputAccessory],
    row_budget: u16,
) -> Vec<AccessoryAllocation> {
    let mut ranked = accessories.to_vec();
    ranked.sort_by_key(|item| (std::cmp::Reverse(item.priority), item.insertion_order));
    let focused_kind = ranked
        .iter()
        .find(|item| item.blocking)
        .map(|item| item.kind);
    let mut remaining = row_budget;
    let mut allocated = Vec::new();
    for item in ranked {
        if remaining == 0 {
            break;
        }
        let wanted = item.desired_rows.min(remaining);
        let rows = if wanted >= item.minimum_rows {
            wanted
        } else {
            0
        };
        if rows == 0 {
            continue;
        }
        remaining -= rows;
        allocated.push(AccessoryAllocation {
            kind: item.kind,
            rows,
            focused: Some(item.kind) == focused_kind,
        });
    }
    // Visual order is stable and independent of allocation priority.
    allocated.sort_by_key(|item| match item.kind {
        InputAccessoryKind::Approval => 0,
        InputAccessoryKind::Goal => 1,
        InputAccessoryKind::Plan => 2,
        InputAccessoryKind::Todo => 3,
        InputAccessoryKind::Queue => 4,
    });
    allocated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_contract_supports_stable_parented_lifecycle() {
        let parent = DisplayId::correlated("tool", "root");
        let mut child = ActivityRow::root(DisplayId::correlated("tool", "child"), "read");
        child.parent_id = Some(parent.clone());
        child.depth = 1;
        assert!(child.state.is_active());
        child.state = ActivityState::Success;
        child.duration_ms = Some(25);
        assert!(!child.state.is_active());
        assert_eq!(child.parent_id, Some(parent));
    }

    #[test]
    fn input_accessories_prioritize_one_blocking_focus_and_collapse_info() {
        let items = vec![
            InputAccessory {
                kind: InputAccessoryKind::Queue,
                priority: 10,
                desired_rows: 4,
                minimum_rows: 1,
                blocking: false,
                insertion_order: 2,
            },
            InputAccessory {
                kind: InputAccessoryKind::Approval,
                priority: 90,
                desired_rows: 3,
                minimum_rows: 3,
                blocking: true,
                insertion_order: 1,
            },
        ];
        let plan = allocate_accessories(&items, 4);
        assert_eq!(plan.iter().filter(|item| item.focused).count(), 1);
        assert!(plan
            .iter()
            .any(|item| item.kind == InputAccessoryKind::Approval && item.focused));
        assert!(plan
            .iter()
            .any(|item| item.kind == InputAccessoryKind::Queue && item.rows == 1));
        let small = allocate_accessories(&items, 3);
        assert_eq!(small.len(), 1);
        assert_eq!(small[0].kind, InputAccessoryKind::Approval);
        assert!(small[0].focused);
    }

    #[test]
    fn rich_event_composes_existing_surfaces() {
        let activity = ActivityRow::root(DisplayId::correlated("compaction", "c1"), "compact");
        let detail = ContentCard {
            id: DisplayId::correlated("compaction-detail", "c1"),
            unit: None,
            header: Some("Summary".into()),
            content: "bounded".into(),
            role: CardRole::Detail,
            tone: DisplayTone::Dim,
            horizontal_padding: 2,
            copy_source: "bounded".into(),
        };
        let item = DisplayItem::Composite { activity, detail };
        assert!(item.is_activity());
    }
}
