use e_runtime::shared_session::Route;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub const MAX_OPEN_SESSIONS: usize = 64;
pub type Key = u64;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub cwd: PathBuf,
    pub title: String,
    pub route: Route,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Item {
    User(String),
    Answer(String),
    Thinking(String),
    Tool {
        label: String,
        detail: String,
        #[serde(skip)]
        snapshot: Option<Arc<Snapshot>>,
    },
    Notice(String),
}
/// Trusted locator for a tool's locally retained original facts; only metadata is held.
#[derive(Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub root: Arc<Path>,
    pub value: e_runtime::tool_snapshot::ToolSnapshot,
}

impl Snapshot {
    /// Blocking; call off the UI thread.
    pub fn load(&self) -> std::io::Result<String> {
        let facts = self.value.load(&self.root, &self.value.conversation)?;
        Ok(crate::live::snapshot_detail(facts))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Status {
    #[default]
    Idle,
    Working,
    Blocked,
    Unread,
}

pub enum Command {
    List,
    Attach {
        key: Key,
        cwd: PathBuf,
        route: Route,
        existing: Option<String>,
    },
    Send(Key, String, Route),
    Interrupt(Key),
    TakeControl(Key),
    Decide(Key, u64, bool),
    Older(Key),
    Detach(Key),
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum TranscriptOrigin {
    #[default]
    History,
    Live,
}

pub enum Event {
    Sessions(Vec<Session>),
    Models(Vec<Route>),
    Efforts(Vec<(Route, Vec<String>)>),
    Attached(Key, Session),
    Control(Key, bool),
    Route(Key, Route),
    State(Key, Status),
    Transcript(Key, Vec<Item>, bool, TranscriptOrigin),
    Decision(Key, Option<(u64, String)>),
    Accepted(Key),
    Rejected(Key, String, String),
    Error(Option<Key>, String),
    Disconnected(Key, String),
}

pub type Commands = async_channel::Sender<Command>;
pub type Events = async_channel::Receiver<Event>;
