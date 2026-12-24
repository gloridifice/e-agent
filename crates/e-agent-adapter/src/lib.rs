//! Shared launch infrastructure and host-facing contracts for native workers.

#[cfg(all(windows, debug_assertions, feature = "acceptance"))]
pub mod acceptance;
pub mod dispatch;
pub mod jsonl;
pub mod mcp;
pub mod path;
pub mod permission;
pub mod process;
pub mod usage;
