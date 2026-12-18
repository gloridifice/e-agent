#![forbid(unsafe_code)]

//! Native Pi RPC adapter and session lifecycle.

pub(crate) use crate::permissions::Pi as PermissionHandler;

pub mod adapter;
mod checkpoint;
mod compaction_store;
mod companion;
mod constrained_child;
mod discovery;
pub mod framing;
pub mod process;
pub mod protocol;
pub mod session_index;
pub mod session_runtime;
pub mod session_worker;
mod shared_steering;
pub mod side;

pub use discovery::discover_models;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Availability {
    pub attached_session: Option<String>,
    pub saved_session: bool,
    pub side_sessions: bool,
}
