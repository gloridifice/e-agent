//! Host selection and subscription lifetime, independent of the UI and server storage.
#![forbid(unsafe_code)]

pub mod devices;
pub mod directory;
#[cfg(feature = "lan")]
pub mod fleet;
mod local;
#[cfg(feature = "lan")]
pub mod visitor;

pub use local::LocalHost;
