#![deny(unsafe_code)]

//! Owned native-agent contracts and bounded runtime channels.

pub mod action;
pub mod agent;
pub mod bot;
pub mod composer;
pub mod delegation_guidance;
mod duration;
#[cfg(feature = "local")]
pub mod project_memory;
pub use duration::format_duration_ms;
pub mod host_catalog;
#[cfg(feature = "lan")]
pub mod lan;
pub mod lifecycle;
pub mod link;
#[cfg(feature = "local")]
pub mod local_catalog;
#[cfg(all(feature = "local", any(unix, windows)))]
pub mod local_ipc;
pub mod mcp;
pub mod model_preferences;
pub mod operation;
#[cfg(feature = "local")]
mod submission;
#[cfg(feature = "local")]
pub use submission::*;
#[cfg(feature = "local")]
pub mod platform;
pub mod prompt;
pub mod prompt_queue;
pub mod remote;
pub mod remote_resources;
pub mod reply_citations;
pub mod resume;
pub mod session_activity;
#[cfg(any(unix, windows))]
pub mod session_client;
pub mod session_diagnostics;
mod session_frame;
pub mod shared_session;
pub mod side;
pub mod temp_paste;
pub mod tool_data;
pub mod tool_observation;
pub mod tool_snapshot;
pub mod transcript_image;
pub mod transcript_key;
pub mod usage_stats;

pub use action::{AgentRequest, PromptImage, PromptInput, PromptPart, QuestionAnswer};
pub use agent::AgentEvent;
mod agent_registry;
pub use agent_registry::{AgentLifecycle, AgentRegistry, AgentSettings};
mod approval;
#[doc(hidden)]
#[cfg(feature = "local")]
pub mod background_process;
mod history;

pub use approval::*;
pub use history::*;
pub use lifecycle::*;

use serde::{Deserialize, Serialize};

/// User-wide route stored separately from frontend presentation settings.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct CompactionModel {
    pub version: u32,
    pub provider: String,
    pub model: String,
}

impl CompactionModel {
    pub fn is_valid(&self) -> bool {
        self.version == 1 && !self.provider.trim().is_empty() && !self.model.trim().is_empty()
    }
}
