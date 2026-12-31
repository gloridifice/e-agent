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
use std::{path::PathBuf, sync::Arc};

pub const MAX_OPEN_SESSIONS: usize = 64;
pub use e_client::conversation::{
    ActivityTiming, Answer, Item, Queued, ReadImage, Section, Snapshot, Status, Thought,
    ToolDetail, TranscriptOrigin, status, transcript,
};

pub type Key = u64;

pub fn same_model(a: &Route, b: &Route) -> bool {
    a.backend == b.backend
        && match (&a.model, &b.model) {
            (None, None) => true,
            (Some(m), Some(n)) => m.provider == n.provider && m.model == n.model,
            _ => false,
        }
}

/// Its Arc also fences queued native actions to the publishing connection, controller and binding.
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

    pub(crate) fn recognizes_invocation(&self, line: &str) -> bool {
        if line.starts_with("/skill:") || line.starts_with("/skill ") {
            e_runtime::PromptInput::text(line)
                .skill_name()
                .is_some_and(|name| self.skills.iter().any(|skill| skill.name == name))
        } else {
            line.strip_prefix('/')
                .and_then(|body| body.split(' ').next())
                .is_some_and(|name| self.extensions().any(|c| c.name == name))
        }
    }

    pub fn action(
        &self,
        backend: e_runtime::BackendId,
        line: &str,
        delivery: PromptDelivery,
    ) -> Result<Action, &'static str> {
        if backend.compaction() != e_runtime::CompactionKind::NativeWithOptions
            && line.trim() != "/compact"
        {
            return Err(tr(
                "此 Agent 仅支持不带参数的 /compact",
                "Only bare /compact is available on this agent",
            ));
        }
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
                if !self.recognizes_invocation(line) {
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
    pub bot_created_ms: Option<i64>,
    #[serde(default)]
    pub worktree_count: u32,
    #[serde(default)]
    pub temporary: bool,
    pub id: String,
    pub cwd: PathBuf,
    pub title: String,
    pub route: Route,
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
    Bot(e_runtime::bot::Request),
    BotPrompts(
        e_runtime::bot::prompts::Request,
        tokio::sync::oneshot::Sender<Result<e_runtime::bot::prompts::Page, String>>,
    ),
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
        String,
        tokio::sync::oneshot::Sender<Vec<e_runtime::ContextMessage>>,
    ),
    List,
    UsageStatistics(
        e_runtime::usage_stats::Scope,
        tokio::sync::oneshot::Sender<Result<crate::statistics::Data, String>>,
    ),
    Preference(Route, ModelPreference),
    SetAgent(e_runtime::BackendId, bool),
    ScanAgents(std::time::Instant),
    ApplySetup(Vec<(e_runtime::BackendId, bool)>, bool),
    ProjectMemory(std::time::Instant, e_runtime::project_memory::Request),
    ProjectMemoryPreference(std::time::Instant, e_runtime::project_memory::Preference),
    RetryDiscovery(e_runtime::BackendId),
    PasteLimit(usize),
    ReadPermissions,
    ReadPrompts,
    SavePrompts(Key, Box<e_runtime::prompt::Edit>),
    SetPermissionLevel(Key, e_runtime::PermissionLevel),
    SetSessionPermission(Key, Option<e_runtime::PermissionLevel>),
    DeleteProject(PathBuf),
    DeleteSession(Key, PathBuf, String),
    CreateTemporary(Option<PathBuf>, Route, Option<crate::layout::Id>),
    DeleteTemporary(Key, String),
    Attach {
        key: Key,
        restore: bool,
        bot: bool,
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
    StopMain(Key),
    StopAssignment(Key, e_runtime::bot::Stop, Arc<Directory>),
    WithdrawAll(Key, e_runtime::shared_session::WithdrawalReview),
    StopAll(Key),
    ForceEnd(Key, EndFence),
    ResumeCallbacks(Key),
    CancelChild(Key, String),
    DiscardCallback(Key, String),
    TakeControl(Key),
    Decide(Key, u64, bool),
    AnswerQuestions(Key, u64, Vec<e_runtime::QuestionAnswer>),
    CancelQuestions(Key, u64),
    Older(Key),
    Resync(Key, u64),
    Detach(Key),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct EndFence {
    pub generation: u64,
    pub binding: Option<e_runtime::Binding>,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionPrompt {
    pub nonce: u64,
    pub source: Option<String>,
    pub questions: Vec<e_runtime::agent::Question>,
    pub cancellable: bool,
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
    Activity(tokio::sync::watch::Receiver<e_client::activity::View>),
    Synchronized(Key, String),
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
    BotIndex(e_agent_store::offline::BotIndex),
    Bots(
        e_runtime::bot::Request,
        Result<e_runtime::bot::Snapshot, String>,
    ),
    Sessions(Vec<Session>),
    ProjectDeleted(PathBuf, Result<(), String>),
    SessionDeleted(Key, Result<(), String>),
    TemporaryCreated(Session, Option<crate::layout::Id>),
    TemporaryDeleted(Key, Result<(), String>),
    Models(Vec<Route>),
    SetupScan(
        std::time::Instant,
        Vec<e_runtime::BackendId>,
        Option<e_runtime::AgentRegistry>,
    ),
    SetupScanFailed(std::time::Instant),
    SetupSaved(Result<bool, String>),
    ProjectMemoryChanged,
    ProjectMemory(
        std::time::Instant,
        Result<Vec<e_runtime::project_memory::Fact>, String>,
    ),
    ProjectMemoryPreference(std::time::Instant, Result<bool, String>),
    Discovery(e_runtime::BackendId, Discovery),
    Usage(
        e_runtime::BackendId,
        Option<Vec<e_runtime::local_catalog::Window>>,
    ),
    Preferences(Option<Route>, Vec<(char, Route)>),
    PasteLimit(usize),
    PermissionLevel(Option<e_runtime::PermissionLevel>),
    SessionPermissions(Key, e_runtime::Permissions),
    Prompts(Result<e_runtime::prompt::Settings, String>),
    Efforts(Vec<(Route, Vec<String>)>),
    Attached(Key, Session),
    Control(Key, bool),
    AssignmentInput(Key, tokio::sync::watch::Sender<bool>),
    TakeoverFailed(Key, String),
    Directory(Key, Option<Arc<Directory>>),
    ContextUsage(Key, Option<String>),
    Responding(Key, bool),
    ModelProgress(Key, Option<e_runtime::agent::progress::Progress>),
    Route(Key, Route),
    State(Key, Status),
    BotReply(Key, u64),
    Recovery(
        Key,
        e_runtime::shared_session::RecoveryState,
        Option<EndFence>,
    ),
    InputMode(Key, e_runtime::composer::ComposerMode),
    Transcript(Key, transcript::Batch),
    Callback(Key, Vec<ChildRow>, transcript::Batch, Vec<String>),
    Children(Key, Vec<ChildRow>),
    CallbacksPaused(Key, bool),
    Decision(Key, Option<(u64, DecisionReview)>),
    Questions(Key, Option<QuestionPrompt>),
    QuestionsFailed(Key, u64, String),
    Queue(Key, Vec<Arc<Queued>>),
    ConfirmWithdrawal(Key, e_runtime::shared_session::WithdrawalReview),
    Edited(Key, Result<String, String>),
    Accepted(Key, Option<u64>),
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
