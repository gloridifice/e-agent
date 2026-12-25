use std::io;

use e_runtime::{
    local_ipc::Connection,
    shared_session::{ClientMessage, FrontendPresence, PresenceSnapshot, MAX_PRESENCE_IDS},
};
use tokio::{sync::watch, time::timeout};

use crate::storage::ConversationId;

use super::{closed, Registry, WRITE_TIMEOUT};

pub(super) struct Current {
    frontend: watch::Receiver<Option<FrontendPresence>>,
    observation: std::sync::Arc<std::sync::RwLock<serde_json::Value>>,
}
impl Current {
    pub(super) fn frontend(&self) -> Option<FrontendPresence> {
        *self.frontend.borrow()
    }

    pub(super) fn observed(&self) -> Option<serde_json::Value> {
        self.frontend()?;
        Some(self.observation.read().unwrap().clone())
    }
}

pub(super) struct Publisher {
    current: watch::Sender<Option<FrontendPresence>>,
    observation: std::sync::Arc<std::sync::RwLock<serde_json::Value>>,
    changed: watch::Sender<()>,
}

pub(super) fn channel(changed: watch::Sender<()>) -> (Publisher, Current) {
    let (current, receiver) = watch::channel(None);
    let observation = std::sync::Arc::new(std::sync::RwLock::new(serde_json::Value::Null));
    (
        Publisher {
            current,
            changed,
            observation: observation.clone(),
        },
        Current {
            frontend: receiver,
            observation,
        },
    )
}

impl Publisher {
    pub(super) fn observe(&self, value: serde_json::Value) {
        *self.observation.write().unwrap() = value;
    }

    pub(super) fn publish(&self, presence: Option<FrontendPresence>) {
        if self.current.send_if_modified(|current| {
            let changed = *current != presence;
            *current = presence;
            changed
        }) {
            self.changed.send_replace(());
        }
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        self.publish(None);
    }
}

pub(super) async fn watch(
    registry: &Registry,
    connection: Connection,
    conversations: Vec<String>,
) -> io::Result<()> {
    if conversations.is_empty() || conversations.len() > MAX_PRESENCE_IDS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid presence batch size",
        ));
    }
    let mut ids = conversations
        .iter()
        .map(|id| ConversationId::parse(id))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    ids.sort_unstable();
    ids.dedup();
    let ids = timeout(WRITE_TIMEOUT, registry.store.recoverable_ids(ids))
        .await?
        .map_err(io::Error::other)?;

    let (mut reader, mut writer) = connection.split();
    let mut changed = registry.presence_changed.subscribe();
    tokio::select! {
        result = async {
            let mut last = None;
            loop {
                // Mark earlier notices seen before sampling; a concurrent change
                // after this point triggers a second sample rather than being lost.
                changed.borrow_and_update();
                let snapshot = snapshot(registry, &ids);
                if last.as_ref() != Some(&snapshot) {
                    timeout(WRITE_TIMEOUT, writer.send(&snapshot)).await??;
                    last = Some(snapshot);
                }
                changed.changed().await.map_err(closed)?;
            }
        } => result,
        result = reader.recv::<ClientMessage>() => match result? {
            None => Ok(()),
            Some(_) => Err(io::Error::new(io::ErrorKind::InvalidData, "presence connection is read-only")),
        },
    }
}

fn snapshot(registry: &Registry, ids: &[ConversationId]) -> PresenceSnapshot {
    let sessions = registry.sessions.lock().unwrap();
    // No actor, or no lease held by that actor, means unknown. A stored
    // conversation out of this registry may be owned by an in-process runner.
    let rows = ids
        .iter()
        .filter_map(|id| {
            let session = sessions.entries.get(id)?;
            let presence = session.presence.frontend()?;
            Some((id.as_str().to_owned(), presence))
        })
        .collect();
    PresenceSnapshot { rows }
}
