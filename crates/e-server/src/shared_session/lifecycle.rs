use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{
    sync::watch,
    time::{sleep_until, Instant},
};

const GRACE: Duration = Duration::from_secs(2);

pub(super) struct Lifecycle {
    state: Mutex<State>,
    deadline: watch::Sender<Option<Instant>>,
    stop: watch::Sender<bool>,
}

#[derive(Default)]
struct State {
    attached_once: bool,
    attachments: usize,
    actors: HashMap<u64, Session>,
    deadline: Option<Instant>,
}

#[derive(Default)]
struct Session {
    processing: bool,
    idle: bool,
    pi_fence: Option<watch::Receiver<bool>>,
}

impl Session {
    fn fence_changed(&self) -> bool {
        self.pi_fence
            .as_ref()
            .is_some_and(|fence| !matches!(fence.has_changed(), Ok(false)))
    }
}

impl State {
    fn eligible(&self) -> bool {
        self.attached_once
            && self.attachments == 0
            && self
                .actors
                .values()
                .all(|actor| actor.idle && !actor.fence_changed())
    }

    fn deadline(&self) -> Option<Instant> {
        // A handler in progress can still discover work. Keep the current grace
        // if it returns to the same idle state, but don't commit while it runs.
        self.deadline
            .filter(|_| self.actors.values().all(|actor| !actor.processing))
    }
}

impl Lifecycle {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::default(),
            deadline: watch::channel(None).0,
            stop: watch::channel(false).0,
        })
    }

    fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.state.lock().unwrap();
        let result = change(&mut state);
        if !self.stopping() && state.eligible() {
            state.deadline.get_or_insert_with(|| Instant::now() + GRACE);
        } else {
            state.deadline = None;
        }
        let next = state.deadline();
        self.deadline.send_if_modified(|current| {
            let changed = *current != next;
            *current = next;
            changed
        });
        result
    }

    pub(super) fn reserve(self: &Arc<Self>) -> Option<Attachment> {
        self.update(|state| {
            if self.stopping() {
                return None;
            }
            state.attachments += 1;
            Some(Attachment(self.clone()))
        })
    }

    pub(super) fn actor(self: &Arc<Self>, id: u64) -> Activity {
        self.update(|state| state.actors.insert(id, Session::default()));
        Activity {
            lifecycle: self.clone(),
            id,
        }
    }

    pub(super) fn stop_signal(&self) -> watch::Receiver<bool> {
        self.stop.subscribe()
    }

    pub(super) fn stopping(&self) -> bool {
        *self.stop.borrow()
    }

    pub(super) fn stop(&self) {
        self.update(|_| self.stop.send_replace(true));
    }

    pub(super) async fn stop_when_idle(&self) {
        let mut deadlines = self.deadline.subscribe();
        loop {
            let deadline = *deadlines.borrow_and_update();
            if let Some(deadline) = deadline {
                tokio::select! {
                    _ = deadlines.changed() => continue,
                    _ = sleep_until(deadline) => (),
                }
                // Commit under the same lock as attach admission and actor activity.
                if self.update(|state| {
                    if state.deadline().is_some_and(|due| due <= Instant::now()) && state.eligible()
                    {
                        self.stop.send_replace(true);
                        true
                    } else {
                        false
                    }
                }) {
                    return;
                }
            } else {
                let _ = deadlines.changed().await;
            }
        }
    }
}

pub(super) struct Attachment(Arc<Lifecycle>);

impl Attachment {
    pub(super) fn confirm(&self) {
        self.0.update(|state| state.attached_once = true);
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        self.0.update(|state| state.attachments -= 1);
    }
}

pub(super) struct Activity {
    lifecycle: Arc<Lifecycle>,
    id: u64,
}

impl Activity {
    pub(super) fn stop_signal(&self) -> watch::Receiver<bool> {
        self.lifecycle.stop_signal()
    }

    pub(super) fn begin(&self) -> bool {
        self.lifecycle.update(|state| {
            if self.lifecycle.stopping() {
                return false;
            }
            state.actors.get_mut(&self.id).unwrap().processing = true;
            true
        })
    }

    pub(super) fn report(&self, idle: bool, pi_fence: Option<watch::Receiver<bool>>) {
        self.lifecycle.update(|state| {
            let session = state.actors.get_mut(&self.id).unwrap();
            if session.fence_changed() {
                state.deadline = None;
            }
            *session = Session {
                processing: false,
                idle,
                pi_fence,
            };
        });
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        self.lifecycle.update(|state| state.actors.remove(&self.id));
    }
}
