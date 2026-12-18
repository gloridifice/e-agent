//! Single owner of device links, approved mounts and private bookmark writes.
use crate::{
    devices::{DeviceCommand, Devices, ProjectView, VisitorView},
    directory::{Device, Directory, Link, RetryWindow, ServerId, WorkspaceKey},
    visitor::{RemoteWorkspace, Visitor},
    LocalHost,
};
use anyhow::{anyhow, ensure, Context, Result};
use e_runtime::{
    host_catalog::Workspace,
    lan::{admission, discovery, Identity},
    remote::{HostCommand, HostEvent, Peer},
};
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
    time::timeout,
};

/// The sender survives only authenticated continuation. Forgetting or removing
/// the mount closes it even if the same workspace is immediately added back.
pub type WorkspaceUpdates = watch::Receiver<Option<RemoteWorkspace>>;
pub enum Event {
    Changed,
    Code(String),
    Failed,
}

struct Node {
    device: Device,
    link: Link,
    retry: Option<RetryWindow>,
    token: Option<String>,
    visitor: Option<Visitor>,
    available: Vec<Workspace>,
    joining: Option<tokio::task::AbortHandle>,
    pending: HashMap<WorkspaceKey, bool>,
}

struct Joined {
    visitor: Visitor,
    available: Vec<Workspace>,
    welcome: admission::Welcome,
}

enum Done {
    Joined(Link, Result<Joined>),
    Lost(Link, bool),
    Mount(Link, WorkspaceKey, bool, bool),
    Directory(Link, Vec<Workspace>),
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
    devices: Devices,
    tasks: JoinSet<Done>,
    updates: mpsc::Sender<Done>,
    events: mpsc::Receiver<Done>,
    workspaces: HashMap<WorkspaceKey, watch::Sender<Option<RemoteWorkspace>>>,
    saving: bool,
    dirty: bool,
    discovering: bool,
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
            devices: Devices::default(),
            tasks: JoinSet::new(),
            updates,
            events,
            workspaces: HashMap::new(),
            saving: false,
            dirty: false,
            discovering: false,
            closing: 0,
        };
        let automatic: Vec<_> = fleet
            .directory
            .automatic_connections()
            .take(32)
            .cloned()
            .collect();
        for device in automatic {
            fleet.begin(device, None)?;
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
                available: node.map(|n| n.available.clone()).unwrap_or_default(),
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
                .and_then(|v| v.workspace(&self.directory, key));
            if current.is_none() && node.retry.is_none() {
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

    fn begin(&mut self, device: Device, password: Option<String>) -> Result<()> {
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
                link,
                retry: None,
                token: None,
                visitor: None,
                available: vec![],
                joining: None,
                pending: HashMap::new(),
            },
        );
        self.connect(&server, password, Duration::ZERO);
        Ok(())
    }

    fn connect(&mut self, server: &ServerId, password: Option<String>, delay: Duration) {
        let node = self.nodes.get_mut(server).unwrap();
        let link = node.link.clone();
        let token = node.token.clone();
        let deadline = node.retry.as_ref().map(RetryWindow::deadline);
        let device = node.device.clone();
        let root = self.local.state_dir().to_owned();
        let mounts = self
            .directory
            .bookmarks()
            .projects()
            .iter()
            .filter(|b| &b.key.server == server)
            .map(|b| b.key.clone())
            .collect();
        node.joining = Some(self.tasks.spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let attempt = connect(root, device, password, token, link.clone(), mounts);
            let joined = match deadline {
                Some(end) => tokio::time::timeout_at(end.into(), attempt)
                    .await
                    .unwrap_or_else(|_| Err(anyhow!("link recovery expired"))),
                None => attempt.await,
            };
            Done::Joined(link, joined)
        }));
    }

    fn disconnect(&mut self, server: &ServerId) {
        if let Some(node) = self.nodes.remove(server) {
            self.directory.disconnected(&node.link);
            if let Some(task) = node.joining {
                task.abort();
            }
            if let Some(visitor) = node.visitor {
                self.closing += 1;
                self.tasks.spawn(async move {
                    visitor.disconnect().await;
                    Done::Disconnected
                });
            }
        }
    }

    fn retry(&mut self, link: Link) -> Event {
        let server = link.server();
        self.directory.disconnected(&link);
        let node = self.nodes.get_mut(server).unwrap();
        node.visitor = None;
        node.available.clear();
        // connect() remounts every surviving bookmark. Only interrupted requests
        // for unsaved or removed projects need a compensating unmount.
        node.pending.retain(|key, _| {
            !self
                .directory
                .bookmarks()
                .projects()
                .iter()
                .any(|b| &b.key == key)
        });
        let now = Instant::now();
        let next = node
            .retry
            .as_mut()
            .and_then(|retry| retry.next_attempt(now));
        if let Some(next) = next {
            node.link = self.directory.begin(server.clone());
            self.connect(server, None, next.saturating_duration_since(now));
            Event::Changed
        } else {
            self.nodes.remove(server);
            Event::Failed
        }
    }

    pub fn command(&mut self, command: DeviceCommand) -> Result<()> {
        match command {
            DeviceCommand::Host(command) => {
                if self.host.is_none() {
                    let (tx, rx) = mpsc::channel(16);
                    self.host = Some(tx);
                    let local = self.local.clone();
                    let updates = self.updates.clone();
                    self.tasks.spawn(async move {
                        let _ = manage(local, rx, updates).await;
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
                if !self.discovering {
                    self.discovering = true;
                    self.tasks
                        .spawn(async { Done::Discovery(discovery::discover().await) });
                }
            }
            DeviceCommand::Connect {
                address,
                fingerprint,
                password,
                remember,
            } => {
                let server = fingerprint.parse().map_err(anyhow::Error::msg)?;
                self.begin(
                    Device {
                        server,
                        name: address.to_string(),
                        address,
                        trusted: remember,
                    },
                    password,
                )?;
            }
            DeviceCommand::Retry(server) => {
                let device = self
                    .directory
                    .bookmarks()
                    .devices()
                    .iter()
                    .find(|d| d.server == server && d.trusted)
                    .context("pairing required")?
                    .clone();
                self.begin(device, None)?;
            }
            DeviceCommand::Disconnect(server) => self.disconnect(&server),
            DeviceCommand::Forget(server) => {
                self.disconnect(&server);
                self.directory.forget(&server);
                self.save();
            }
            DeviceCommand::Attach(key) => self.set_mounted(key, true)?,
            DeviceCommand::Remove(key) => {
                self.directory.remove(&key);
                self.save();
                if let Some(node) = self.nodes.get_mut(&key.server) {
                    if node.visitor.is_some() {
                        self.set_mounted(key, false)?;
                    } else {
                        node.pending.insert(key, false);
                    }
                }
            }
        }
        self.publish();
        Ok(())
    }

    fn set_mounted(&mut self, key: WorkspaceKey, enabled: bool) -> Result<()> {
        let node = self.nodes.get_mut(&key.server).context("not connected")?;
        let visitor = node.visitor.clone().context("not connected")?;
        if node.pending.insert(key.clone(), enabled).is_some() {
            return Ok(());
        }
        let link = node.link.clone();
        self.tasks.spawn(async move {
            let success = visitor.set_mounted(&key, enabled).await.is_ok();
            Done::Mount(link, key, enabled, success)
        });
        Ok(())
    }

    pub async fn shutdown(mut self) {
        self.host.take();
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
                HostEvent::Code { code } => return Ok(Some(Event::Code(code))),
                HostEvent::Failed => return Ok(Some(Event::Failed)),
            },
            Done::Discovery(hints) => {
                self.discovering = false;
                self.devices.discovered = hints?;
            }
            Done::Joined(link, _)
            | Done::Lost(link, _)
            | Done::Mount(link, ..)
            | Done::Directory(link, _)
                if !self.directory.is_current(&link) =>
            {
                return Ok(None)
            }
            Done::Joined(link, result) => {
                let Ok(joined) = result else {
                    return Ok(Some(self.retry(link)));
                };
                let node = self.nodes.get_mut(link.server()).unwrap();
                node.joining = None;
                node.device.name = joined.welcome.peer.name;
                node.device.trusted = joined.welcome.remembered;
                node.available = joined.available;
                if self
                    .directory
                    .connected(&link, node.device.clone(), labels(&node.available))
                    .is_err()
                {
                    self.disconnect(link.server());
                    return Ok(Some(Event::Failed));
                }
                node.retry = None;
                node.token = Some(joined.welcome.resume);
                node.visitor = Some(joined.visitor.clone());
                let removed = std::mem::take(&mut node.pending);
                for (key, _) in removed {
                    self.set_mounted(key, false)?;
                }
                let updates = self.updates.clone();
                self.tasks.spawn(async move {
                    let visitor = joined.visitor;
                    let refresh = async {
                        loop {
                            tokio::time::sleep(Duration::from_secs(10)).await;
                            let Ok(rows) = visitor.directory().await else {
                                break;
                            };
                            if updates
                                .send(Done::Directory(link.clone(), rows))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    };
                    tokio::select! {
                        _ = visitor.lost() => (),
                        _ = refresh => visitor.abandon(),
                    }
                    Done::Lost(link, visitor.terminated())
                });
                self.save();
            }
            Done::Lost(link, true) => {
                self.nodes.remove(link.server());
                self.directory.disconnected(&link);
            }
            Done::Lost(link, false) => {
                self.nodes.get_mut(link.server()).unwrap().retry =
                    Some(RetryWindow::new(Instant::now()));
                return Ok(Some(self.retry(link)));
            }
            Done::Directory(link, rows) => {
                let node = self.nodes.get_mut(link.server()).unwrap();
                if node.available == rows {
                    return Ok(None);
                }
                if self.directory.refresh(&link, labels(&rows)).is_err() {
                    self.disconnect(link.server());
                    return Ok(Some(Event::Failed));
                }
                let restore: Vec<_> = self
                    .directory
                    .bookmarks()
                    .projects()
                    .iter()
                    .filter(|b| {
                        &b.key.server == link.server()
                            && rows.iter().any(|w| w.id.0 == b.key.workspace)
                            && !node.available.iter().any(|w| w.id.0 == b.key.workspace)
                    })
                    .map(|b| b.key.clone())
                    .collect();
                node.available = rows;
                for key in restore {
                    self.set_mounted(key, true)?;
                }
            }
            Done::Mount(link, key, enabled, success) => {
                let desired = self
                    .nodes
                    .get_mut(link.server())
                    .unwrap()
                    .pending
                    .remove(&key);
                if desired == Some(!enabled) {
                    self.set_mounted(key, !enabled)?;
                    return Ok(None);
                }
                if !success && (!enabled || self.directory.mount(&key).is_some()) {
                    self.disconnect(link.server());
                }
                ensure!(success, "mount failed");
                if enabled {
                    self.directory
                        .attach(&link, &key.workspace)
                        .map_err(anyhow::Error::msg)?;
                    self.save();
                }
            }
        }
        Ok(Some(Event::Changed))
    }
}

fn labels(rows: &[Workspace]) -> Vec<(String, String)> {
    rows.iter()
        .map(|w| (w.id.0.clone(), w.name.clone()))
        .collect()
}

async fn connect(
    root: PathBuf,
    device: Device,
    password: Option<String>,
    token: Option<String>,
    link: Link,
    mounts: Vec<WorkspaceKey>,
) -> Result<Joined> {
    let key = tokio::task::spawn_blocking(move || Identity::load_or_create(&root)).await??;
    ensure!(
        key.fingerprint() != device.server.fingerprint(),
        "cannot connect to self"
    );
    let connection = key
        .connect(device.address.into(), device.server.fingerprint())
        .await?;
    let name = std::env::var("COMPUTERNAME")
        .ok()
        .filter(|s| discovery::valid_name(s))
        .unwrap_or_else(|| "Desktop".into());
    let welcome = admission::join(&connection, name, password, device.trusted, token).await?;
    let visitor = Visitor::admitted(link, connection)?;
    let available = visitor.directory().await?;
    for mount in mounts {
        if available.iter().any(|w| w.id.0 == mount.workspace) {
            visitor.set_mounted(&mount, true).await?;
        }
    }
    Ok(Joined {
        visitor,
        available,
        welcome,
    })
}

async fn manage(
    local: LocalHost,
    mut commands: mpsc::Receiver<HostCommand>,
    updates: mpsc::Sender<Done>,
) -> Result<()> {
    let (mut reader, mut writer) = local.management().await?.split();
    loop {
        tokio::select! {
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
