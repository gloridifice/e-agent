//! Projects service-owned links, reconciles mount intent and saves private bookmarks.
use crate::{
    devices::{DeviceCommand, Devices, Pairing, ProjectView, VisitorView},
    directory::{Device, Directory, Link, ServerId, WorkspaceKey},
    visitor::{RemoteWorkspace, Visitor},
    LocalHost,
};
use anyhow::{anyhow, ensure, Context, Result};
use e_runtime::{
    lan::{
        discovery,
        streams::Listing,
        visit::{Control, Dial, Password, Status, Visit},
    },
    local_ipc::{Reader, Writer},
    remote::{HostCommand, HostEvent, Peer},
    shared_session::ClientMessage,
};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddrV4,
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
    time::timeout,
};

#[cfg(all(test, windows))]
mod tests;

/// The sender survives only authenticated continuation. Forgetting or removing
/// the mount closes it even if the same workspace is immediately added back.
pub type WorkspaceUpdates = watch::Receiver<Option<RemoteWorkspace>>;
pub enum Event {
    Changed,
    Issued {
        request: u64,
        generation: u64,
        code: Option<String>,
    },
    IssueFailed(u64),
    Incompatible,
    HostFailed,
    Failed,
}

struct Node {
    device: Device,
    link: Link,
    recovering: bool,
    owner: Option<Writer>,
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
    reader: Reader,
    writer: Writer,
    status: Status,
}

enum Done {
    Opened(Target, Result<Box<Opened>>),
    Update(Link, Box<Reader>, Status),
    Mount(Link, WorkspaceKey, Option<u64>, Result<Option<u64>>),
    Directory(Link, Vec<Listing>),
    Discovery(Result<Vec<(Peer, std::net::SocketAddrV4)>>),
    Host(Box<HostEvent>),
    HostClosed,
    Saved(bool),
    Disconnected,
}

pub struct Fleet {
    local: LocalHost,
    directory: Directory,
    nodes: HashMap<ServerId, Node>,
    host: Option<mpsc::Sender<HostCommand>>,
    hidden: watch::Sender<std::sync::Arc<[String]>>,
    pairing: Option<(u64, tokio::task::AbortHandle)>,
    devices: Devices,
    tasks: JoinSet<Done>,
    updates: mpsc::Sender<Done>,
    events: mpsc::Receiver<Done>,
    workspaces: HashMap<WorkspaceKey, watch::Sender<Option<RemoteWorkspace>>>,
    saving: bool,
    dirty: bool,
    closing: usize,
}

impl Fleet {
    pub async fn open(local: LocalHost) -> Result<Self> {
        let state = local.state_dir().to_owned();
        let directory = tokio::task::spawn_blocking(move || Directory::load(&state)).await??;
        let (updates, events) = mpsc::channel(32);
        let mut fleet = Self {
            local,
            directory,
            nodes: HashMap::new(),
            host: None,
            hidden: watch::channel(Default::default()).0,
            pairing: None,
            devices: Devices::default(),
            tasks: JoinSet::new(),
            updates,
            events,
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

    pub fn view(&self) -> Devices {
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
                label: bookmark.label.clone(),
                host: host.name.clone(),
                path: host
                    .available
                    .iter()
                    .find(|w| w.id.0 == bookmark.key.workspace)
                    .filter(|_| self.workspaces.contains_key(&bookmark.key))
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
            if current.is_none() && !node.recovering {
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
        let state = self.local.state_dir().to_owned();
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
            self.local.clone(),
            Target::Return(link.clone()),
            dial,
        ));
        self.nodes.get_mut(link.server()).unwrap().joining = Some(task);
        Ok(())
    }

    fn cancel_pair(&mut self, request: u64) {
        if self.pairing.as_ref().is_some_and(|(id, _)| *id == request) {
            if let Some((_, task)) = self.pairing.take() {
                task.abort();
            }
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
            if let Some(mut owner) = node.owner {
                self.closing += 1;
                self.tasks.spawn(async move {
                    let _ = timeout(Duration::from_secs(2), owner.send(&Control::Disconnect)).await;
                    Done::Disconnected
                });
            }
        }
    }

    pub fn command(&mut self, command: DeviceCommand) -> Result<()> {
        match command {
            DeviceCommand::Visibility(ids) => {
                self.hidden.send_replace(ids.into());
            }
            DeviceCommand::Host(command) => {
                if self.host.is_none() {
                    let (tx, rx) = mpsc::channel(16);
                    self.host = Some(tx);
                    let local = self.local.clone();
                    let updates = self.updates.clone();
                    let visibility = self.hidden.subscribe();
                    self.tasks.spawn(async move {
                        let _ = manage(local, rx, updates, visibility).await;
                        Done::HostClosed
                    });
                }
                self.host
                    .as_ref()
                    .unwrap()
                    .try_send(command)
                    .map_err(|_| anyhow!("management unavailable"))?;
            }
            DeviceCommand::Discover => {
                if !self.devices.discovering {
                    self.devices.discovering = true;
                    self.tasks
                        .spawn(async { Done::Discovery(discovery::discover().await) });
                }
            }
            DeviceCommand::Pair {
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
                let name = self
                    .devices
                    .host
                    .identity
                    .as_ref()
                    .map_or_else(discovery::local_name, |peer| peer.name.clone());
                let dial = Dial::Pair {
                    address,
                    name,
                    secret,
                    remember,
                };
                let task = self.tasks.spawn(connect(
                    self.local.clone(),
                    Target::Pair(request, address),
                    dial,
                ));
                self.pairing = Some((request, task));
            }
            DeviceCommand::CancelPair { request } => self.cancel_pair(request),
            DeviceCommand::Retry(server) => {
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
            DeviceCommand::Disconnect(server) => self.disconnect(&server),
            DeviceCommand::Forget(server) => {
                self.disconnect(&server);
                self.directory.forget(&server);
                self.save();
            }
            DeviceCommand::Attach(key) => self.set_mounted(key, MountIntent::Attach)?,
            DeviceCommand::Remove(key) => {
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
        self.host.take();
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
            let result = tokio::select! {
                Some(event) = self.events.recv() => event,
                Some(result) = self.tasks.join_next(), if !self.tasks.is_empty() => match result {
                    Ok(event) => event,
                    Err(e) if e.is_cancelled() => continue,
                    Err(_) => return Event::Failed,
                },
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
        self.nodes.get_mut(link.server()).unwrap().owner = Some(opened.writer);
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
            Done::HostClosed => {
                self.host = None;
                self.devices.host = Default::default();
                return Ok(Some(Event::Failed));
            }
            Done::Host(event) => match *event {
                HostEvent::Status { state } => self.devices.host = state,
                HostEvent::Issued {
                    request,
                    challenge,
                    code,
                } => {
                    self.devices.host.challenge = Some(challenge);
                    return Ok(Some(Event::Issued {
                        request,
                        generation: challenge.generation,
                        code,
                    }));
                }
                HostEvent::IssueFailed { request } => return Ok(Some(Event::IssueFailed(request))),
                HostEvent::Failed if self.devices.host.listening.is_none() => {
                    return Ok(Some(Event::HostFailed));
                }
                HostEvent::Failed => return Ok(Some(Event::Failed)),
            },
            Done::Discovery(hints) => {
                self.devices.discovering = false;
                self.devices.discovered = hints?;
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
                    let status = reader.recv().await.ok().flatten().unwrap_or(Status::Failed);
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
                    connection: Visit::new(self.local.endpoint(), handle),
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

async fn connect(local: LocalHost, target: Target, dial: Dial) -> Done {
    let result = async {
        let mut ipc = local.endpoint().connect_or_launch().await?;
        timeout(Duration::from_secs(5), ipc.send(&ClientMessage::VisitHost)).await??;
        timeout(Duration::from_secs(5), ipc.send(&dial)).await??;
        drop(dial);
        let status = loop {
            let status = ipc.recv().await?.context("visitor service closed")?;
            if !matches!(status, Status::Recovering) || matches!(target, Target::Return(_)) {
                break status;
            }
        };
        let (reader, writer) = ipc.split();
        Ok(Box::new(Opened {
            reader,
            writer,
            status,
        }))
    }
    .await;
    Done::Opened(target, result)
}

async fn manage(
    local: LocalHost,
    mut commands: mpsc::Receiver<HostCommand>,
    updates: mpsc::Sender<Done>,
    mut visibility: watch::Receiver<std::sync::Arc<[String]>>,
) -> Result<()> {
    use e_runtime::remote::VISIBILITY_BATCH;
    let (mut reader, mut writer) = local.management().await?.split();
    visibility.mark_changed();
    loop {
        tokio::select! {
            biased;
            result = visibility.changed() => {
                result?;
                let ids = visibility.borrow_and_update().clone();
                let mut rest = ids.as_ref();
                loop {
                    let (batch, remaining) = rest.split_at(rest.len().min(VISIBILITY_BATCH));
                    let command = HostCommand::Visibility { hidden: batch.to_vec(), more: !remaining.is_empty() };
                    timeout(Duration::from_secs(5), writer.send(&command)).await??;
                    if remaining.is_empty() { break; }
                    rest = remaining;
                }
            }
            command = commands.recv() => match command {
                Some(command) => timeout(Duration::from_secs(5), writer.send(&command)).await??,
                None => return Ok(()),
            },
            event = reader.recv::<HostEvent>() => {
                let event = event?.context("management closed")?;
                if updates.send(Done::Host(Box::new(event))).await.is_err() { return Ok(()); }
            }
        }
    }
}
