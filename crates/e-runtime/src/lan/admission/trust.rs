use super::*;
use std::{fs::File, io::Read};
use tempfile::NamedTempFile;

const MAX_BLOCKED: usize = 128;
const LIMIT: u64 = 128 * 1024;

#[derive(Clone, Default)]
pub(super) struct Access {
    pub(super) trusted: BTreeMap<String, Peer>,
    pub(super) blocked: BTreeMap<String, BlockedPeer>,
}

// The two shapes are disjoint. A reader that knows only bare peers rejects blocks.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum Entry {
    Trusted(Peer),
    Blocked(BlockedPeer),
}

pub(super) struct Store {
    path: PathBuf,
    pub(super) writer: tokio::sync::Mutex<()>,
}

impl Store {
    pub(super) async fn open(root: PathBuf) -> Result<(Self, Access)> {
        spawn_blocking(move || {
            ensure!(root.is_dir(), "missing private state directory");
            let store = Self {
                path: root.join("lan-trust-v1.json"),
                writer: Default::default(),
            };
            let mut access = Access::default();
            let file = match File::open(&store.path) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((store, access)),
                Err(e) => return Err(e.into()),
            };
            let mut bytes = Vec::new();
            file.take(LIMIT + 1).read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= LIMIT as usize, "oversized trust store");
            let entries: Vec<Entry> =
                serde_json::from_slice(&bytes).map_err(|_| anyhow!("invalid trust store"))?;
            for entry in entries {
                let peer = match &entry {
                    Entry::Trusted(peer) => peer,
                    Entry::Blocked(block) => &block.peer,
                };
                let pin = &peer.fingerprint;
                ensure!(
                    valid_name(&peer.name)
                        && pin.len() == 64
                        && pin
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
                    "invalid device"
                );
                ensure!(
                    !access.trusted.contains_key(pin) && !access.blocked.contains_key(pin),
                    "duplicate pin"
                );
                match entry {
                    Entry::Trusted(peer) => {
                        access.trusted.insert(peer.fingerprint.clone(), peer);
                    }
                    Entry::Blocked(block) => {
                        access.blocked.insert(block.peer.fingerprint.clone(), block);
                    }
                }
            }
            ensure!(
                access.trusted.len() <= MAX_TRUST && access.blocked.len() <= MAX_BLOCKED,
                "too many pins"
            );
            Ok((store, access))
        })
        .await?
    }

    pub(super) async fn prepare(&self, access: Access) -> Result<NamedTempFile> {
        let path = self.path.clone();
        spawn_blocking(move || {
            let entries: Vec<_> = access
                .trusted
                .into_values()
                .map(Entry::Trusted)
                .chain(access.blocked.into_values().map(Entry::Blocked))
                .collect();
            let mut file = NamedTempFile::new_in(path.parent().context("invalid trust path")?)?;
            serde_json::to_writer(&mut file, &entries)?;
            ensure!(
                file.as_file().metadata()?.len() <= LIMIT,
                "oversized trust store"
            );
            file.as_file().sync_all()?;
            Ok(file)
        })
        .await?
    }

    pub(super) fn commit(&self, file: NamedTempFile) -> Result<()> {
        file.persist(&self.path).map_err(|e| e.error)?;
        Ok(())
    }
}

impl Gate {
    pub(super) async fn remove_trust(&self, pin: &str) -> Result<()> {
        let store = &self.0.trust;
        let _writer = store.writer.lock().await;
        let (access, connection) = {
            let mut state = self.state();
            state.access.trusted.remove(pin);
            (state.access.clone(), state.cut(pin))
        };
        close(connection);
        let file = store.prepare(access).await?;
        store.commit(file)
    }

    pub async fn block(&self, target: BlockTarget) -> Result<()> {
        let gate = self.clone();
        tokio::spawn(async move {
            let store = &gate.0.trust;
            let _writer = store.writer.lock().await;
            let (peer, mut access) = {
                let mut state = gate.state();
                let peer = match target {
                    BlockTarget::Request(id) => {
                        let attempt = state.attempts.get(&id).context("expired request")?;
                        ensure!(attempt.approve.is_some(), "already decided");
                        // Reject this request even if the persistent write fails.
                        state.attempts.remove(&id).unwrap().consent.peer
                    }
                    BlockTarget::Visitor(pin) => state
                        .links
                        .get(&pin)
                        .map(|l| &l.peer)
                        .or_else(|| state.access.trusted.get(&pin))
                        .context("unknown visitor")?
                        .clone(),
                };
                (peer, state.access.clone())
            };
            ensure!(access.blocked.len() < MAX_BLOCKED, "blocklist full");
            let pin = peer.fingerprint.clone();
            let blocked_at_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_millis()
                .try_into()?;
            let block = BlockedPeer {
                peer,
                blocked_at_ms,
            };
            access.trusted.remove(&pin);
            access.blocked.insert(pin.clone(), block.clone());
            let file = store.prepare(access).await?;
            let connection = {
                let mut state = gate.state();
                store.commit(file)?;
                state.access.trusted.remove(&pin);
                state.access.blocked.insert(pin.clone(), block);
                state.cut(&pin)
            };
            close(connection);
            Ok(())
        })
        .await?
    }

    pub async fn unblock(&self, pin: String) -> Result<()> {
        let gate = self.clone();
        tokio::spawn(async move {
            let store = &gate.0.trust;
            let _writer = store.writer.lock().await;
            let mut access = gate.state().access.clone();
            access
                .blocked
                .remove(&pin)
                .context("unknown blocked visitor")?;
            let file = store.prepare(access).await?;
            let mut state = gate.state();
            store.commit(file)?;
            state.access.blocked.remove(&pin);
            Ok(())
        })
        .await?
    }
}
