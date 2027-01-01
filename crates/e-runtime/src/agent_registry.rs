use crate::BackendId;

/// Read registration policy independently of unrelated UI settings.
#[derive(serde::Deserialize)]
pub struct AgentSettings {
    #[serde(default)]
    pub agents: AgentRegistry,
}

/// Persist names, including those belonging to newer clients.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct AgentRegistry {
    disabled: Vec<String>,
}

pub trait AgentLifecycle {
    fn register(&mut self, backend: BackendId);
    fn unregister(&mut self, backend: BackendId);
}

impl AgentRegistry {
    pub fn contains(&self, backend: BackendId) -> bool {
        backend.available_for_selection() && !self.disabled.iter().any(|id| id == backend.name())
    }

    pub fn iter(&self) -> impl Iterator<Item = BackendId> + '_ {
        BackendId::ALL.into_iter().filter(|&id| self.contains(id))
    }

    pub fn set(&mut self, backend: BackendId, enabled: bool) {
        self.disabled.retain(|id| id != backend.name());
        if !enabled {
            self.disabled.push(backend.name().into());
        }
    }

    pub fn disabled_names(&self) -> &[String] {
        &self.disabled
    }

    pub fn apply(&self, previous: Option<&Self>, listener: &mut impl AgentLifecycle) {
        for id in BackendId::ALL {
            match (
                previous.is_some_and(|old| old.contains(id)),
                self.contains(id),
            ) {
                (false, true) => listener.register(id),
                (true, false) => listener.unregister(id),
                _ => {}
            }
        }
    }
}
