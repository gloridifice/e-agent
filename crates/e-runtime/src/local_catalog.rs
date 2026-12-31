//! One request per negotiated local connection. Not part of visitor streams.
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{agent::ModelProvider, BackendId, RuntimeErrorKind};

pub const USAGE_AGENTS: [BackendId; 3] =
    [BackendId::Codex, BackendId::Claude, BackendId::Antigravity];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Window {
    pub group: String,
    pub minutes: u32,
    pub remaining: u8,
    pub reset_unix_ms: Option<i64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Request {
    Bot(crate::bot::Request),
    BotPrompts(crate::bot::prompts::Request),
    ProjectMemory(crate::project_memory::Request),
    ProjectMemoryPreference(crate::project_memory::Preference),
    Installed,
    Models {
        backend: BackendId,
        cwd: PathBuf,
    },
    Usage {
        backend: BackendId,
        cwd: PathBuf,
    },
    UsageStatistics(crate::usage_stats::Query),
    Save {
        backend: BackendId,
        providers: Vec<ModelProvider>,
    },
}

#[derive(Serialize, Deserialize)]
pub enum Reply {
    Bot(Result<crate::bot::Snapshot, String>),
    BotPrompts(Result<crate::bot::prompts::Page, String>),
    ProjectMemory(Result<Vec<crate::project_memory::Fact>, String>),
    ProjectMemoryPreference(Result<bool, String>),
    Installed(Vec<BackendId>),
    Models(Result<Vec<ModelProvider>, RuntimeErrorKind>),
    Usage(Option<Vec<Window>>),
    Saved(Result<(), String>),
    UsageStatistics(Result<crate::usage_stats::Page, String>),
}
