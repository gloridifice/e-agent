//! Detached metadata discovery shared by both native frontends.
use std::{collections::HashMap, path::PathBuf};

use e_runtime::{agent::ModelProvider, AgentLifecycle, AgentRegistry, BackendId, RuntimeError};
use tokio::task::{AbortHandle, JoinSet};

use crate::{backends::pi, delegation::NativeLaunch};

type Directory = Result<Vec<ModelProvider>, RuntimeError>;

pub struct ModelProbes {
    cwd: PathBuf,
    executable: Option<(BackendId, PathBuf)>,
    active: HashMap<BackendId, AbortHandle>,
    jobs: JoinSet<(BackendId, Directory)>,
}

impl ModelProbes {
    pub fn new(
        agents: &AgentRegistry,
        cwd: PathBuf,
        executable: Option<(BackendId, PathBuf)>,
    ) -> Self {
        let mut probes = Self {
            cwd,
            executable,
            active: HashMap::new(),
            jobs: JoinSet::new(),
        };
        agents.apply(None, &mut probes);
        probes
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
        if !Self::supported(id) || self.active.contains_key(&id) {
            return;
        }
        let cwd = self.cwd.clone();
        let executable = self
            .executable
            .as_ref()
            .filter(|(owner, _)| *owner == id)
            .map(|(_, path)| path.clone());
        let handle = self.jobs.spawn(async move {
            let result = if id == BackendId::Pi {
                let mut options = pi::process::PiLaunchOptions::for_cwd(cwd);
                if let Some(path) = executable {
                    options.executable = path.to_string_lossy().into_owned();
                }
                pi::discover_models(&options).await
            } else {
                let mut launch = NativeLaunch::defaults(id, cwd);
                if executable.is_some() {
                    launch = launch.with_executable(executable);
                }
                launch.discover_models().await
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

#[cfg(test)]
mod tests {
    use super::*;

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
