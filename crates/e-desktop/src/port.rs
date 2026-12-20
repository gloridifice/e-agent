use crate::{
    i18n::tr,
    notifications::{Kind, Level, Notification, Source},
};
use e_runtime::{
    agent::{CommandDescriptor, Skill},
    prompt_queue::PromptDelivery,
    shared_session::{Action, NativeControl, Route},
};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

pub const MAX_OPEN_SESSIONS: usize = 64;
pub mod status;
pub mod transcript;

pub type Key = u64;

pub fn same_model(a: &Route, b: &Route) -> bool {
    a.backend == b.backend
        && match (&a.model, &b.model) {
            (None, None) => true,
            (Some(m), Some(n)) => m.provider == n.provider && m.model == n.model,
            _ => false,
        }
}

#[derive(Clone, Default)]
pub struct Directory {
    pub commands: Vec<CommandDescriptor>,
    pub skills: Vec<Skill>,
}

impl Directory {
    pub(crate) fn extensions(&self) -> impl Iterator<Item = &CommandDescriptor> {
        self.commands.iter().filter(|command| {
            let name = command.name.as_str();
            !name.is_empty()
                && !name.contains(char::is_whitespace)
                && !name.starts_with(['/', '!'])
                && !name.starts_with("skill:")
                && !name.starts_with("__pie_")
                && !name.starts_with("__e_")
                && !e_runtime::agent::is_provider_login_command(name)
                && !matches!(
                    name,
                    "skill"
                        | "fork"
                        | "clone"
                        | "thinking"
                        | "compact"
                        | "reload"
                        | "mcp"
                        | "side"
                        | "btw"
                        | "quit"
                        | "exit"
                        | "q"
                        | "agent"
                )
        })
    }

    pub fn action(&self, line: &str, delivery: PromptDelivery) -> Result<Action, &'static str> {
        let line = line.trim_start();
        let mut words = line.split_whitespace();
        let control = match (words.next(), words.next()) {
            (Some("/reload"), None) => NativeControl::Reload,
            (Some("/reload"), _) => {
                return Err(tr("/reload 不接受参数", "/reload takes no arguments"));
            }
            (Some("/compact"), Some("set-model")) => {
                let Some((provider, model)) = words
                    .next()
                    .and_then(|route| route.split_once('/'))
                    .filter(|(p, m)| !p.is_empty() && !m.is_empty() && words.next().is_none())
                else {
                    return Err(tr(
                        "用法：/compact set-model <provider/model>",
                        "Usage: /compact set-model <provider/model>",
                    ));
                };
                NativeControl::SetCompactionModel {
                    provider: provider.into(),
                    model: model.into(),
                }
            }
            (Some("/compact"), Some("unset-model")) => {
                if words.next().is_some() {
                    return Err(tr(
                        "用法：/compact unset-model",
                        "Usage: /compact unset-model",
                    ));
                }
                NativeControl::ResetCompactionModel
            }
            (Some("/compact"), _) => NativeControl::Compact {
                instructions: line["/compact".len()..].trim().into(),
            },
            _ => {
                let known = if line.starts_with("/skill:") || line.starts_with("/skill ") {
                    e_runtime::PromptInput::text(line)
                        .skill_name()
                        .is_some_and(|name| self.skills.iter().any(|skill| skill.name == name))
                } else {
                    line.strip_prefix('/')
                        .and_then(|body| body.split(' ').next())
                        .is_some_and(|name| self.extensions().any(|c| c.name == name))
                };
                if !known {
                    return Err(tr(
                        "未知或不可用的命令或技能，请检查名称或使用 /reload 刷新",
                        "Unknown or unavailable command or skill. Check the name or use /reload.",
                    ));
                }
                return Ok(Action::SubmitRecord {
                    text: line.into(),
                    state: Default::default(),
                    restore_route: false,
                    delivery,
                });
            }
        };
        Ok(Action::NativeControl { control })
    }
}

impl Session {
    // Project paths are absolute. The empty key is reserved for the virtual group.
    pub fn group(&self) -> &std::path::Path {
        if self.temporary {
            std::path::Path::new("")
        } else {
            &self.cwd
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    #[serde(default)]
    pub worktree_count: u32,
    #[serde(default)]
    pub temporary: bool,
    pub id: String,
    pub cwd: PathBuf,
    pub title: String,
    pub route: Route,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Answer {
    pub text: String,
    #[serde(skip)]
    pub unfinished: bool,
    #[serde(skip)]
    pub completed: Option<String>,
}

impl Answer {
    pub fn streaming(text: String) -> Self {
        Self {
            unfinished: true,
            ..text.into()
        }
    }

    pub fn finish(&mut self) {
        self.unfinished = false;
        self.completed = Some(chrono::Local::now().format("%H:%M").to_string());
    }
}

impl<T: Into<String>> From<T> for Answer {
    fn from(text: T) -> Self {
        Self {
            text: text.into(),
            unfinished: false,
            completed: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Item {
    Btw(e_runtime::shared_session::BtwExchange),
    User(String),
    Skill {
        name: String,
        message: String,
        original: String,
    },
    Answer(#[serde(deserialize_with = "crate::demo::answer")] Answer),
    Thinking(String),
    Tool {
        label: String,
        #[serde(deserialize_with = "crate::demo::tool_detail")]
        detail: ToolDetail,
        #[serde(skip)]
        snapshot: Option<Arc<Snapshot>>,
        #[serde(
            default,
            skip_serializing,
            deserialize_with = "crate::demo::tool_timing"
        )]
        timing: ToolTiming,
    },
    Notice(String),
    Progress(String),
    Status(status::Status),
    TurnOutcome(String),
    ChildResult {
        #[serde(skip)]
        command_log: Option<std::path::PathBuf>,
        label: String,
        succeeded: bool,
        summary: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolTiming {
    #[default]
    Unknown,
    Preparing,
    Running(Instant),
    Finished(Duration),
}

impl ToolTiming {
    pub fn active(self) -> bool {
        matches!(self, Self::Preparing | Self::Running(_))
    }

    pub fn elapsed(self) -> Option<Duration> {
        match self {
            Self::Running(start) => Some(start.elapsed()),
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

impl Snapshot {
    /// Blocking; call off the UI thread.
    pub fn load(&self) -> std::io::Result<ToolDetail> {
        let facts = self.value.load(&self.root, &self.value.conversation)?;
        Ok(crate::live::snapshot_detail(facts))
    }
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
        let preview = entry
            .text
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

pub enum ModelPreference {
    Startup,
    Mark(char),
    Effort(String),
}

pub struct RemoteBranch {
    pub status: e_runtime::host_catalog::Branch,
    pub mount: Option<e_client::directory::Mount>,
}

pub enum Command {
    Device(e_client::devices::DeviceCommand),
    RemoteBranch(
        e_client::directory::WorkspaceKey,
        tokio::sync::oneshot::Sender<RemoteBranch>,
    ),
    RemoteList(
        e_client::directory::WorkspaceKey,
        Option<e_runtime::host_catalog::ConversationCursor>,
        u64,
    ),
    RemoteAttach {
        key: Key,
        workspace: e_client::directory::WorkspaceKey,
        route: Route,
        existing: Option<String>,
    },
    RemoteSend(
        Key,
        String,
        Vec<(u64, Arc<crate::attachments::File>)>,
        Route,
        PromptDelivery,
    ),
    Rename(Key, Option<String>),
    ReadDictationContext(
        e_server::storage::ConversationId,
        tokio::sync::oneshot::Sender<Vec<e_server::storage::ContextMessage>>,
    ),
    List,
    Preference(Route, ModelPreference),
    SetAgent(e_runtime::BackendId, bool),
    ScanAgents(std::time::Instant),
    ApplySetup(Vec<(e_runtime::BackendId, bool)>),
    RetryDiscovery(e_runtime::BackendId),
    PasteLimit(usize),
    ReadPermissions,
    ReadPrompts,
    SavePrompts(Key, Box<e_runtime::prompt::Edit>),
    SetPermissionLevel(Key, e_runtime::PermissionLevel),
    SetSessionPermission(Key, Option<e_runtime::PermissionLevel>),
    DeleteProject(PathBuf),
    CreateTemporary(Option<PathBuf>, Route, Option<crate::layout::Id>),
    DeleteTemporary(Key, String),
    Attach {
        key: Key,
        cwd: PathBuf,
        route: Route,
        existing: Option<String>,
    },
    Send(Key, String, Route, PromptDelivery),
    Native(Key, String, Arc<Directory>, PromptDelivery),
    Btw(Key, String),
    Edit(Key, Arc<Queued>, String),
    RemoveQueued(Key, Arc<Queued>),
    Interrupt(Key),
    StopAll(Key),
    ResumeCallbacks(Key),
    CancelChild(Key, String),
    TakeControl(Key),
    Decide(Key, u64, bool),
    Older(Key),
    Resync(Key, u64),
    Detach(Key),
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum TranscriptOrigin {
    #[default]
    History,
    Live,
}

pub struct ChildRow {
    pub task: e_runtime::shared_session::ChildTaskStatus,
    pub waiting: bool,
}

#[derive(Clone, Deserialize)]
pub struct ToolReview {
    pub source: String,
    pub action: e_runtime::ApprovalAction,
    pub scope: e_runtime::ApprovalScope,
    pub fields: Vec<e_runtime::ApprovalField>,
}

#[derive(Clone)]
pub struct ReviewText {
    pub heading: String,
    pub details: String,
    pub tool: Option<ToolReview>,
}

impl From<&str> for ReviewText {
    fn from(details: &str) -> Self {
        Self {
            heading: String::new(),
            details: details.into(),
            tool: None,
        }
    }
}

pub enum DecisionReview {
    Standard(ReviewText),
    WorkspaceTrust { workspace: String },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Discovery {
    Checking,
    Ready,
    Empty,
    Failed(e_runtime::RuntimeErrorKind),
}

pub enum ResourceRequest {
    Read {
        occurrence: e_runtime::remote_resources::Occurrence,
        kind: e_runtime::remote_resources::ResourceKind,
        reply: tokio::sync::oneshot::Sender<Vec<u8>>,
    },
    Complete {
        query: String,
        reply: tokio::sync::oneshot::Sender<Vec<String>>,
    },
}

#[derive(Clone)]
pub struct Media(pub tokio::sync::mpsc::Sender<ResourceRequest>);

impl Media {
    pub async fn complete(&self, query: String) -> Option<Vec<String>> {
        let (reply, result) = tokio::sync::oneshot::channel();
        self.0
            .send(ResourceRequest::Complete { query, reply })
            .await
            .ok()?;
        let names = result.await.ok()?;
        (!self.0.is_closed()).then_some(names)
    }

    pub async fn read(
        &self,
        occurrence: e_runtime::remote_resources::Occurrence,
        kind: e_runtime::remote_resources::ResourceKind,
    ) -> Option<Vec<u8>> {
        let (reply, result) = tokio::sync::oneshot::channel();
        self.0
            .send(ResourceRequest::Read {
                occurrence,
                kind,
                reply,
            })
            .await
            .ok()?;
        let bytes = result.await.ok()?;
        (!self.0.is_closed()).then_some(bytes)
    }
}

pub enum Event {
    RemoteMedia(Key, Media),
    Devices(Box<e_client::devices::Devices>),
    RemoteList {
        workspace: e_client::directory::WorkspaceKey,
        request: u64,
        result: Result<
            (
                e_runtime::host_catalog::ConversationPage,
                e_runtime::host_catalog::Models,
            ),
            String,
        >,
    },
    PairingIssued {
        request: u64,
        generation: u64,
        code: Option<String>,
    },
    PairingIssueFailed(u64),
    PairingUnavailable(u64),
    Title(Key, String),
    WorktreeCount(Key, u32),
    DictationFixture(crate::correction::Fixture),
    ManageDevicesFixture,
    RefreshSessions,
    Sessions(Vec<Session>),
    ProjectDeleted(PathBuf, Result<(), String>),
    TemporaryCreated(Session, Option<crate::layout::Id>),
    TemporaryDeleted(Key, Result<(), String>),
    Models(Vec<Route>),
    SetupScan(
        std::time::Instant,
        Vec<e_runtime::BackendId>,
        Option<e_runtime::AgentRegistry>,
    ),
    SetupScanFailed(std::time::Instant),
    SetupSaved(Result<(), String>),
    Discovery(e_runtime::BackendId, Discovery),
    Usage(e_runtime::BackendId, Option<Vec<e_server::usage::Window>>),
    Preferences(Option<Route>, Vec<(char, Route)>),
    PasteLimit(usize),
    PermissionLevel(Option<e_runtime::PermissionLevel>),
    SessionPermissions(Key, e_runtime::Permissions),
    Prompts(Result<e_runtime::prompt::Settings, String>),
    Efforts(Vec<(Route, Vec<String>)>),
    Attached(Key, Session),
    Control(Key, bool),
    TakeoverFailed(Key, String),
    Directory(Key, Option<Arc<Directory>>),
    ContextUsage(Key, Option<String>),
    Responding(Key, bool),
    Route(Key, Route),
    State(Key, Status),
    Compacting(Key, bool),
    Transcript(Key, transcript::Batch),
    Children(Key, Vec<ChildRow>),
    CallbacksPaused(Key, bool),
    Decision(Key, Option<(u64, DecisionReview)>),
    Queue(Key, Vec<Arc<Queued>>),
    Edited(Key, Result<String, String>),
    Accepted(Key),
    DeliveryUnknown(Key, String, String),
    DecisionUnknown(Key, String),
    DecisionFailed(Key, String),
    TrustCanceled(Key, String),
    Rejected(Key, String, String, Source),
    Notification(Notification),
    Disconnected(Key, String),
}

impl Event {
    pub fn local_error(chat: Option<Key>, text: impl Into<String>) -> Self {
        Self::failure(Source::Local, Kind::Transient, chat, text)
    }

    pub fn failure(source: Source, kind: Kind, chat: Option<Key>, text: impl Into<String>) -> Self {
        Self::Notification(Notification::new(source, kind, Level::Error, chat, text))
    }
}

pub type Commands = async_channel::Sender<Command>;
pub type Events = async_channel::Receiver<Event>;
