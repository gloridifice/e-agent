//! Detached subscription usage. No account identifiers or native payloads leave the adapters.
use std::path::Path;

use e_runtime::BackendId;

use crate::backends::{antigravity, claude, codex};

pub(crate) mod window;
pub use window::Window;

pub const SUPPORTED: [BackendId; 3] = [BackendId::Codex, BackendId::Claude, BackendId::Antigravity];

/// Empty means no applicable windows; `None` indicates a failed probe.
pub async fn read(id: BackendId, cwd: &Path) -> Option<Vec<Window>> {
    let mut windows = match id {
        BackendId::Codex => codex::usage(cwd).await?,
        BackendId::Claude => claude::usage(cwd).await?,
        BackendId::Antigravity => antigravity::usage(cwd).await?,
        _ => return None,
    };
    windows.sort_by_key(|w| w.remaining);
    windows.truncate(16);
    Some(windows)
}
