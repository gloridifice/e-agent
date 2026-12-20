//! Detached metadata discovery shared by both native frontends.
use std::{collections::HashMap, path::PathBuf};

use e_runtime::{agent::ModelProvider, AgentLifecycle, AgentRegistry, BackendId, RuntimeError};
use tokio::task::{AbortHandle, JoinSet};

use crate::{
    backends::{claude, cursor, dsh, pi},
    delegation::NativeLaunch,
};

/// Filesystem lookup only. Run off the UI thread; never launch a CLI or use an installer fallback.
pub fn installed_agents() -> Vec<BackendId> {
    let cwd = std::env::current_dir().unwrap_or_default();
    BackendId::ALL
        .into_iter()
        .filter(|&id| match id {
            BackendId::Claude => claude::cli_available(),
            BackendId::Cursor => cursor::cli_available(),
            BackendId::Pi => pi::process::PiLaunchOptions::for_cwd(cwd.clone())
                .locate_executable()
                .is_some(),
            BackendId::Dsh if !dsh::acp::requested() => {
                dsh::dsh_env::installed_executable().is_some()
            }
            BackendId::Codex | BackendId::Antigravity | BackendId::Dsh => {
                NativeLaunch::defaults(id, cwd.clone())
                    .locate_executable()
                    .is_some()
            }
        })
        .collect()
}

type Directory = Result<Vec<ModelProvider>, RuntimeError>;

pub struct ModelProbes {
    cwd: PathBuf,
    executable: Option<(BackendId, PathBuf)>,
    desktop: bool,
    active: HashMap<BackendId, AbortHandle>,
    jobs: JoinSet<(BackendId, Directory)>,
}

impl ModelProbes {
    pub fn new(
        agents: &AgentRegistry,
        cwd: PathBuf,
        executable: Option<(BackendId, PathBuf)>,
    ) -> Self {
        Self::start(agents, cwd, executable, false)
    }

    pub fn for_desktop(agents: &AgentRegistry, cwd: PathBuf) -> Self {
        Self::start(agents, cwd, None, true)
    }

    fn start(
        agents: &AgentRegistry,
        cwd: PathBuf,
        executable: Option<(BackendId, PathBuf)>,
        desktop: bool,
    ) -> Self {
        let mut probes = Self {
            desktop,
            cwd,
            executable,
            active: HashMap::new(),
            jobs: JoinSet::new(),
        };
        agents.apply(None, &mut probes);
        probes
    }

    pub fn pending(&self, id: BackendId) -> bool {
        self.active.contains_key(&id)
    }

    pub fn supported(id: BackendId) -> bool {
        match id {
            BackendId::Pi | BackendId::Codex | BackendId::Antigravity => true,
            BackendId::Dsh | BackendId::Claude | BackendId::Cursor => false,
        }
    }

    pub async fn next(&mut self) -> Option<(BackendId, Directory)> {
        while let Some(result) = self.jobs.join_next_with_id().await {
            let Ok((task, (id, result))) = result else {
                continue;
            };
            // An already completed probe can outlive disable and re-enable.
            if self
                .active
                .get(&id)
                .is_some_and(|handle| handle.id() == task)
            {
                self.active.remove(&id);
                return Some((id, result));
            }
        }
        None
    }
}

impl AgentLifecycle for ModelProbes {
    fn register(&mut self, id: BackendId) {
        let desktop = self.desktop;
        let supported =
            Self::supported(id) || desktop && matches!(id, BackendId::Claude | BackendId::Cursor);
        if !supported || self.pending(id) {
            return;
        }
        let cwd = self.cwd.clone();
        let executable = self
            .executable
            .as_ref()
            .filter(|(owner, _)| *owner == id)
            .map(|(_, path)| path.clone());
        let handle = self.jobs.spawn(async move {
            let result = if desktop {
                discover_desktop(id, cwd).await
            } else {
                discover(id, cwd, executable).await
            };
            (id, result)
        });
        self.active.insert(id, handle);
    }

    fn unregister(&mut self, backend: BackendId) {
        if let Some(handle) = self.active.remove(&backend) {
            handle.abort();
        }
    }
}

pub(crate) async fn discover_desktop(id: BackendId, cwd: PathBuf) -> Directory {
    use e_runtime::RuntimeErrorKind;
    if id == BackendId::Dsh {
        return Err(RuntimeError::new(
            RuntimeErrorKind::Unsupported,
            "no detached catalog",
        ));
    }
    let mut delays = [1, 3, 8].into_iter();
    loop {
        let result = discover(id, cwd.clone(), None).await;
        let retryable = result
            .as_ref()
            .is_err_and(|e| e.kind == RuntimeErrorKind::Transport);
        let Some(delay) = delays.next().filter(|_| retryable) else {
            return result;
        };
        tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
    }
}

async fn discover(id: BackendId, cwd: PathBuf, executable: Option<PathBuf>) -> Directory {
    match id {
        BackendId::Claude => claude::discover_models(&cwd).await,
        BackendId::Cursor => cursor::discover_models(&cwd).await,
        BackendId::Pi => {
            let mut options = pi::process::PiLaunchOptions::for_cwd(cwd);
            if let Some(path) = executable {
                options.executable = path.to_string_lossy().into_owned();
            }
            pi::discover_models(&options).await
        }
        _ => {
            let mut launch = NativeLaunch::defaults(id, cwd);
            if executable.is_some() {
                launch = launch.with_executable(executable);
            }
            launch.discover_models().await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn dsh_scan_follows_selected_transport() {
        const EXPECTED: &str = "EAGENT_TEST_DSH_SCAN_EXPECTED";
        if let Ok(expected) = std::env::var(EXPECTED) {
            assert_eq!(
                installed_agents().contains(&BackendId::Dsh),
                expected == "yes"
            );
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path();
        std::fs::write(bin.join("custom.exe"), []).unwrap();
        std::fs::write(bin.join("npx.cmd"), []).unwrap();
        let check = |acp: &str, launcher: &str, expected: &str| {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("dsh_scan_follows_selected_transport")
                .env("PATH", bin)
                .env("EAGENT_EXPERIMENTAL_DSH_ACP", acp)
                .env("EAGENT_DSH_ACP_EXECUTABLE", bin.join(launcher))
                .env(EXPECTED, expected)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
        };
        check("1", "custom.exe", "yes");
        check("0", "custom.exe", "no");
        std::fs::write(bin.join("dsh.cmd"), []).unwrap();
        check("0", "missing.exe", "yes");
        check("1", "missing.exe", "no");
    }

    #[tokio::test]
    async fn only_the_current_registration_can_publish_discovery() {
        let mut disabled = AgentRegistry::default();
        for id in [BackendId::Pi, BackendId::Codex, BackendId::Antigravity] {
            disabled.set(id, false);
        }
        let mut enabled = disabled.clone();
        enabled.set(BackendId::Codex, true);
        let mut probes = ModelProbes::new(
            &disabled,
            std::env::current_dir().unwrap(),
            Some((BackendId::Codex, "invalid-relative.exe".into())),
        );
        assert!(probes.next().await.is_none());
        enabled.apply(Some(&disabled), &mut probes);
        tokio::task::yield_now().await;
        disabled.apply(Some(&enabled), &mut probes);
        assert!(probes.next().await.is_none());
        enabled.apply(Some(&disabled), &mut probes);
        assert!(matches!(
            probes.next().await,
            Some((BackendId::Codex, Err(_)))
        ));
        assert!(probes.next().await.is_none());
    }
}
