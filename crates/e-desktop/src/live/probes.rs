use std::{collections::HashMap, path::PathBuf, time::Duration};

use e_client::LocalHost;
use e_runtime::{
    AgentLifecycle, BackendId, RuntimeErrorKind,
    agent::ModelProvider,
    local_catalog::{USAGE_AGENTS, Window},
};
use tokio::task::{AbortHandle, JoinSet};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Models,
    Usage,
}

pub(super) enum Probe {
    Models(BackendId, Result<Vec<ModelProvider>, RuntimeErrorKind>),
    Usage(BackendId, Option<Vec<Window>>),
}

pub(super) struct Probes {
    host: LocalHost,
    cwd: PathBuf,
    jobs: JoinSet<Probe>,
    active: HashMap<(BackendId, Kind), AbortHandle>,
}

impl Probes {
    pub(super) fn new(host: LocalHost, cwd: PathBuf) -> Self {
        Self {
            host,
            cwd,
            jobs: JoinSet::new(),
            active: HashMap::new(),
        }
    }

    pub(super) fn pending(&self, id: BackendId) -> bool {
        self.active.contains_key(&(id, Kind::Models))
    }

    pub(super) fn cancel_models(&mut self, id: BackendId) {
        if let Some(handle) = self.active.remove(&(id, Kind::Models)) {
            handle.abort();
        }
    }

    fn schedule(&mut self, id: BackendId, kind: Kind, delay: Duration) {
        if self.active.contains_key(&(id, kind)) {
            return;
        }
        let host = self.host.clone();
        let cwd = self.cwd.clone();
        let handle = self.jobs.spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            match kind {
                Kind::Models => Probe::Models(id, host.discover_models(id, cwd).await),
                Kind::Usage => Probe::Usage(id, host.subscription_usage(id, cwd).await),
            }
        });
        self.active.insert((id, kind), handle);
    }

    pub(super) async fn next(&mut self) -> Option<Probe> {
        while let Some(result) = self.jobs.join_next_with_id().await {
            let Ok((task, probe)) = result else { continue };
            let key = match probe {
                Probe::Models(id, _) => (id, Kind::Models),
                Probe::Usage(id, _) => (id, Kind::Usage),
            };
            // A queued completion may belong to an earlier registration.
            if self
                .active
                .get(&key)
                .is_some_and(|handle| handle.id() == task)
            {
                self.active.remove(&key);
                if key.1 == Kind::Usage {
                    self.schedule(key.0, Kind::Usage, Duration::from_secs(300));
                }
                return Some(probe);
            }
        }
        None
    }
}

impl AgentLifecycle for Probes {
    fn register(&mut self, id: BackendId) {
        if id != BackendId::Dsh {
            self.schedule(id, Kind::Models, Duration::ZERO);
        }
        if USAGE_AGENTS.contains(&id) {
            self.schedule(id, Kind::Usage, Duration::ZERO);
        }
    }

    fn unregister(&mut self, id: BackendId) {
        self.cancel_models(id);
        if let Some(handle) = self.active.remove(&(id, Kind::Usage)) {
            handle.abort();
        }
    }
}
