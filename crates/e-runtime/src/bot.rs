//! Local project coordinators. These records do not confer authority over a session.
pub mod prompts;

use crate::shared_session::Route;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    #[default]
    Bloom,
    Petal,
    Clover,
    Ripple,
    Star,
}

impl Shape {
    pub const ALL: [Self; 5] = [
        Self::Bloom,
        Self::Petal,
        Self::Clover,
        Self::Ripple,
        Self::Star,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Accent,
    #[default]
    Rose,
    Success,
    Warning,
    Error,
    Link,
    Mist,
    Text,
}

impl Tone {
    pub const ALL: [Self; 8] = [
        Self::Accent,
        Self::Rose,
        Self::Success,
        Self::Warning,
        Self::Error,
        Self::Link,
        Self::Mist,
        Self::Text,
    ];
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// The coordinator's persistent e conversation ID.
    pub id: String,
    pub root: PathBuf,
    pub name: String,
    pub shape: Shape,
    pub tone: Tone,
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fact {
    pub id: String,
    pub text: String,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub route: Route,
    pub note: String,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Running,
    Completed,
    Failed,
    Stopped,
    Uncertain,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub owner: String,
    pub target: String,
    #[serde(default)]
    pub work: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    pub title: String,
    pub cwd: PathBuf,
    pub route: Route,
    pub state: TaskState,
    /// The coordinator admitted the result input, not necessarily processed it.
    #[serde(default)]
    pub delivered: bool,
    #[serde(default)]
    pub user_cancelled: bool,
    pub summary: String,
}

/// Display-only immutable payload. The owning history record supplies the occurrence ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionLink {
    pub owner: String,
    pub target: String,
    pub title: String,
    pub cwd: PathBuf,
    pub route: Route,
}

impl From<&Task> for SessionLink {
    fn from(task: &Task) -> Self {
        Self {
            owner: task.owner.clone(),
            target: task.target.clone(),
            title: task.title.clone(),
            cwd: task.cwd.clone(),
            route: task.route.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stop {
    pub owner: String,
    pub task: String,
    /// A queued follow-up shares a task ID but starts a distinct run.
    pub dispatch: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Activity {
    Idle,
    Working,
    Blocked,
    Background,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub activity: Activity,
    pub stop: Option<Stop>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub profiles: Vec<Profile>,
    pub routes: Vec<Choice>,
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub live: std::collections::HashMap<String, Target>,
    /// Only the requested coordinator's facts are returned.
    pub selected: Option<String>,
    pub facts: Vec<Fact>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Request {
    List,
    Get {
        id: String,
    },
    Create {
        cwd: PathBuf,
    },
    Visibility {
        id: String,
        hidden: bool,
    },
    Profile {
        id: String,
        name: String,
        shape: Shape,
        tone: Tone,
    },
    Routes {
        routes: Vec<Choice>,
    },
    Remember {
        id: String,
        text: String,
        pinned: bool,
    },
    Update {
        id: String,
        fact: Fact,
    },
    Forget {
        id: String,
        fact_id: String,
    },
    Recall {
        id: String,
        query: String,
        limit: u16,
    },
}

impl Request {
    pub fn is_edit(&self) -> bool {
        !matches!(self, Self::List | Self::Get { .. } | Self::Recall { .. })
    }
}
