//! Actors never wait for readers. Each reader diffs two bounded views, so a slow
//! consumer can miss intermediate states but not a removal or a replacement.
use super::{closed, WRITE_TIMEOUT};
use crate::storage::ConversationId;
use e_runtime::{
    local_ipc::Connection,
    session_activity::{Activity, Alert, Decision, Frame, Key, Outcome, Sample},
};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{watch, Semaphore},
    time::{timeout, Instant},
};

pub(super) const LOCAL_READERS: usize = 32;

// A replacement request can overtake STOP_SENDING or the closing IPC pipe.
// Allow one pending handoff, not an extra subscription or an unbounded queue.
#[cfg(feature = "lan")]
pub(super) struct ReaderSlots {
    active: Semaphore,
    handoff: Semaphore,
}

#[cfg(feature = "lan")]
impl ReaderSlots {
    const ACTIVE: usize = e_runtime::lan::streams::activity::READERS as usize;
    pub(super) const CAPACITY: usize = Self::ACTIVE + 1;

    pub(super) fn new() -> Self {
        Self {
            active: Semaphore::new(Self::ACTIVE),
            handoff: Semaphore::new(1),
        }
    }

    pub(super) async fn acquire(&self) -> anyhow::Result<tokio::sync::SemaphorePermit<'_>> {
        if let Ok(permit) = self.active.try_acquire() {
            return Ok(permit);
        }
        let _pending = self.handoff.try_acquire()?;
        Ok(timeout(Duration::from_secs(1), self.active.acquire()).await??)
    }
}

pub(super) struct Hub {
    current: watch::Sender<HashMap<ConversationId, Arc<Live>>>,
    local: Semaphore,
}

impl Default for Hub {
    fn default() -> Self {
        Self {
            current: watch::channel(HashMap::new()).0,
            local: Semaphore::new(LOCAL_READERS),
        }
    }
}

pub(super) struct Live {
    pub workspace: PathBuf,
    pub shared: bool,
    pub stream: String,
    state: Activity,
    decisions: [Option<Alert<Decision>>; 2],
    outcome: Option<Alert<Outcome>>,
    since: Instant,
    elapsed: Duration,
}

impl Live {
    fn elapsed(&self) -> Duration {
        if self.state.timed() {
            self.elapsed + self.since.elapsed()
        } else {
            self.elapsed
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Request {
    pub owner: Option<e_runtime::operation::Attempt>,
    pub task: Option<String>,
    pub id: String,
    pub kind: Decision,
}

#[derive(Default)]
struct DecisionSlot {
    request: Option<Request>,
    revision: u64,
}

impl DecisionSlot {
    fn update(&mut self, next: Option<Request>) {
        if next != self.request {
            if next.is_some() {
                self.revision += 1;
            }
            self.request = next;
        }
    }

    fn alert(&self) -> Option<Alert<Decision>> {
        Some(Alert {
            revision: self.revision.try_into().ok()?,
            kind: self.request.as_ref()?.kind,
        })
    }
}

pub(super) struct Publisher {
    decisions: [DecisionSlot; 2],
    outcome: Option<Alert<Outcome>>,
    hub: Arc<Hub>,
    id: ConversationId,
    stream: String,
    previous: Option<Arc<Live>>,
}

impl Publisher {
    pub(super) fn new(hub: Arc<Hub>, id: ConversationId, stream: String) -> Self {
        Self {
            hub,
            id,
            stream,
            previous: None,
            decisions: Default::default(),
            outcome: None,
        }
    }

    pub(super) fn alerts(&mut self, requests: [Option<Request>; 2], outcome: Option<Outcome>) {
        for (slot, request) in self.decisions.iter_mut().zip(requests) {
            slot.update(request);
        }
        if let Some(kind) = outcome {
            let revision = self.outcome.map_or(1, |old| old.revision.get() + 1);
            self.outcome = Some(Alert {
                revision: revision.try_into().unwrap(),
                kind,
            });
        }
    }

    pub(super) fn publish(&mut self, workspace: &Path, shared: bool, state: Activity) {
        let decisions = self.decisions.each_ref().map(DecisionSlot::alert);
        if self.previous.as_ref().is_some_and(|old| {
            old.decisions == decisions
                && old.outcome == self.outcome
                && old.state == state
                && old.shared == shared
                && old.workspace.as_os_str() == workspace.as_os_str()
        }) {
            return;
        }
        let (since, elapsed) = match self.previous.as_ref() {
            Some(old) if old.state == state => (old.since, old.elapsed),
            Some(old) if state.timed() || state == Activity::Blocked => {
                (Instant::now(), old.elapsed())
            }
            _ => (Instant::now(), Duration::ZERO),
        };
        let next = Arc::new(Live {
            workspace: workspace.to_owned(),
            shared,
            state,
            decisions,
            outcome: self.outcome,
            stream: self.stream.clone(),
            since,
            elapsed,
        });
        self.hub.current.send_modify(|rows| {
            rows.insert(self.id.clone(), next.clone());
        });
        self.previous = Some(next);
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        self.hub.current.send_if_modified(|rows| {
            if rows
                .get(&self.id)
                .is_some_and(|row| row.stream == self.stream)
            {
                rows.remove(&self.id);
                true
            } else {
                false
            }
        });
    }
}

pub(super) type View = HashMap<Key, Arc<Live>>;

#[derive(Default)]
pub(super) struct Cursor {
    previous: View,
    sequence: u64,
}

impl Cursor {
    #[cfg(feature = "lan")]
    pub(super) fn known(&self, key: &Key, live: &Live) -> bool {
        self.previous
            .get(key)
            .is_some_and(|old| old.stream == live.stream)
    }

    pub(super) fn diff(&mut self, current: View) -> Option<Frame> {
        let mut changes: Vec<_> = self
            .previous
            .keys()
            .filter(|key| !current.contains_key(key))
            .map(|key| (key.clone(), None))
            .collect();
        for (key, live) in &current {
            let audience = usize::from(key.mount.is_some());
            if !self.previous.get(key).is_some_and(|old| {
                Arc::ptr_eq(old, live)
                    || (old.stream == live.stream
                        && old.state == live.state
                        && old.since == live.since
                        && old.decisions[audience] == live.decisions[audience]
                        && old.outcome == live.outcome)
            }) {
                changes.push((
                    key.clone(),
                    Some(Sample {
                        stream: live.stream.clone(),
                        state: live.state,
                        decision: live.decisions[audience],
                        outcome: live.outcome,
                        elapsed_ms: live.elapsed().as_millis() as u64,
                    }),
                ));
            }
        }
        if self.sequence != 0 && changes.is_empty() {
            return None;
        }
        let sequence = self.sequence;
        self.sequence += 1;
        self.previous = current;
        Some(Frame { sequence, changes })
    }
}

impl Hub {
    pub(super) fn subscribe(&self) -> watch::Receiver<HashMap<ConversationId, Arc<Live>>> {
        self.current.subscribe()
    }

    pub(super) async fn watch(&self, connection: Connection) -> io::Result<()> {
        let _slot = self.local.try_acquire().map_err(io::Error::other)?;
        let (mut reader, mut writer) = connection.split();
        let mut updates = self.subscribe();
        let mut cursor = Cursor::default();
        tokio::select! {
            _ = reader.recv::<()>() => Ok(()),
            result = async {
                loop {
                    let current = updates.borrow_and_update().iter().map(|(id, row)| (Key { mount: None, conversation: id.as_str().into() }, row.clone())).collect();
                    if let Some(frame) = cursor.diff(current) {
                        timeout(WRITE_TIMEOUT, writer.send(&frame)).await??;
                    }
                    updates.changed().await.map_err(closed)?;
                }
            } => result,
        }
    }
}
