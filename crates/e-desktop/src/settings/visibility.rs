use e_client::directory::{ServerId, WorkspaceKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fmt::Write};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Choice {
    Show,
    Hide,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Visibility(HashMap<String, HashMap<String, Choice>>);

fn digest(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"e-desktop/remote-visibility/v1");
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    let mut key = String::with_capacity(64);
    for byte in hash.finalize() {
        let _ = write!(key, "{byte:02x}");
    }
    key
}

impl Visibility {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn keys(ws: &WorkspaceKey, id: &str) -> (String, String) {
        let host = ws.server.fingerprint();
        (digest(&[host]), digest(&[host, &ws.workspace, id]))
    }

    pub fn hidden(&self, ws: &WorkspaceKey, id: &str, inherited: bool) -> bool {
        if self.is_empty() || id.is_empty() {
            return inherited;
        }
        let (host, row) = Self::keys(ws, id);
        match self.0.get(&host).and_then(|rows| rows.get(&row)) {
            Some(Choice::Show) => false,
            Some(Choice::Hide) => true,
            None => inherited,
        }
    }

    pub fn set(&mut self, ws: &WorkspaceKey, id: &str, hidden: bool) {
        if id.is_empty() || ws.workspace.is_empty() {
            return;
        }
        let (host, row) = Self::keys(ws, id);
        self.0
            .entry(host)
            .or_default()
            .insert(row, if hidden { Choice::Hide } else { Choice::Show });
    }

    pub fn forget(&mut self, server: &ServerId) {
        self.0.remove(&digest(&[server.fingerprint()]));
    }
}
