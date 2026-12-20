//! Host selection and subscription lifetime, independent of the UI and server storage.
#![forbid(unsafe_code)]

pub mod conversation;
pub mod devices;
pub mod directory;
#[cfg(any(feature = "lan", feature = "direct"))]
pub mod fleet;
#[cfg(feature = "local")]
mod local;
#[cfg(any(feature = "lan", feature = "direct"))]
pub mod visitor;

#[cfg(feature = "local")]
pub use local::LocalHost;
