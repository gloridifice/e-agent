//! Native agent backends. Provider contracts stay behind the composition boundary.

#[cfg(feature = "acceptance")]
pub mod acceptance;
pub mod artifacts;
mod backends;
#[doc(hidden)]
pub mod cli;
#[doc(hidden)]
pub mod delegation;
pub mod history;
pub mod host_catalog;
#[doc(hidden)]
pub mod live_transcript;
pub(crate) mod model_aliases;
pub mod model_probes;
mod native_acp;
mod native_process;
mod permissions;
mod prompts;
pub mod remote_resources;
#[doc(hidden)]
pub mod shared_session;
pub mod storage;
mod tool_privacy;
pub mod usage;
#[doc(hidden)]
pub mod worktrees;

/// In-process composition entry points used until the frontend migrates to IPC.
#[doc(hidden)]
pub mod composition {
    pub mod antigravity {
        pub use crate::backends::antigravity::AntigravityFactory;
    }

    pub mod claude {
        pub use crate::backends::claude::ClaudeFactory;
    }

    pub mod codex {
        pub use crate::backends::codex::CodexFactory;
    }

    pub mod dsh {
        pub use crate::backends::dsh::{
            bridge, discover_models, launcher, protocol, runtime, setup,
        };
    }

    pub mod pi {
        pub use crate::backends::pi::{
            adapter, discover_models, process, protocol, session_index, session_worker, side,
            Availability,
        };
    }
}
