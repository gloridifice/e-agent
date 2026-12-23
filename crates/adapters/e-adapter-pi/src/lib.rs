#![forbid(unsafe_code)]

//! Native Pi RPC adapter and session lifecycle.

mod permission;
pub const PERMISSION_HANDLER: &dyn e_agent_adapter::permission::Handler = &permission::Handler;

pub mod adapter;
mod checkpoint;
mod compaction_store;
mod companion;
mod discovery;
mod dispatch_worker;
pub mod framing;
pub mod process;
pub mod protocol;
pub mod session_index;
mod session_runtime;
pub mod session_worker;
mod shared_steering;
pub mod side;

pub use discovery::discover_models;
pub use permission::child_review;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Availability {
    pub attached_session: Option<String>,
    pub saved_session: bool,
    pub side_sessions: bool,
}
