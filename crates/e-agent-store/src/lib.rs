//! Local storage. Only host composition needs the leased conversation writer.

#[cfg(feature = "host")]
pub mod artifacts;
#[cfg(feature = "host")]
pub mod storage;
#[cfg(feature = "host")]
pub mod worktrees;

#[cfg(not(feature = "host"))]
#[allow(dead_code)]
mod artifacts;
#[cfg(not(feature = "host"))]
#[allow(dead_code, unused_imports)]
mod storage;
#[cfg(not(feature = "host"))]
#[allow(dead_code)]
mod worktrees;

pub mod offline {
    pub use crate::storage::{
        config_root, ensure_private_directory, initialize_environment, resolve_state_root,
        BotIndex, ConfigEdit, ConflictReason, ContextKind, ContextQuery, ContextRange,
        ConversationId, Error, Inspection, UsedModel, WorkspaceMaintenance,
        DEFAULT_CONVERSATION_TITLE, MAX_SAVED_COMPOSER_BYTES, MAX_TEXT_BYTES,
    };
}
