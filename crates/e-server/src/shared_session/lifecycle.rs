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
    peers: HashMap<Option<u32>, usize>,
    actors: HashMap<u64, Session>,
    deadline: Option<Instant>,
    update_shutdown: bool,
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

    fn inspect(&self, requester: Option<u32>) -> (usize, usize) {
        let active_work = self
            .actors
            .values()
            .filter(|actor| actor.processing || !actor.idle || actor.fence_changed())
            .count();
        let other_clients = self
            .peers
            .iter()
            .map(|(pid, count)| match pid {
                None => *count,
                Some(_) => usize::from(*pid != requester),
            })
            .sum();
        (active_work, other_clients)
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
        if !self.admission_closed(&state) && state.eligible() {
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

    pub(super) fn reserve(self: &Arc<Self>, pid: Option<u32>) -> Option<Attachment> {
        self.hold(pid, false)
    }

    pub(super) fn observe(self: &Arc<Self>, pid: Option<u32>) -> Option<Attachment> {
        self.hold(pid, true)
    }

    fn hold(self: &Arc<Self>, pid: Option<u32>, observer: bool) -> Option<Attachment> {
        self.update(|state| {
            if self.admission_closed(state) {
                return None;
            }
            *state.peers.entry(pid).or_default() += 1;
            if !observer {
                state.attachments += 1;
            }
            Some(Attachment {
                lifecycle: self.clone(),
                pid,
                observer,
            })
        })
    }

    pub(super) fn inspect(&self, requester: Option<u32>) -> (usize, usize) {
        self.state.lock().unwrap().inspect(requester)
    }

    pub(super) fn try_stop_for_update(&self, requester: Option<u32>) -> Result<(), String> {
        self.update(|state| {
            if self.admission_closed(state) {
                return Err("The local service is already shutting down".into());
            }
            let (active_work, other_clients) = state.inspect(requester);
            if active_work != 0 {
                return Err(format!(
                    "Wait for {active_work} active conversations to settle"
                ));
            }
            if other_clients != 0 {
                return Err(format!(
                    "Disconnect {other_clients} other local service clients"
                ));
            }
            // Freeze admission before replying; signal teardown after the reply.
            state.update_shutdown = true;
            Ok(())
        })
    }

    pub(super) fn actor(self: &Arc<Self>, id: u64) -> Option<Activity> {
        self.update(|state| {
            if self.admission_closed(state) {
                return None;
            }
            state.actors.insert(id, Session::default());
            Some(Activity {
                lifecycle: self.clone(),
                id,
            })
        })
    }

    pub(super) fn stop_signal(&self) -> watch::Receiver<bool> {
        self.stop.subscribe()
    }

    pub(super) fn stopping(&self) -> bool {
        self.admission_closed(&self.state.lock().unwrap())
    }

    fn admission_closed(&self, state: &State) -> bool {
        state.update_shutdown || *self.stop.borrow()
    }

    pub(super) fn stop(&self) {
        self.update(|_| self.stop.send_replace(true));
    }

    pub(super) async fn wait_stopped(&self) {
        let _ = self.stop.subscribe().wait_for(|stopped| *stopped).await;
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

pub(super) struct Attachment {
    lifecycle: Arc<Lifecycle>,
    pid: Option<u32>,
    observer: bool,
}

impl Attachment {
    pub(super) fn confirm(&self) {
        self.lifecycle.update(|state| state.attached_once = true);
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        self.lifecycle.update(|state| {
            if !self.observer {
                state.attachments -= 1;
            }
            let count = state.peers.get_mut(&self.pid).unwrap();
            *count -= 1;
            if *count == 0 {
                state.peers.remove(&self.pid);
            }
        });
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
            if self.lifecycle.admission_closed(state) {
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
