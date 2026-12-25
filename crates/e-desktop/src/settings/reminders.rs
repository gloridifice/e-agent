use e_client::directory::{ServerId, WorkspaceKey};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

use super::remote_preference_key;

const DOMAIN: &[u8] = b"e-desktop/remote-reminders/v1";

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Reminders {
    #[serde(skip_serializing_if = "HashSet::is_empty")]
    local: HashSet<String>,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    remote: HashMap<String, HashSet<String>>,
}

fn host_key(server: &ServerId) -> String {
    remote_preference_key(DOMAIN, &[server.fingerprint()])
}

fn row_key(ws: &WorkspaceKey, id: &str) -> String {
    remote_preference_key(DOMAIN, &[ws.server.fingerprint(), &ws.workspace, id])
}

impl Reminders {
    pub fn is_empty(&self) -> bool {
        self.local.is_empty() && self.remote.is_empty()
    }

    pub fn marked(&self, ws: Option<&WorkspaceKey>, id: &str) -> bool {
        match ws {
            None => self.local.contains(id),
            Some(ws) => {
                !self.remote.is_empty()
                    && self
                        .remote
                        .get(&host_key(&ws.server))
                        .is_some_and(|rows| rows.contains(&row_key(ws, id)))
            }
        }
    }

    pub fn set(&mut self, ws: Option<&WorkspaceKey>, id: &str, marked: bool) {
        if id.is_empty() {
            return;
        }
        match (ws, marked) {
            (None, true) => {
                self.local.insert(id.to_owned());
            }
            (None, false) => self.remove_local(id),
            (Some(ws), true) => {
                self.remote
                    .entry(host_key(&ws.server))
                    .or_default()
                    .insert(row_key(ws, id));
            }
            (Some(ws), false) => {
                let host = host_key(&ws.server);
                if let Some(rows) = self.remote.get_mut(&host) {
                    rows.remove(&row_key(ws, id));
                    if rows.is_empty() {
                        self.remote.remove(&host);
                    }
                }
            }
        }
    }

    pub fn remove_local(&mut self, id: &str) {
        self.local.remove(id);
    }

    pub fn forget(&mut self, server: &ServerId) {
        self.remote.remove(&host_key(server));
    }
}
