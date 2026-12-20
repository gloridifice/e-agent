//! Read-only checkout status shared by the local project tree and the LAN host.
use serde::{Deserialize, Serialize};
#[cfg(feature = "local")]
use std::{path::Path, process::Command};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Branch {
    pub name: String,
    pub dirty: bool,
    pub behind: u64,
    pub ahead: u64,
}

impl Branch {
    pub const NAME: &'static [&'static str] = &["branch", "--show-current"];
    pub const DIVERGENCE: &'static [&'static str] =
        &["rev-list", "--left-right", "--count", "@{upstream}...HEAD"];
    pub const DIRTY: &'static [&'static str] = &["diff-index", "--quiet", "HEAD", "--"];

    pub fn valid(&self) -> bool {
        self.name.len() <= 512
            && crate::tool_data::literal_tool_text(&self.name, 512, false).is_some()
    }

    #[cfg(feature = "local")]
    pub fn command(path: &Path) -> Command {
        let mut command = crate::background_process::command("git");
        for key in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_PREFIX",
            "GIT_NAMESPACE",
        ] {
            command.env_remove(key);
        }
        command
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .arg("-C")
            .arg(path);
        command
    }

    pub fn from_status(name: String, dirty: bool, divergence: Option<&str>) -> Self {
        let (behind, ahead) = divergence
            .and_then(|s| {
                let mut counts = s.split_whitespace();
                Some((counts.next()?.parse().ok()?, counts.next()?.parse().ok()?))
            })
            .unwrap_or_default();
        Self {
            name,
            dirty,
            behind,
            ahead,
        }
    }
}
