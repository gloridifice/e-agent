use super::*;
use std::{fs::File, io::Read};
use tempfile::NamedTempFile;

type Pins = BTreeMap<String, Peer>;

pub(super) struct Store {
    path: PathBuf,
    pub(super) writer: tokio::sync::Mutex<()>,
}

impl Store {
    pub(super) async fn open(root: PathBuf) -> Result<(Self, Pins)> {
        spawn_blocking(move || {
            ensure!(root.is_dir(), "missing private state directory");
            let store = Self {
                path: root.join("lan-trust-v1.json"),
                writer: Default::default(),
            };
            let file = match File::open(&store.path) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok((store, Pins::new()))
                }
                Err(e) => return Err(e.into()),
            };
            const LIMIT: u64 = 128 * 1024;
            let mut bytes = Vec::new();
            file.take(LIMIT + 1).read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= LIMIT as usize, "oversized trust store");
            let peers: Vec<Peer> =
                serde_json::from_slice(&bytes).map_err(|_| anyhow!("invalid trust store"))?;
            ensure!(peers.len() <= MAX_TRUST, "too many pins");
            let mut pins = Pins::new();
            for peer in peers {
                let pin = &peer.fingerprint;
                ensure!(
                    valid_name(&peer.name)
                        && pin.len() == 64
                        && pin
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
                    "invalid trusted device"
                );
                ensure!(pins.insert(pin.clone(), peer).is_none(), "duplicate pin");
            }
            Ok((store, pins))
        })
        .await?
    }

    pub(super) async fn prepare(&self, pins: Pins) -> Result<NamedTempFile> {
        let path = self.path.clone();
        spawn_blocking(move || {
            let mut file = NamedTempFile::new_in(path.parent().context("invalid trust path")?)?;
            serde_json::to_writer(&mut file, &pins.into_values().collect::<Vec<_>>())?;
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
        let (pins, connection) = {
            let mut state = self.state();
            state.trusted.remove(pin);
            (state.trusted.clone(), state.cut(pin))
        };
        close(connection);
        let file = store.prepare(pins).await?;
        store.commit(file)
    }
}
