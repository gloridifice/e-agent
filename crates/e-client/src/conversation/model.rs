use super::status;
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Answer {
    pub text: String,
    #[serde(skip)]
    pub unfinished: bool,
    #[serde(skip)]
    pub completed: Option<String>,
    #[serde(skip)]
    pub saved_sequence: Option<u64>,
}

impl Answer {
    pub fn streaming(text: String) -> Self {
        Self {
            unfinished: true,
            ..text.into()
        }
    }

    pub fn finish(&mut self, completed: Option<String>) {
        self.unfinished = false;
        self.completed = completed;
    }
}

impl<T: Into<String>> From<T> for Answer {
    fn from(text: T) -> Self {
        Self {
            text: text.into(),
            unfinished: false,
            completed: None,
            saved_sequence: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Thought {
    pub text: String,
    #[serde(skip)]
    pub timing: ActivityTiming,
}

impl<T: Into<String>> From<T> for Thought {
    fn from(text: T) -> Self {
        Self {
            text: text.into(),
            timing: ActivityTiming::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Item {
    BotDispatch(e_runtime::bot::SessionLink),
    Btw(e_runtime::shared_session::BtwExchange),
    User(String),
    Skill {
        name: String,
        message: String,
        original: String,
    },
    Answer(Answer),
    Thinking(Thought),
    Tool {
        label: String,
        detail: ToolDetail,
        #[serde(skip)]
        snapshot: Option<Arc<Snapshot>>,
        #[serde(skip)]
        timing: ActivityTiming,
    },
    Notice(String),
    CallbackSilent,
    PreviewUnavailable,
    Failure {
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    Progress(String),
    Status(status::Status),
    TurnOutcome(String),
    ChildResult {
        #[serde(skip)]
        task: Option<String>,
        #[serde(skip)]
        batch: Option<String>,
        #[serde(skip)]
        watch: bool,
        #[serde(skip)]
        command: bool,
        #[serde(skip)]
        command_log: Option<std::path::PathBuf>,
        label: String,
        succeeded: bool,
        summary: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivityTiming {
    #[default]
    Unknown,
    Preparing,
    Running(Instant),
    Finished(Duration),
}

impl ActivityTiming {
    pub fn active(self) -> bool {
        matches!(self, Self::Preparing | Self::Running(_))
    }

    pub fn elapsed(self) -> Option<Duration> {
        self.elapsed_at(Instant::now())
    }

    pub fn elapsed_at(self, now: Instant) -> Option<Duration> {
        match self {
            Self::Running(start) => Some(now.saturating_duration_since(start)),
            Self::Finished(duration) => Some(duration),
            _ => None,
        }
    }
}

pub use e_runtime::tool_data::PreviewSection as Section;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadImage {
    pub id: u64,
    pub path: String,
}

/// Ranges refer to the unmodified copy text. Legacy fixtures supply just that text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolDetail {
    pub raw: String,
    #[serde(skip)]
    pub remote: Option<e_runtime::remote_resources::Occurrence>,
    #[serde(skip)]
    pub skill_read: Option<String>,
    #[serde(skip)]
    pub restored: bool,
    #[serde(skip)]
    pub facts: e_runtime::shared_session::ToolFacts,
    #[serde(skip)]
    pub images: std::sync::Arc<[ReadImage]>,
    #[serde(skip)]
    pub succeeded: bool,
    #[serde(skip)]
    pub sections: Vec<(std::ops::Range<usize>, Section)>,
    #[serde(skip)]
    pub result: Section,
}

impl From<String> for ToolDetail {
    fn from(raw: String) -> Self {
        Self {
            raw,
            ..Self::default()
        }
    }
}

impl ToolDetail {
    pub fn push(&mut self, kind: Section, text: &str) {
        if text.is_empty() {
            return;
        }
        if !self.raw.is_empty() && self.sections.is_empty() {
            self.sections.push((0..self.raw.len(), Section::Plain));
        }
        if !self.raw.is_empty() && !self.raw.ends_with('\n') {
            self.raw.push('\n');
        }
        let start = self.raw.len();
        self.raw.push_str(text);
        self.sections.push((start..self.raw.len(), kind));
    }
}

impl Item {
    pub fn is_streaming_thought(&self) -> bool {
        matches!(self, Self::Thinking(thought) if thought.timing.active())
    }

    pub fn is_active_work(&self) -> bool {
        self.is_streaming_thought()
            || matches!(self, Self::Tool { timing, .. } if timing.active())
            || matches!(self, Self::Progress(_))
    }

    pub fn remote_image(&self) -> Option<&e_runtime::remote_resources::Occurrence> {
        match self {
            Self::Tool { label, detail, .. } if label == "Image" && detail.succeeded => {
                detail.remote.as_ref()
            }
            _ => None,
        }
    }

    pub fn read_images(&self) -> &[ReadImage] {
        match self {
            Self::Tool { detail, .. } if detail.succeeded => &detail.images,
            _ => &[],
        }
    }

    pub fn mark_restored(&mut self) {
        if let Self::Tool { detail, .. } = self {
            detail.restored = true;
            detail.images = Default::default();
        }
    }

    pub fn submitted(text: String) -> Self {
        if text.starts_with("/skill:") || text.starts_with("/skill ") {
            let prompt = e_runtime::PromptInput::text(&text);
            if let Some((name, message)) = prompt.skill_invocation() {
                return Self::Skill {
                    name: name.into(),
                    message: message.into(),
                    original: text,
                };
            }
        }
        Self::User(text)
    }
}

/// Trusted locator for a tool's locally retained original facts; only metadata is held.
#[derive(Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub root: Arc<Path>,
    pub value: e_runtime::tool_snapshot::ToolSnapshot,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Status {
    #[default]
    Idle,
    Working,
    ChildrenOnly,
    Blocked,
    Failed,
    Unread,
}

impl Status {
    pub fn session_working(self) -> bool {
        matches!(self, Self::Working | Self::ChildrenOnly)
    }
}

pub struct Queued {
    pub entry: e_runtime::shared_session::Submission,
    pub preview: String,
    revision: Arc<()>,
}

impl Queued {
    pub fn project(
        entry: &e_runtime::shared_session::Submission,
        previous: Option<&Arc<Self>>,
    ) -> Arc<Self> {
        if let Some(old) = previous
            && old.entry == *entry
        {
            return old.clone();
        }
        // Changing position, phase or the route hint doesn't invalidate an edit.
        let revision = previous
            .filter(|old| old.entry.editable() && entry.editable() && old.entry.text == entry.text)
            .map(|old| old.revision.clone())
            .unwrap_or_default();
        let visible = e_runtime::reply_citations::visible_text(&entry.text);
        let preview = visible
            .trim_start()
            .chars()
            .take(512)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>();
        let preview = preview.split_whitespace().collect::<Vec<_>>().join(" ");
        Arc::new(Self {
            entry: entry.clone(),
            preview,
            revision,
        })
    }

    pub fn same_revision(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.revision, &other.revision)
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum TranscriptOrigin {
    #[default]
    History,
    Live,
}
