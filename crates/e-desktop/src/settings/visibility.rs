use e_client::directory::{ServerId, WorkspaceKey};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use super::remote_preference_key;

const DOMAIN: &[u8] = b"e-desktop/remote-visibility/v1";

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Choice {
    Show,
    Hide,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Visibility(HashMap<String, HashMap<String, Choice>>);

impl Visibility {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn keys(ws: &WorkspaceKey, id: &str) -> (String, String) {
        let host = ws.server.fingerprint();
        (
            remote_preference_key(DOMAIN, &[host]),
            remote_preference_key(DOMAIN, &[host, &ws.workspace, id]),
        )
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
        self.0
            .remove(&remote_preference_key(DOMAIN, &[server.fingerprint()]));
    }
}
