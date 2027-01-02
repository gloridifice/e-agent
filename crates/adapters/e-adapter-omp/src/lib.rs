//! Oh My Pi ACP over child-process stdio.

mod acp;
pub use acp::{
    configured_executable, locate_executable, open_dispatch, open_shared_dispatch, MAX_TEXT,
};
mod catalog;

pub use acp::discover_models;
pub const PERMISSION_HANDLER: &dyn e_agent_adapter::permission::Handler =
    &e_agent_acp::permission::Acp;
mod omp_notice {
    pub const INSTALL: &str = "Install Oh My Pi from https://github.com/can1357/oh-my-pi";
    pub const MISSING: &str = "OMP CLI missing. Put omp on PATH or set EAGENT_OMP_ACP_EXECUTABLE.";
    pub const INCOMPATIBLE: &str = "Expected omp acp with ACP v1.";
    pub const STARTUP: &str = "Could not start omp acp.";
    pub const AUTH: &str = "Check OMP provider credentials.";
    pub const TIMEOUT: &str = "OMP ACP startup timed out.";
}
