use std::{io, sync::Arc, time::Duration};

use e_runtime::{
    local_ipc::Connection,
    shared_session::{ClientMessage, FrontendPresence, PresenceSnapshot, MAX_PRESENCE_IDS},
};
use tokio::{
    sync::{watch, Notify},
    time::{timeout, Instant},
};

use crate::storage::ConversationId;

use super::{closed, Registry, WRITE_TIMEOUT};

const OBSERVATION_INTERVAL: Duration = Duration::from_millis(100);
const OBSERVATION_WAIT: Duration = Duration::from_millis(250);

#[derive(Clone)]
pub(super) struct Current {
    pub(super) work: watch::Receiver<super::actor::work::Phase>,
    pub(super) target: watch::Receiver<Option<e_runtime::bot::Target>>,
    frontend: watch::Receiver<Option<FrontendPresence>>,
    observation: watch::Receiver<Option<serde_json::Value>>,
    requested: Arc<Notify>,
}
impl Current {
    pub(super) fn frontend(&self) -> Option<FrontendPresence> {
        *self.frontend.borrow()
    }

    pub(super) async fn observed(&self) -> Option<serde_json::Value> {
        self.frontend()?;
        let mut observation = self.observation.clone();
        observation.borrow_and_update();
        self.requested.notify_one();
        // Mutual observations must release both actor loops even if neither can sample yet.
        let _ = timeout(OBSERVATION_WAIT, observation.changed()).await;
        self.frontend()?;
        let value = observation.borrow().clone();
        value
    }
}

pub(super) struct Publisher {
    pub(super) work: watch::Sender<super::actor::work::Phase>,
    target: watch::Sender<Option<e_runtime::bot::Target>>,
    current: watch::Sender<Option<FrontendPresence>>,
    observation: watch::Sender<Option<serde_json::Value>>,
    requested: Arc<Notify>,
    next_sample: Instant,
    changed: watch::Sender<()>,
}

pub(super) fn channel(changed: watch::Sender<()>) -> (Publisher, Current) {
    let (work, interval) = watch::channel(super::actor::work::Phase::Unavailable);
    let (target, activity) = watch::channel(None);
    let (current, receiver) = watch::channel(None);
    let (observation, sampled) = watch::channel(None);
    let requested = Arc::new(Notify::new());
    (
        Publisher {
            work,
            target,
            current,
            changed,
            observation,
            requested: requested.clone(),
            next_sample: Instant::now(),
        },
        Current {
            work: interval,
            target: activity,
            frontend: receiver,
            observation: sampled,
            requested,
        },
    )
}

impl Publisher {
    pub(super) fn publish_target(&self, target: Option<e_runtime::bot::Target>) -> bool {
        // Only membership and assignment fences invalidate the private Bot catalog.
        let mut invalidate = false;
        self.target.send_if_modified(|old| {
            if *old == target {
                return false;
            }
            invalidate = old.as_ref().map(|t| &t.stop) != target.as_ref().map(|t| &t.stop);
            *old = target;
            true
        });
        invalidate
    }

    pub(super) async fn observation_requested(&self) {
        // Keep the demand permit until the throttle expires so select cancellation is safe.
        tokio::time::sleep_until(self.next_sample).await;
        self.requested.notified().await;
    }

    pub(super) fn observe(&mut self, value: serde_json::Value) {
        self.observation.send_replace(Some(value));
        self.next_sample = Instant::now() + OBSERVATION_INTERVAL;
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test(start_paused = true)]
    async fn observation_demand_coalesces_and_survives_select_cancellation() {
        let (changed, _) = watch::channel(());
        let (mut publisher, current) = channel(changed);
        publisher.publish(Some(FrontendPresence::Unattached));
        publisher.observe(json!({"status": "idle"}));
        assert!(
            timeout(Duration::from_secs(1), publisher.observation_requested())
                .await
                .is_err(),
            "idle actors must not sample without demand"
        );

        let requested_at = Instant::now();
        let (first, second, ()) = tokio::join!(current.observed(), current.observed(), async {
            publisher.observation_requested().await;
            publisher.observe(json!({"status": "running"}));
        });
        assert_eq!(first, Some(json!({"status": "running"})));
        assert_eq!(second, first);
        assert_eq!(Instant::now(), requested_at);

        let started = Instant::now();
        let (sample, ()) = tokio::join!(current.observed(), async {
            assert!(
                timeout(Duration::from_millis(50), publisher.observation_requested())
                    .await
                    .is_err()
            );
            publisher.observation_requested().await;
            publisher.observe(json!({"status": "waiting"}));
        });
        assert_eq!(sample, Some(json!({"status": "waiting"})));
        assert_eq!(Instant::now() - started, OBSERVATION_INTERVAL);
    }

    #[tokio::test(start_paused = true)]
    async fn mutual_observations_have_bounded_wait_and_retired_actors_are_unknown() {
        let (changed, _) = watch::channel(());
        let (mut a, current_a) = channel(changed.clone());
        let (mut b, current_b) = channel(changed);
        a.publish(Some(FrontendPresence::Controller));
        b.publish(Some(FrontendPresence::ObserversOnly));
        a.observe(json!({"status": "running", "sampled_unix_ms": 1}));
        b.observe(json!({"status": "idle", "sampled_unix_ms": 2}));
        let started = Instant::now();
        let (from_b, from_a) = tokio::join!(current_b.observed(), current_a.observed());
        assert_eq!(Instant::now() - started, OBSERVATION_WAIT);
        assert_eq!(
            from_b,
            Some(json!({"status": "idle", "sampled_unix_ms": 2}))
        );
        assert_eq!(
            from_a,
            Some(json!({"status": "running", "sampled_unix_ms": 1}))
        );
        a.observation_requested().await;
        b.observation_requested().await;
        drop(a);
        assert_eq!(current_a.observed().await, None);
        let (sample, ()) = tokio::join!(current_b.observed(), async { drop(b) });
        assert_eq!(sample, None);
    }
}
