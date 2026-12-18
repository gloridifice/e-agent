//! Local desktop ↔ host management, **not** accepted on visitor streams.
use crate::host_catalog::{Workspace, WorkspaceId};
use serde::{Deserialize, Serialize};
use std::{net::SocketAddrV4, path::PathBuf};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Peer {
    pub fingerprint: String,
    pub name: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Consent {
    pub request: u64,
    pub peer: Peer,
    pub remember: bool,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostStatus {
    pub identity: Option<Peer>,
    pub listening: Option<SocketAddrV4>,
    pub pending: Vec<Consent>,
    pub incoming: Vec<Peer>,
    pub trusted: Vec<Peer>,
    pub projects: Vec<(Workspace, bool)>,
    pub challenge_active: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "host", rename_all = "snake_case", deny_unknown_fields)]
pub enum HostCommand {
    Start {
        address: SocketAddrV4,
        name: String,
    },
    Stop,
    Issue {
        password: Option<String>,
    },
    Decide {
        request: u64,
        allow: bool,
    },
    Disconnect {
        fingerprint: String,
    },
    Revoke {
        fingerprint: String,
    },
    Register {
        paths: Vec<PathBuf>,
    },
    Share {
        workspace: WorkspaceId,
        enabled: bool,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "host", rename_all = "snake_case", deny_unknown_fields)]
pub enum HostEvent {
    Status { state: HostStatus },
    Code { code: String },
    Failed,
}
