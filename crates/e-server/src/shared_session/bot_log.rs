//! Lossy service-local diagnostics. Never enqueue a request, credential or native error.
use super::Registry;
use std::{
    fs,
    io::{self, Write},
    path::Path,
};
use tokio::sync::mpsc;

const MAX_BYTES: u64 = 256 * 1024;

impl Registry {
    pub(super) fn log_bot_gate(&self, line: String) {
        let tx = self.bot_log.get_or_init(|| {
            let (tx, mut rx) = mpsc::channel::<String>(64);
            let dir = self.store.root.join("logs");
            tokio::spawn(async move {
                let mut lines = Vec::with_capacity(16);
                while rx.recv_many(&mut lines, 16).await != 0 {
                    let directory = dir.clone();
                    let batch = lines.concat();
                    lines.clear();
                    let _ =
                        tokio::task::spawn_blocking(move || append(&directory, batch.as_bytes()))
                            .await;
                }
            });
            tx
        });
        let _ = tx.try_send(line);
    }
}

fn append(directory: &Path, batch: &[u8]) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    if !directory.symlink_metadata()?.is_dir() {
        return Ok(());
    }
    let path = directory.join("bot-coordination.log");
    if let Ok(info) = path.symlink_metadata() {
        if !info.is_file() {
            return Ok(());
        }
        if info.len().saturating_add(batch.len() as u64) > MAX_BYTES {
            fs::rename(&path, directory.join("bot-coordination.previous.log"))?;
        }
    }
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(batch)
}
