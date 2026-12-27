//! Local project coordinators. These records do not confer authority over a session.
pub mod prompts;

use crate::shared_session::Route;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Stable, argument-free bridge rejection recognized by local Bot projections.
#[cfg(feature = "local")]
pub const FOLLOW_UP_LABEL_ERROR: &str =
    "follow_up inherits work and role. Remove both fields; supply task_id and prompt.";

// Shared session enums reference SessionLink and Stop even in visitor-only builds.
#[cfg(feature = "local")]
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

#[cfg(feature = "local")]
impl Shape {
    pub const ALL: [Self; 5] = [
        Self::Bloom,
        Self::Petal,
        Self::Clover,
        Self::Ripple,
        Self::Star,
    ];
}

#[cfg(feature = "local")]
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

#[cfg(feature = "local")]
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
#[cfg(feature = "local")]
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
#[cfg(feature = "local")]
pub struct Fact {
    pub id: String,
    pub text: String,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg(feature = "local")]
pub struct Choice {
    pub route: Route,
    /// Only meaningful for an exact model without a fixed effort. Not a native route.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bot_decides: bool,
    pub note: String,
    pub enabled: bool,
}

#[cfg(feature = "local")]
pub const MAX_CHOICES: usize = 64;

#[cfg(feature = "local")]
pub fn project_label(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[cfg(feature = "local")]
pub fn initial_name(path: &std::path::Path) -> String {
    let mut name = project_label(path);
    name.retain(|c| !c.is_control());
    let name = name.trim();
    let name = name[..name.floor_char_boundary(128)].trim_end();
    if name.is_empty() {
        "Bot".into()
    } else {
        name.into()
    }
}

#[cfg(feature = "local")]
pub fn valid_route_part(part: &str) -> bool {
    !part.is_empty()
        && part.len() <= 256
        && !part.starts_with('-')
        && !part.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(feature = "local")]
pub fn model_efforts(
    providers: &[crate::agent::ModelProvider],
    route: &Route,
) -> Option<Vec<String>> {
    let model = route.model.as_ref()?;
    let mut matches = providers
        .iter()
        .filter(|p| p.id == model.provider)
        .flat_map(|p| &p.models)
        .filter(|m| m.id == model.model);
    let descriptor = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let mut levels = Vec::new();
    for level in descriptor.reasoning.iter().flat_map(|r| &r.efforts) {
        if valid_route_part(&level.id) && !levels.contains(&level.id) {
            levels.push(level.id.clone());
        }
    }
    Some(levels)
}

#[cfg(feature = "local")]
pub struct Grant {
    pub choice: Choice,
    pub efforts: Vec<String>,
}

#[cfg(feature = "local")]
impl Grant {
    pub fn permits(&self, route: &Route) -> bool {
        let allowed = &self.choice.route;
        if !self.choice.enabled || allowed.backend != route.backend {
            return false;
        }
        if !self.choice.bot_decides {
            return allowed == route;
        }
        allowed
            .model
            .as_ref()
            .zip(route.model.as_ref())
            .is_some_and(|(a, b)| {
                a.provider == b.provider
                    && a.model == b.model
                    && b.reasoning_effort
                        .as_ref()
                        .is_some_and(|e| self.efforts.contains(e))
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg(feature = "local")]
pub enum TaskState {
    Running,
    Completed,
    Failed,
    Stopped,
    Uncertain,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg(feature = "local")]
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

#[cfg(feature = "local")]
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

#[cfg(feature = "local")]
pub use crate::session_activity::Activity;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg(feature = "local")]
pub struct Target {
    pub activity: Activity,
    pub stop: Option<Stop>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg(feature = "local")]
pub struct Snapshot {
    /// True only in the reply to the registration that inserted `selected`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub created: bool,
    pub profiles: Vec<Profile>,
    #[serde(flatten, with = "snapshot_routes")]
    pub routes: Vec<Choice>,
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub live: std::collections::HashMap<String, Target>,
    /// Only the requested coordinator's facts are returned.
    pub selected: Option<String>,
    pub facts: Vec<Fact>,
}

// Older local readers reject unknown Choice fields but ignore new snapshot fields.
// Keep their route list strictly exact. Writes use the strict Request format so an
// older service rejects a dynamic grant instead of treating it as a native default.
#[cfg(feature = "local")]
mod snapshot_routes {
    use super::*;

    #[derive(Serialize, Deserialize)]
    #[serde(bound(deserialize = "T: Deserialize<'de>"))]
    struct Rows<T> {
        routes: Vec<T>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        bot_decided_routes: Vec<(usize, T)>,
    }

    pub(super) fn serialize<S: serde::Serializer>(
        choices: &[Choice],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let mut rows = Rows {
            routes: Vec::new(),
            bot_decided_routes: Vec::new(),
        };
        for (i, choice) in choices.iter().enumerate() {
            if choice.bot_decides {
                rows.bot_decided_routes.push((i, choice));
            } else {
                rows.routes.push(choice);
            }
        }
        rows.serialize(s)
    }

    pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<Choice>, D::Error> {
        let Rows {
            mut routes,
            bot_decided_routes,
        } = Rows::<Choice>::deserialize(d)?;
        for (i, choice) in bot_decided_routes {
            if !choice.bot_decides || i > routes.len() {
                return Err(serde::de::Error::custom("invalid dynamic Bot route"));
            }
            routes.insert(i, choice);
        }
        Ok(routes)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg(feature = "local")]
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

#[cfg(feature = "local")]
impl Request {
    pub fn is_edit(&self) -> bool {
        !matches!(self, Self::List | Self::Get { .. } | Self::Recall { .. })
    }
}
