//! Detached subscription usage. No account identifiers or native payloads leave the adapters.
use std::path::Path;

use chrono::{DateTime, Utc};
use e_runtime::BackendId;

use crate::backends::{antigravity, claude, codex};

pub const SUPPORTED: [BackendId; 3] = [BackendId::Codex, BackendId::Claude, BackendId::Antigravity];

#[derive(Debug, Clone)]
pub struct Window {
    pub group: String,
    pub minutes: u32,
    pub remaining: u8,
    pub resets_at: Option<DateTime<Utc>>,
}

impl Window {
    pub(crate) fn new(
        group: &str,
        minutes: u32,
        remaining: f64,
        resets_at: Option<DateTime<Utc>>,
    ) -> Option<Self> {
        if !(0.0..=100.0).contains(&remaining)
            || minutes == 0
            || group.len() > 96
            || group.contains(char::is_control)
        {
            return None;
        }
        Some(Self {
            group: group.into(),
            minutes,
            remaining: remaining.round() as u8,
            resets_at: resets_at.filter(|t| t.timestamp() > 0),
        })
    }
}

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
