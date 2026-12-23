//! DeepSeek Harness ACP over child-process stdio.

mod acp;
pub use acp::{configured_executable, locate_executable, open, open_dispatch, MAX_TEXT};
mod catalog;
mod discovery;
pub use discovery::discover_models;

pub const PERMISSION_HANDLER: &dyn e_agent_adapter::permission::Handler =
    &e_agent_acp::permission::Acp;
