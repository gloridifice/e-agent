//! Latest display facts, independent of the catalog and conversation clients.
use crate::directory::{Host, WorkspaceKey};
#[cfg(any(feature = "lan", feature = "direct"))]
use crate::visitor::RemoteWorkspace;
use e_runtime::session_activity::{Activity, Frame, Mount, Sample, MAX_ACTORS};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::watch,
    task::JoinHandle,
    time::{sleep, timeout},
};

#[derive(Clone)]
pub struct Reading {
    sample: Sample,
    received: Instant,
    baseline: [u64; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reminder {
    Decision(e_runtime::session_activity::Decision),
    Outcome(e_runtime::session_activity::Outcome),
}

impl Reading {
    fn revisions(&self) -> [u64; 2] {
        [
            self.sample.decision.map_or(0, |a| a.revision.get()),
            self.sample.outcome.map_or(0, |a| a.revision.get()),
        ]
    }

    pub fn decision_pending(&self) -> bool {
        self.sample.decision.is_some()
    }

    pub fn reminder_since(&self, previous: Option<&Self>) -> Option<Reminder> {
        let old = previous
            .filter(|r| r.stream() == self.stream())
            .map_or([0; 2], Reading::revisions);
        let [decision, outcome] = self.revisions();
        if decision > self.baseline[0].max(old[0]) {
            return self.sample.decision.map(|a| Reminder::Decision(a.kind));
        }
        if outcome > self.baseline[1].max(old[1]) && !self.decision_pending() {
            return self.sample.outcome.map(|a| Reminder::Outcome(a.kind));
        }
        None
    }

    pub fn status(&self) -> crate::conversation::Status {
        use crate::conversation::Status;
        match self.sample.state {
            Activity::Idle => Status::Idle,
            Activity::Working => Status::Working,
            Activity::Blocked => Status::Blocked,
            Activity::Background => Status::ChildrenOnly,
            Activity::Failed => Status::Failed,
        }
    }
    pub fn state(&self) -> Activity {
        self.sample.state
    }
    pub fn stream(&self) -> &str {
        &self.sample.stream
    }
    pub fn working_seconds(&self) -> Option<u64> {
        self.sample.state.timed().then(|| {
            Duration::from_millis(self.sample.elapsed_ms)
                .saturating_add(self.received.elapsed())
                .as_secs()
        })
    }
}

type Rows = HashMap<String, (Option<Mount>, Reading)>;

#[derive(Default)]
struct Projection {
    sequence: Option<u64>,
    rows: Rows,
}

impl Projection {
    fn apply(&mut self, frame: Frame, mounts: &[Mount]) -> Result<bool, ()> {
        if self.sequence.is_some_and(|last| frame.sequence <= last) {
            return Ok(false);
        }
        if frame.sequence != self.sequence.map_or(0, |n| n + 1) || !frame.valid_for(mounts) {
            return Err(());
        }
        let now = Instant::now();
        for (key, sample) in frame.changes {
            if let Some(sample) = sample {
                self.rows.insert(
                    key.conversation,
                    (
                        key.mount,
                        Reading {
                            sample,
                            received: now,
                            baseline: [0; 2],
                        },
                    ),
                );
            } else if self
                .rows
                .get(&key.conversation)
                .is_some_and(|(scope, _)| *scope == key.mount)
            {
                self.rows.remove(&key.conversation);
            }
        }
        if self.rows.len() > MAX_ACTORS {
            return Err(());
        }
        self.sequence = Some(frame.sequence);
        Ok(true)
    }
}

#[derive(Clone)]
struct Slot {
    generation: Arc<()>,
    rows: Option<Arc<Rows>>,
    mounts: Arc<HashMap<String, crate::directory::Mount>>,
    // During a handoff only these grants already have a snapshot (possibly empty).
    inherited: Option<Arc<HashSet<String>>>,
}

impl Slot {
    fn covers(&self, workspace: &str) -> bool {
        self.mounts
            .get(workspace)
            .is_some_and(|ticket| ticket.live())
            && self
                .inherited
                .as_ref()
                .is_none_or(|ids| ids.contains(workspace))
    }

    #[cfg(any(feature = "lan", feature = "direct"))]
    fn inherit(&mut self, old: &Slot, previous: &[Mount], next: &[Mount]) {
        let Some(rows) = &old.rows else { return };
        let previous: HashSet<_> = previous.iter().collect();
        let mut ids = HashSet::new();
        for mount in next {
            let id = &mount.workspace.0;
            if previous.contains(mount)
                && old.covers(id)
                && old.mounts[id].same_grant(&self.mounts[id])
            {
                ids.insert(id.clone());
            }
        }
        if !ids.is_empty() {
            self.rows = Some(Arc::new(
                rows.iter()
                    .filter(|(_, (scope, _))| {
                        scope.as_ref().is_some_and(|m| ids.contains(&m.workspace.0))
                    })
                    .map(|(id, row)| (id.clone(), row.clone()))
                    .collect(),
            ));
            self.inherited = Some(Arc::new(ids));
        }
    }
}

#[derive(Clone, Default)]
pub struct View {
    local: Option<Slot>,
    remote: HashMap<crate::directory::ServerId, Slot>,
}

impl View {
    pub fn ready(&self, workspace: Option<&WorkspaceKey>) -> bool {
        match workspace {
            None => self.local.as_ref(),
            Some(key) => self
                .remote
                .get(&key.server)
                .filter(|slot| slot.covers(&key.workspace)),
        }
        .is_some_and(|slot| slot.rows.is_some())
    }

    pub fn get(&self, workspace: Option<&WorkspaceKey>, id: &str) -> Option<&Reading> {
        let slot = match workspace {
            None => self.local.as_ref()?,
            Some(key) => self.remote.get(&key.server)?,
        };
        let (scope, reading) = slot.rows.as_ref()?.get(id)?;
        match (workspace, scope) {
            (None, None) => Some(reading),
            (Some(key), Some(mount))
                if mount.workspace.0 == key.workspace && slot.covers(&key.workspace) =>
            {
                Some(reading)
            }
            _ => None,
        }
    }

    pub fn readings(
        &self,
    ) -> impl Iterator<Item = (Option<&crate::directory::Mount>, &str, &Reading)> {
        self.local
            .iter()
            .chain(self.remote.values())
            .flat_map(|slot| {
                slot.rows.iter().flat_map(|rows| rows.iter()).filter_map(
                    move |(id, (scope, reading))| {
                        let key = match scope {
                            None => None,
                            Some(m) if slot.covers(&m.workspace.0) => {
                                Some(slot.mounts.get(&m.workspace.0)?)
                            }
                            _ => return None,
                        };
                        Some((key, id.as_str(), reading))
                    },
                )
            })
    }

    fn slot(&mut self, host: &Host) -> Option<&mut Slot> {
        match host {
            Host::Local => self.local.as_mut(),
            Host::Remote(server) => self.remote.get_mut(server),
        }
    }
}

#[derive(Clone)]
enum Source {
    #[cfg(feature = "local")]
    Local(crate::LocalHost),
    #[cfg(any(feature = "lan", feature = "direct"))]
    Remote(e_runtime::lan::visit::Transport, Vec<Mount>),
}

enum Input {
    #[cfg(feature = "local")]
    Local(e_runtime::local_ipc::Connection),
    #[cfg(any(feature = "lan", feature = "direct"))]
    Remote(e_runtime::lan::streams::activity::Reader),
}

impl Input {
    async fn next(&mut self) -> Result<Frame, ()> {
        match self {
            #[cfg(feature = "local")]
            Self::Local(stream) => stream.recv::<Frame>().await.map_err(|_| ())?.ok_or(()),
            #[cfg(any(feature = "lan", feature = "direct"))]
            Self::Remote(stream) => stream.next().await.map_err(|_| ()),
        }
    }
}

struct Feed {
    #[cfg(any(feature = "lan", feature = "direct"))]
    source: Source,
    reader: JoinHandle<()>,
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

pub struct Monitor {
    feeds: HashMap<Host, Feed>,
    view: watch::Sender<View>,
}

impl Monitor {
    pub fn new() -> (Self, watch::Receiver<View>) {
        let (view, changes) = watch::channel(View::default());
        (
            Self {
                feeds: HashMap::new(),
                view,
            },
            changes,
        )
    }

    #[cfg(feature = "local")]
    pub fn local(&mut self, host: crate::LocalHost) {
        self.start(Host::Local, Source::Local(host), HashMap::new());
    }

    /// Pass all confirmed mounts. A new transport or mount set gets a fresh reader.
    #[cfg(any(feature = "lan", feature = "direct"))]
    pub fn remote(&mut self, workspaces: impl IntoIterator<Item = RemoteWorkspace>) {
        let mut groups = HashMap::<_, Vec<_>>::new();
        for ws in workspaces.into_iter().filter(RemoteWorkspace::live) {
            groups.entry(ws.key().server.clone()).or_default().push(ws);
        }
        self.feeds.retain(
            |host, _| !matches!(host, Host::Remote(server) if !groups.contains_key(server)),
        );
        self.view.send_if_modified(|view| {
            let old = view.remote.len();
            view.remote.retain(|server, _| groups.contains_key(server));
            view.remote.len() != old
        });
        for (server, mut group) in groups {
            group.sort_by(|a, b| a.key().workspace.cmp(&b.key().workspace));
            let connection = group[0].connection.clone();
            let mounts: Vec<_> = group
                .iter()
                .map(|ws| Mount {
                    workspace: e_runtime::host_catalog::WorkspaceId(ws.key().workspace.clone()),
                    revision: ws.revision,
                })
                .collect();
            let host = Host::Remote(server.clone());
            if matches!(self.feeds.get(&host).map(|feed| &feed.source), Some(Source::Remote(old, scopes)) if old.same(&connection) && *scopes == mounts)
            {
                let view = self.view.borrow();
                let tickets = &view.remote[&server].mounts;
                if group
                    .iter()
                    .all(|ws| tickets[&ws.key().workspace].same_grant(&ws.mount))
                {
                    continue;
                }
            }
            let tickets = group
                .into_iter()
                .map(|ws| (ws.key().workspace.clone(), ws.mount))
                .collect();
            self.start(host, Source::Remote(connection, mounts), tickets);
        }
    }

    fn start(
        &mut self,
        host: Host,
        source: Source,
        mounts: HashMap<String, crate::directory::Mount>,
    ) {
        let generation = Arc::new(());
        let slot = Slot {
            generation: generation.clone(),
            rows: None,
            mounts: Arc::new(mounts),
            inherited: None,
        };
        self.view.send_modify(|view| match &host {
            Host::Local => view.local = Some(slot),
            Host::Remote(server) => {
                #[cfg(any(feature = "lan", feature = "direct"))]
                let slot = {
                    let mut slot = slot;
                    if let (
                        Some(Source::Remote(old, previous)),
                        Source::Remote(connection, next),
                        Some(current),
                    ) = (
                        self.feeds.get(&host).map(|feed| &feed.source),
                        &source,
                        view.remote.get(server),
                    ) && old.same(connection)
                    {
                        slot.inherit(current, previous, next);
                    }
                    slot
                };
                view.remote.insert(server.clone(), slot);
            }
        });
        let output = Output {
            host: host.clone(),
            generation,
            view: self.view.clone(),
        };
        let reader = tokio::spawn(output.follow(source.clone()));
        self.feeds.insert(
            host,
            Feed {
                #[cfg(any(feature = "lan", feature = "direct"))]
                source,
                reader,
            },
        );
    }
}

struct Output {
    host: Host,
    generation: Arc<()>,
    view: watch::Sender<View>,
}

impl Output {
    fn publish(&self, rows: Option<&Rows>) {
        self.view.send_if_modified(|view| {
            let Some(slot) = view.slot(&self.host) else {
                return false;
            };
            if !Arc::ptr_eq(&slot.generation, &self.generation)
                || rows.is_none() && slot.rows.is_none()
            {
                return false;
            }
            // Keep the snapshot boundary in the published view even if the UI skips frames.
            let mut next = rows.cloned();
            if let Some(rows) = &mut next {
                for (id, (scope, reading)) in rows {
                    let continuous = slot.rows.is_some()
                        && scope.as_ref().is_none_or(|m| slot.covers(&m.workspace.0));
                    reading.baseline = if continuous {
                        slot.rows
                            .as_ref()
                            .and_then(|old| old.get(id))
                            .filter(|(mount, r)| mount == scope && r.stream() == reading.stream())
                            .map_or([0; 2], |(_, r)| r.baseline)
                    } else {
                        reading.revisions()
                    };
                }
            }
            slot.inherited = None;
            slot.rows = next.map(Arc::new);
            true
        });
    }

    async fn follow(self, source: Source) {
        loop {
            let _ = self.read(&source).await;
            self.publish(None);
            if let Host::Remote(server) = &self.host
                && self.view.borrow().remote.get(server).is_none_or(|slot| {
                    !Arc::ptr_eq(&slot.generation, &self.generation)
                        || slot.mounts.values().any(|ticket| !ticket.live())
                })
            {
                return;
            }
            let retry = sleep(Duration::from_millis(500));
            match &source {
                #[cfg(feature = "local")]
                Source::Local(host) => {
                    tokio::select! { _ = retry => (), _ = host.activity_wake.notified() => () }
                }
                #[cfg(any(feature = "lan", feature = "direct"))]
                Source::Remote(..) => retry.await,
            }
        }
    }

    async fn read(&self, source: &Source) -> Result<(), ()> {
        let (mut input, mounts): (_, &[Mount]) = match source {
            #[cfg(feature = "local")]
            Source::Local(host) => (
                Input::Local(host.watch_activity().await.map_err(|_| ())?),
                &[],
            ),
            #[cfg(any(feature = "lan", feature = "direct"))]
            Source::Remote(connection, mounts) => (
                Input::Remote(connection.activity(mounts).await.map_err(|_| ())?),
                mounts,
            ),
        };
        let mut cache = Projection::default();
        let first = timeout(Duration::from_secs(8), input.next())
            .await
            .map_err(|_| ())??;
        cache.apply(first, mounts)?;
        self.publish(Some(&cache.rows));
        loop {
            if cache.apply(input.next().await?, mounts)? {
                self.publish(Some(&cache.rows));
            }
        }
    }
}

#[cfg(test)]
mod tests;
