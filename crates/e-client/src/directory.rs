//! Workspace bookmarks survive a disconnect. Live catalogs and access handles do not.

use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, Read, Write},
    net::SocketAddrV4,
    path::Path,
    str::FromStr,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

/// SHA-256 of a verified device public key, never a discovery name or IP address.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ServerId(String);

impl ServerId {
    pub fn fingerprint(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ServerId {
    type Error = &'static str;

    fn try_from(mut value: String) -> Result<Self, Self::Error> {
        if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid server fingerprint");
        }
        value.make_ascii_lowercase();
        Ok(Self(value))
    }
}

impl FromStr for ServerId {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.to_owned().try_into()
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum Host {
    Local,
    Remote(ServerId),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ConversationKey {
    pub host: Host,
    pub conversation: String,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceKey {
    pub server: ServerId,
    pub workspace: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bookmark {
    pub key: WorkspaceKey,
    pub label: String,
    pub collapsed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub server: ServerId,
    pub name: String,
    pub address: SocketAddrV4,
    pub trusted: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bookmarks {
    devices: Vec<Device>,
    projects: Vec<Bookmark>,
}

impl Bookmarks {
    /// Persist only this projection, never the live directory or a conversation.
    pub fn save(&self, root: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() > MAX_BOOKMARK_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "oversized remote bookmarks",
            ));
        }
        let mut tmp = tempfile::NamedTempFile::new_in(root)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist(root.join(BOOKMARKS_FILE))
            .map_err(|e| e.error)?;
        Ok(())
    }

    pub fn devices(&self) -> &[Device] {
        &self.devices
    }

    pub fn projects(&self) -> &[Bookmark] {
        &self.projects
    }
}

/// The owner compares tickets by identity, including after forgetting and re-adding a device.
#[derive(Clone, Debug)]
pub struct Link {
    server: ServerId,
    epoch: Arc<()>,
}

impl Link {
    pub fn server(&self) -> &ServerId {
        &self.server
    }
}

#[derive(Clone, Debug)]
pub struct Mount {
    key: WorkspaceKey,
    epoch: Weak<()>,
}

impl Mount {
    pub fn live(&self) -> bool {
        self.epoch.strong_count() != 0
    }

    pub fn key(&self) -> &WorkspaceKey {
        &self.key
    }

    pub fn conversation(&self, conversation: String) -> ConversationKey {
        ConversationKey {
            host: Host::Remote(self.key.server.clone()),
            conversation,
        }
    }
}

struct Connection {
    epoch: Arc<()>,
    // None means authenticating, not an authenticated device with zero projects.
    catalog: Option<HashMap<String, String>>,
    mounted: HashMap<String, Arc<()>>,
}

#[derive(Default)]
pub struct Directory {
    saved: Bookmarks,
    links: HashMap<ServerId, Connection>,
}

fn label(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 1024 && !value.chars().any(char::is_control)
}

fn device_valid(device: &Device) -> bool {
    let ip = device.address.ip();
    device.address.port() != 0
        && (ip.is_private() || ip.is_link_local() || ip.is_loopback())
        && label(&device.name)
}

fn opaque(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

const BOOKMARKS_FILE: &str = "remote-workspaces-v1.json";
const MAX_BOOKMARK_BYTES: usize = 1024 * 1024;

impl Directory {
    /// Blocking. The caller owns the private frontend state directory.
    pub fn load(root: &Path) -> io::Result<Self> {
        let file = match File::open(root.join(BOOKMARKS_FILE)) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BOOKMARK_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_BOOKMARK_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "oversized remote bookmarks",
            ));
        }
        let bookmarks = serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Self::restore(bookmarks).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    pub fn restore(saved: Bookmarks) -> Result<Self, &'static str> {
        let mut servers = HashSet::new();
        let mut projects = HashSet::new();
        if saved
            .devices
            .iter()
            .any(|d| !device_valid(d) || !servers.insert(&d.server))
            || saved.projects.iter().any(|p| {
                !servers.contains(&p.key.server)
                    || !opaque(&p.key.workspace)
                    || !label(&p.label)
                    || !projects.insert(&p.key)
            })
        {
            return Err("invalid remote bookmarks");
        }
        Ok(Self {
            saved,
            links: HashMap::new(),
        })
    }

    pub fn bookmarks(&self) -> &Bookmarks {
        &self.saved
    }

    pub fn automatic_connections(&self) -> impl Iterator<Item = &Device> {
        self.saved.devices.iter().filter(|device| {
            device.trusted
                && !self.links.contains_key(&device.server)
                && self
                    .saved
                    .projects
                    .iter()
                    .any(|p| p.key.server == device.server)
        })
    }

    pub fn available(&self, link: &Link) -> Option<&HashMap<String, String>> {
        let current = self.links.get(&link.server)?;
        if !Arc::ptr_eq(&current.epoch, &link.epoch) {
            return None;
        }
        current.catalog.as_ref()
    }

    pub fn connected_count(&self) -> usize {
        self.links
            .values()
            .filter(|link| link.catalog.is_some())
            .count()
    }

    pub fn begin(&mut self, server: ServerId) -> Link {
        let epoch = Arc::new(());
        self.links.insert(
            server.clone(),
            Connection {
                epoch: epoch.clone(),
                catalog: None,
                mounted: HashMap::new(),
            },
        );
        Link { server, epoch }
    }

    pub fn is_current(&self, link: &Link) -> bool {
        self.links
            .get(&link.server)
            .is_some_and(|c| Arc::ptr_eq(&c.epoch, &link.epoch))
    }

    fn current(&mut self, link: &Link) -> Result<&mut Connection, &'static str> {
        self.links
            .get_mut(&link.server)
            .filter(|c| Arc::ptr_eq(&c.epoch, &link.epoch))
            .ok_or("stale device connection")
    }

    /// Publish a full, authenticated directory. The expected pin comes from the connection
    /// attempt, not from the returned device name or its advertised address.
    pub fn connected(
        &mut self,
        link: &Link,
        device: Device,
        projects: Vec<(String, String)>,
    ) -> Result<(), &'static str> {
        if device.server != link.server
            || !device_valid(&device)
            || self.current(link)?.catalog.is_some()
        {
            return Err("invalid authenticated device");
        }
        self.replace(link, projects)?;
        match self
            .saved
            .devices
            .iter_mut()
            .find(|d| d.server == device.server)
        {
            Some(existing) => *existing = device,
            None => self.saved.devices.push(device),
        }
        Ok(())
    }

    pub fn refresh(
        &mut self,
        link: &Link,
        projects: Vec<(String, String)>,
    ) -> Result<(), &'static str> {
        if self.current(link)?.catalog.is_none() {
            return Err("device not authenticated");
        }
        if let Err(error) = self.replace(link, projects) {
            self.disconnected(link);
            return Err(error);
        }
        Ok(())
    }

    fn replace(
        &mut self,
        link: &Link,
        projects: Vec<(String, String)>,
    ) -> Result<(), &'static str> {
        let mut catalog = HashMap::new();
        for (id, name) in projects {
            if !opaque(&id) || !label(&name) || catalog.insert(id, name).is_some() {
                return Err("invalid workspace directory");
            }
        }
        let current = self
            .links
            .get_mut(&link.server)
            .ok_or("missing device connection")?;
        current.mounted.retain(|id, _| catalog.contains_key(id));
        for bookmark in &self.saved.projects {
            if bookmark.key.server == link.server && catalog.contains_key(&bookmark.key.workspace) {
                current
                    .mounted
                    .entry(bookmark.key.workspace.clone())
                    .or_default();
            }
        }
        current.catalog = Some(catalog);
        Ok(())
    }

    pub fn attach(&mut self, link: &Link, workspace: &str) -> Result<Mount, &'static str> {
        let current = self.current(link)?;
        let label = current
            .catalog
            .as_ref()
            .and_then(|c| c.get(workspace))
            .ok_or("workspace unavailable")?;
        let key = WorkspaceKey {
            server: link.server.clone(),
            workspace: workspace.to_owned(),
        };
        let epoch = Arc::downgrade(current.mounted.entry(workspace.to_owned()).or_default());
        let label = label.clone();
        if !self.saved.projects.iter().any(|p| p.key == key) {
            self.saved.projects.push(Bookmark {
                key: key.clone(),
                label,
                collapsed: false,
            });
        }
        Ok(Mount { key, epoch })
    }

    pub fn mount(&self, key: &WorkspaceKey) -> Option<Mount> {
        let epoch = self.links.get(&key.server)?.mounted.get(&key.workspace)?;
        Some(Mount {
            key: key.clone(),
            epoch: Arc::downgrade(epoch),
        })
    }

    pub fn accepts(&self, mount: &Mount) -> bool {
        self.links
            .get(&mount.key.server)
            .and_then(|c| c.mounted.get(&mount.key.workspace))
            .is_some_and(|epoch| Weak::ptr_eq(&Arc::downgrade(epoch), &mount.epoch))
    }

    pub(crate) fn retire(&mut self, key: &WorkspaceKey) {
        if let Some(link) = self.links.get_mut(&key.server) {
            link.mounted.remove(&key.workspace);
        }
    }

    pub fn remove(&mut self, key: &WorkspaceKey) {
        self.retire(key);
        self.saved.projects.retain(|p| p.key != *key);
    }

    pub fn disconnected(&mut self, link: &Link) -> bool {
        if self.current(link).is_err() {
            return false;
        }
        self.links.remove(&link.server);
        true
    }

    pub fn forget(&mut self, server: &ServerId) {
        self.links.remove(server);
        self.saved.devices.retain(|d| &d.server != server);
        self.saved.projects.retain(|p| &p.key.server != server);
    }
}

/// B's retry budget never extends A's independently enforced control lease.
pub struct RetryWindow {
    deadline: Instant,
    delay: Duration,
}

impl RetryWindow {
    pub fn new(lost: Instant) -> Self {
        Self {
            deadline: lost + Duration::from_secs(30),
            delay: Duration::from_secs(1),
        }
    }

    #[cfg(feature = "lan")]
    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }

    pub fn next_attempt(&mut self, now: Instant) -> Option<Instant> {
        let next = now.checked_add(self.delay)?;
        self.delay = (self.delay * 2).min(Duration::from_secs(8));
        (next < self.deadline).then_some(next)
    }
}

#[cfg(test)]
mod tests;
