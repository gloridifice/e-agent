//! Native DSH protocol, service lifecycle, and setup.

pub(crate) mod permission;

pub(crate) mod acp;
pub mod bridge;
pub mod bridge_io;
mod discovery;
pub mod dsh_env;
pub mod launcher;
pub mod protocol;
pub mod runtime;
pub mod setup;
pub mod transport_port;

pub use discovery::discover_models;
