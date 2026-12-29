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

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockedPeer {
    pub peer: Peer,
    pub blocked_at_ms: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum BlockTarget {
    Request(u64),
    Visitor(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChallengeStatus {
    pub generation: u64,
    pub expires_at_ms: u64,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostStatus {
    pub identity: Option<Peer>,
    pub listening: Option<SocketAddrV4>,
    pub pending: Vec<Consent>,
    pub incoming: Vec<Peer>,
    pub trusted: Vec<Peer>,
    pub blocked: Vec<BlockedPeer>,
    pub projects: Vec<(Workspace, bool)>,
    pub challenge: Option<ChallengeStatus>,
}

pub const VISIBILITY_BATCH: usize = 1024;

#[derive(Serialize, Deserialize)]
#[serde(tag = "host", rename_all = "snake_case", deny_unknown_fields)]
pub enum HostCommand {
    Start {
        address: SocketAddrV4,
        name: String,
    },
    Stop,
    Issue {
        request: u64,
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
    Block {
        target: BlockTarget,
    },
    Unblock {
        fingerprint: String,
    },
    Register {
        paths: Vec<PathBuf>,
    },
    Visibility {
        hidden: Vec<String>,
        more: bool,
    },
    Share {
        workspace: WorkspaceId,
        enabled: bool,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "host", rename_all = "snake_case", deny_unknown_fields)]
pub enum HostEvent {
    Status {
        state: HostStatus,
    },
    Issued {
        request: u64,
        challenge: ChallengeStatus,
        code: Option<String>,
    },
    IssueFailed {
        request: u64,
    },
    BlocklistFailed,
    Failed,
}
