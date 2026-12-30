//! Reconcile desired membership against each authenticated link generation.
use crate::{
    devices::{Pairing, ProjectView, VisitorCommand, VisitorState, VisitorView},
    directory::{Device, Directory, Link, ServerId, WorkspaceKey},
    visitor::{RemoteWorkspace, Visitor},
};
use anyhow::{ensure, Context, Result};
use e_runtime::lan::{
    discovery,
    streams::Listing,
    visit::{Dial, Password},
};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddrV4,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{watch, Notify},
    task::JoinSet,
    time::timeout,
};

mod provider;
use provider::{Owner, Provider, Reader, Status};
#[cfg(feature = "lan")]
mod management;
#[cfg(feature = "lan")]
pub use management::Fleet;

#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
mod tests;

/// The sender survives only authenticated continuation. Forgetting or removing
/// the mount closes it even if the same workspace is immediately added back.
pub type WorkspaceUpdates = watch::Receiver<Option<RemoteWorkspace>>;
pub enum Event {
    Changed,
    #[cfg(feature = "lan")]
    Issued {
        request: u64,
        generation: u64,
        code: Option<String>,
    },
    #[cfg(feature = "lan")]
    IssueFailed(u64),
    Incompatible,
    #[cfg(feature = "lan")]
    HostFailed,
    #[cfg(feature = "lan")]
    BlocklistFailed,
    Failed,
}

struct Node {
    device: Device,
    link: Link,
    recovering: bool,
    retry: Arc<Notify>,
    owner: Option<Owner>,
    visitor: Option<Visitor>,
    available: Vec<Listing>,
    confirmed: HashMap<WorkspaceKey, u64>,
    mount_queue: std::sync::Arc<tokio::sync::Semaphore>,
    joining: Option<tokio::task::AbortHandle>,
    pending: HashMap<WorkspaceKey, MountIntent>,
    uncertain: HashSet<WorkspaceKey>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MountIntent {
    Attach,
    Remove,
    Replace,
}

enum Target {
    Pair(u64, SocketAddrV4),
    Return(Link),
}

struct Opened {
    retry: Arc<Notify>,
    reader: Reader,
    owner: Owner,
    status: Status,
}

enum Done {
    Opened(Target, Result<Box<Opened>>),
    Update(Link, Box<Reader>, Status),
    Mount(Link, WorkspaceKey, Option<u64>, Result<Option<u64>>),
    Directory(Link, Vec<Listing>),
    Saved(bool),
    Disconnected,
}

pub struct Visitors {
    provider: Provider,
    state: PathBuf,
    directory: Directory,
    nodes: HashMap<ServerId, Node>,
    pairing: Option<(u64, tokio::task::AbortHandle)>,
    devices: VisitorState,
    tasks: JoinSet<Done>,
    workspaces: HashMap<WorkspaceKey, watch::Sender<Option<RemoteWorkspace>>>,
    saving: bool,
    dirty: bool,
    closing: usize,
}

impl Visitors {
    /// Roots must already be private to this application. No local service is used.
    #[cfg(feature = "direct")]
    pub async fn direct(state: PathBuf, identity_root: PathBuf) -> Result<Self> {
        let key = tokio::task::spawn_blocking(move || {
            e_runtime::lan::Identity::load_or_create(&identity_root)
        })
        .await??;
        Self::open(Provider::Direct(key), state).await
    }

    async fn open(provider: Provider, state: PathBuf) -> Result<Self> {
        let root = state.clone();
        let directory = tokio::task::spawn_blocking(move || Directory::load(&root)).await??;
        let mut fleet = Self {
            provider,
            state,
            directory,
            nodes: HashMap::new(),
            pairing: None,
            devices: VisitorState::default(),
            tasks: JoinSet::new(),
            workspaces: HashMap::new(),
            saving: false,
            dirty: false,
            closing: 0,
        };
        let automatic: Vec<_> = fleet
            .directory
            .automatic_connections()
            .take(32)
            .cloned()
            .collect();
        for device in automatic {
            fleet.begin(device)?;
        }
        Ok(fleet)
    }

    pub fn workspace(&self, key: &WorkspaceKey) -> Option<WorkspaceUpdates> {
        Some(self.workspaces.get(key)?.subscribe())
    }

    pub fn view(&self) -> VisitorState {
        let mut view = self.devices.clone();
        let saved = self.directory.bookmarks();
        let pending = self
            .nodes
            .values()
            .map(|node| &node.device)
            .filter(|device| !saved.devices().iter().any(|d| d.server == device.server));
        for device in saved.devices().iter().chain(pending) {
            let node = self.nodes.get(&device.server);
            view.outgoing.push(VisitorView {
                server: device.server.clone(),
                name: device.name.clone(),
                address: device.address,
                trusted: device.trusted,
                connected: node.is_some_and(|n| n.visitor.is_some()),
                reconnecting: node.is_some_and(|n| n.visitor.is_none()),
                available: node
                    .into_iter()
                    .flat_map(|n| &n.available)
                    .map(|row| row.workspace.clone())
                    .collect(),
            });
        }
        for bookmark in saved.projects() {
            let Some(host) = view
                .outgoing
                .iter()
                .find(|v| v.server == bookmark.key.server)
            else {
                continue;
            };
            view.projects.push(ProjectView {
                key: bookmark.key.clone(),
                catalog_generation: self
                    .nodes
                    .get(&bookmark.key.server)
                    .and_then(|node| {
                        node.available
                            .iter()
                            .find(|row| row.workspace.id.0 == bookmark.key.workspace)
                    })
                    .map_or(0, |row| row.catalog_generation),
                label: bookmark.label.clone(),
                host: host.name.clone(),
                path: host
                    .available
                    .iter()
                    .find(|w| w.id.0 == bookmark.key.workspace)
                    .filter(|_| {
                        self.workspaces
                            .get(&bookmark.key)
                            .is_some_and(|w| w.borrow().is_some())
                    })
                    .map(|w| w.path.clone()),
                reconnecting: host.reconnecting,
            });
        }
        view
    }

    fn publish(&mut self) {
        let mut previous = std::mem::take(&mut self.workspaces);
        for bookmark in self.directory.bookmarks().projects() {
            let key = &bookmark.key;
            let Some(node) = self.nodes.get(&key.server) else {
                continue;
            };
            let current = node
                .visitor
                .as_ref()
                .filter(|_| !node.pending.contains_key(key))
                .and_then(|v| v.workspace(&self.directory, key, *node.confirmed.get(key)?));
            let remounting =
                node.pending.get(key) == Some(&MountIntent::Attach) && previous.contains_key(key);
            if current.is_none() && !node.recovering && !remounting {
                continue;
            }
            let updates = previous
                .remove(key)
                .unwrap_or_else(|| watch::channel(None).0);
            if updates.borrow().is_some() != current.is_some() {
                updates.send_replace(current);
            }
            self.workspaces.insert(key.clone(), updates);
        }
    }

    fn save(&mut self) {
        if self.saving {
            self.dirty = true;
            return;
        }
        self.saving = true;
        let state = self.state.clone();
        let bookmarks = self.directory.bookmarks().clone();
        self.tasks
            .spawn_blocking(move || Done::Saved(bookmarks.save(&state).is_ok()));
    }

    fn reserve(&mut self, device: Device) -> Result<Link> {
        ensure!(
            self.nodes.len() < 32 && !self.nodes.contains_key(&device.server),
            "device busy"
        );
        let link = self.directory.begin(device.server.clone());
        let server = device.server.clone();
        self.nodes.insert(
            server.clone(),
            Node {
                device,
                link: link.clone(),
                recovering: false,
                retry: Arc::default(),
                owner: None,
                visitor: None,
                available: vec![],
                confirmed: HashMap::new(),
                mount_queue: std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
                joining: None,
                pending: HashMap::new(),
                uncertain: HashSet::new(),
            },
        );
        Ok(link)
    }

    fn begin(&mut self, device: Device) -> Result<()> {
        let dial = Dial::Return {
            address: device.address,
            pin: device.server.fingerprint().into(),
        };
        let link = self.reserve(device)?;
        let task = self.tasks.spawn(connect(
            self.provider.clone(),
            Target::Return(link.clone()),
            dial,
            self.nodes[link.server()].retry.clone(),
        ));
        self.nodes.get_mut(link.server()).unwrap().joining = Some(task);
        Ok(())
    }

    fn cancel_pair(&mut self, request: u64) {
        if let Some((_, task)) = self.pairing.take_if(|(id, _)| *id == request) {
            task.abort();
        }
        if self.devices.pairing.is_some_and(|(id, _)| id == request) {
            self.devices.pairing = None;
        }
    }

    fn disconnect(&mut self, server: &ServerId) {
        if let Some(node) = self.nodes.remove(server) {
            self.directory.disconnected(&node.link);
            if let Some(task) = node.joining {
                task.abort();
            }
            if let Some(owner) = node.owner {
                self.closing += 1;
                self.tasks.spawn(async move {
                    owner.disconnect().await;
                    Done::Disconnected
                });
            }
        }
    }

    pub fn command(&mut self, command: VisitorCommand) -> Result<()> {
        self.command_with_name(command, None)
    }

    fn command_with_name(&mut self, command: VisitorCommand, name: Option<String>) -> Result<()> {
        match command {
            VisitorCommand::Pair {
                request,
                address,
                secret,
                remember,
            } => {
                let secret = Password(secret);
                if let Some((old, _)) = self.pairing.as_ref() {
                    self.cancel_pair(*old);
                }
                self.devices.pairing = Some((request, Pairing::Waiting));
                let name = name.unwrap_or_else(discovery::local_name);
                let dial = Dial::Pair {
                    address,
                    name,
                    secret,
                    remember,
                };
                let task = self.tasks.spawn(connect(
                    self.provider.clone(),
                    Target::Pair(request, address),
                    dial,
                    Arc::default(),
                ));
                self.pairing = Some((request, task));
            }
            VisitorCommand::CancelPair { request } => self.cancel_pair(request),
            VisitorCommand::Retry(server) => {
                #[cfg(feature = "direct")]
                if matches!(self.provider, Provider::Direct(_))
                    && let Some(node) = self.nodes.get(&server)
                {
                    ensure!(node.device.trusted, "pairing required");
                    if node.visitor.is_none() {
                        node.retry.notify_one();
                    }
                    return Ok(());
                }
                let device = self
                    .directory
                    .bookmarks()
                    .devices()
                    .iter()
                    .find(|d| d.server == server && d.trusted)
                    .context("pairing required")?
                    .clone();
                self.begin(device)?;
            }
            VisitorCommand::Disconnect(server) => self.disconnect(&server),
            VisitorCommand::Forget(server) => {
                self.disconnect(&server);
                self.directory.forget(&server);
                self.save();
            }
            VisitorCommand::Attach(key) => self.set_mounted(key, MountIntent::Attach)?,
            VisitorCommand::Remove(key) => {
                self.directory.remove(&key);
                self.save();
                if let Some(node) = self.nodes.get_mut(&key.server) {
                    node.confirmed.remove(&key);
                    if node.visitor.is_some() {
                        self.set_mounted(key, MountIntent::Remove)?;
                    } else {
                        node.pending.insert(key, MountIntent::Remove);
                    }
                }
            }
        }
        self.publish();
        Ok(())
    }

    fn reconcile_mounts(&mut self, link: &Link) -> Result<()> {
        let node = self.nodes.get_mut(link.server()).unwrap();
        node.confirmed
            .retain(|key, revision| share(&node.available, key) == Some(*revision));
        let restore: Vec<_> = self
            .directory
            .bookmarks()
            .projects()
            .iter()
            .map(|bookmark| &bookmark.key)
            .filter(|key| &key.server == link.server() && !node.confirmed.contains_key(*key))
            .cloned()
            .collect();
        for key in restore {
            self.directory.retire(&key);
            if share(&self.nodes[link.server()].available, &key).is_some() {
                self.set_mounted(key, MountIntent::Attach)?;
            }
        }
        Ok(())
    }

    fn set_mounted(&mut self, key: WorkspaceKey, intent: MountIntent) -> Result<()> {
        let node = self.nodes.get_mut(&key.server).context("not connected")?;
        let visitor = node.visitor.clone().context("not connected")?;
        let enabled = intent == MountIntent::Attach;
        if enabled && node.confirmed.contains_key(&key) {
            return Ok(());
        }
        let Some(revision) = share(&node.available, &key) else {
            ensure!(!enabled, "workspace unavailable");
            return Ok(());
        };
        if let Some(pending) = node.pending.get_mut(&key) {
            // A rapid re-add must still release the old controller first.
            if intent == MountIntent::Remove {
                *pending = MountIntent::Remove;
            } else if *pending == MountIntent::Remove {
                *pending = MountIntent::Replace;
            }
            return Ok(());
        }
        node.pending.insert(key.clone(), intent);
        let link = node.link.clone();
        let queue = node.mount_queue.clone();
        self.tasks.spawn(async move {
            let _permit = queue.acquire().await.unwrap();
            let result = visitor.set_mounted(&key, revision, enabled).await;
            Done::Mount(link, key, enabled.then_some(revision), result)
        });
        Ok(())
    }

    pub async fn shutdown(mut self) {
        if let Some((request, _)) = self.pairing.as_ref() {
            self.cancel_pair(*request);
        }
        for server in self.nodes.keys().cloned().collect::<Vec<_>>() {
            self.disconnect(&server);
        }
        self.workspaces.clear();
        let _ = timeout(Duration::from_secs(3), async {
            while self.saving || self.closing != 0 {
                let Some(result) = self.tasks.join_next().await else {
                    break;
                };
                if let Ok(event @ (Done::Saved(_) | Done::Disconnected)) = result {
                    let _ = self.apply(event);
                }
            }
        })
        .await;
    }

    pub async fn next(&mut self) -> Event {
        loop {
            let result = match self.tasks.join_next().await {
                Some(Ok(event)) => event,
                Some(Err(e)) if e.is_cancelled() => continue,
                Some(Err(_)) => return Event::Failed,
                None => return std::future::pending().await,
            };
            match self.apply(result) {
                Ok(None) => continue,
                Ok(Some(event)) => {
                    self.publish();
                    return event;
                }
                Err(_) => {
                    self.publish();
                    return Event::Failed;
                }
            }
        }
    }

    fn opened(&mut self, link: Link, opened: Opened) -> Result<Option<Event>> {
        let node = self.nodes.get_mut(link.server()).unwrap();
        node.owner = Some(opened.owner);
        node.retry = opened.retry;
        self.apply(Done::Update(link, Box::new(opened.reader), opened.status))
    }

    fn apply(&mut self, event: Done) -> Result<Option<Event>> {
        match event {
            Done::Disconnected => {
                self.closing -= 1;
                return Ok(None);
            }
            Done::Saved(success) => {
                self.saving = false;
                if std::mem::take(&mut self.dirty) {
                    self.save();
                }
                ensure!(success, "cannot save bookmarks");
                return Ok(None);
            }
            Done::Opened(Target::Pair(request, address), result) => {
                if self
                    .pairing
                    .as_ref()
                    .is_none_or(|(current, _)| *current != request)
                {
                    return Ok(None);
                }
                self.pairing = None;
                self.devices.pairing = Some((request, Pairing::Failed));
                let Ok(opened) = result else {
                    return Ok(Some(Event::Changed));
                };
                let Status::Connected {
                    peer, remembered, ..
                } = &opened.status
                else {
                    if matches!(opened.status, Status::Incompatible) {
                        self.devices.pairing = Some((request, Pairing::Incompatible));
                    }
                    return Ok(Some(Event::Changed));
                };
                let link = self.reserve(Device {
                    server: peer.fingerprint.parse().map_err(anyhow::Error::msg)?,
                    address,
                    name: peer.name.clone(),
                    trusted: *remembered,
                })?;
                let event = self.opened(link.clone(), *opened)?;
                if self
                    .nodes
                    .get(link.server())
                    .is_some_and(|node| node.visitor.is_some())
                {
                    self.devices.pairing = Some((request, Pairing::Complete));
                }
                return Ok(event);
            }
            Done::Opened(Target::Return(link), _)
            | Done::Update(link, ..)
            | Done::Mount(link, ..)
            | Done::Directory(link, _)
                if !self.directory.is_current(&link) =>
            {
                return Ok(None)
            }
            Done::Opened(Target::Return(link), result) => match result {
                Ok(opened) => return self.opened(link, *opened),
                Err(_) => {
                    self.disconnect(link.server());
                    return Ok(Some(Event::Failed));
                }
            },
            Done::Update(link, mut reader, status) => {
                let node = self.nodes.get_mut(link.server()).unwrap();
                if matches!(status, Status::Recovering) {
                    node.visitor = None;
                    node.available.clear();
                    node.recovering = true;
                    node.link = self.directory.begin(link.server().clone());
                }
                let next = node.link.clone();
                node.joining = Some(self.tasks.spawn(async move {
                    let status = reader.next().await.unwrap_or(Status::Failed);
                    Done::Update(next, reader, status)
                }));
                let (handle, peer, remembered, available) = match status {
                    Status::Connected {
                        handle,
                        peer,
                        remembered,
                        available,
                    } => (handle, peer, remembered, available),
                    Status::Directory(rows) => return self.apply(Done::Directory(link, rows)),
                    Status::Recovering => return Ok(Some(Event::Changed)),
                    terminal => {
                        self.disconnect(link.server());
                        return Ok(Some(match terminal {
                            Status::Closed => Event::Changed,
                            Status::Incompatible => Event::Incompatible,
                            _ => Event::Failed,
                        }));
                    }
                };
                if peer.fingerprint != link.server().fingerprint() {
                    self.disconnect(link.server());
                    return Ok(Some(Event::Failed));
                }
                if handle.replaced_link {
                    // Even an identical revision belongs to a different host-side link.
                    node.confirmed.clear();
                    node.pending.retain(|_, intent| {
                        if *intent == MountIntent::Remove {
                            return false;
                        }
                        *intent = MountIntent::Attach;
                        true
                    });
                }
                node.device.name = peer.name;
                node.device.trusted = remembered;
                node.available = available;
                if self
                    .directory
                    .connected(&link, node.device.clone(), labels(&node.available))
                    .is_err()
                {
                    self.disconnect(link.server());
                    return Ok(Some(Event::Failed));
                }
                node.recovering = false;
                node.visitor = Some(Visitor {
                    link: link.clone(),
                    connection: handle.transport,
                });
                node.uncertain.clear();
                for (key, intent) in std::mem::take(&mut node.pending) {
                    if intent != MountIntent::Attach
                        || share(&self.nodes[link.server()].available, &key).is_some()
                    {
                        self.set_mounted(key, intent)?;
                    }
                }
                self.reconcile_mounts(&link)?;
                self.save();
            }
            Done::Directory(link, mut rows) => {
                let node = self.nodes.get_mut(link.server()).unwrap();
                // A directory read can finish after a newer unmount acknowledgement.
                let known: HashMap<_, _> = node
                    .available
                    .iter()
                    .map(|row| (&row.workspace.id, row.revision))
                    .collect();
                for row in &mut rows {
                    if let Some(&revision) = known.get(&row.workspace.id) {
                        row.revision = row.revision.max(revision);
                    }
                }
                if node.available == rows && node.uncertain.is_empty() {
                    return Ok(None);
                }
                if self.directory.refresh(&link, labels(&rows)).is_err() {
                    self.disconnect(link.server());
                    return Ok(Some(Event::Failed));
                }
                node.available = rows;
                // A local pipe can fail independently of QUIC. Reconcile only
                // membership on the next authenticated directory update.
                let retry: Vec<_> = std::mem::take(&mut node.uncertain)
                    .into_iter()
                    .filter_map(|key| Some((node.pending.remove(&key)?, key)))
                    .collect();
                for (intent, key) in retry {
                    if share(&self.nodes[link.server()].available, &key).is_some() {
                        self.set_mounted(key, intent)?;
                    }
                }
                self.reconcile_mounts(&link)?;
            }
            Done::Mount(link, key, revision, result) => {
                let node = self.nodes.get_mut(link.server()).unwrap();
                let result = match result {
                    Ok(None) => {
                        node.uncertain.insert(key);
                        return Ok(None);
                    }
                    Ok(Some(revision)) => Ok(revision),
                    Err(error) => Err(error),
                };
                let Some(intent) = node.pending.remove(&key) else {
                    return Ok(None);
                };
                let current = share(&node.available, &key);
                if let Some(revision) = revision {
                    if intent != MountIntent::Attach {
                        self.set_mounted(key, intent)?;
                        return Ok(None);
                    }
                    if current != Some(revision) {
                        if current.is_some() {
                            self.set_mounted(key, intent)?;
                        }
                        return Ok(None);
                    }
                    result?;
                    node.confirmed.insert(key.clone(), revision);
                    self.directory
                        .attach(&link, &key.workspace)
                        .map_err(anyhow::Error::msg)?;
                    self.save();
                } else if let Some(row) = node
                    .available
                    .iter_mut()
                    .find(|row| row.workspace.id.0 == key.workspace)
                {
                    row.revision = row.revision.max(result?);
                    if intent == MountIntent::Replace {
                        self.set_mounted(key, MountIntent::Attach)?;
                    }
                }
            }
        }
        Ok(Some(Event::Changed))
    }
}

fn share(rows: &[Listing], key: &WorkspaceKey) -> Option<u64> {
    rows.iter()
        .find(|row| row.workspace.id.0 == key.workspace)
        .map(|row| row.revision)
}

fn labels(rows: &[Listing]) -> Vec<(String, String)> {
    rows.iter()
        .map(|row| (row.workspace.id.0.clone(), row.workspace.name.clone()))
        .collect()
}

async fn connect(provider: Provider, target: Target, dial: Dial, retry: Arc<Notify>) -> Done {
    let result = async {
        let (mut reader, owner) = provider.open(dial, retry.clone()).await?;
        loop {
            let status = reader.next().await?;
            if !matches!(status, Status::Recovering) || matches!(target, Target::Return(_)) {
                break Ok(Box::new(Opened {
                    retry,
                    reader,
                    owner,
                    status,
                }));
            }
        }
    }
    .await;
    Done::Opened(target, result)
}
