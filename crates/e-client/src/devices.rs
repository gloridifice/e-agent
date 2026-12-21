//! Transient device controls and their desktop projection. Never serialize this state.
use crate::directory::{ServerId, WorkspaceKey};
use e_runtime::host_catalog::Workspace;
#[cfg(feature = "local")]
use e_runtime::remote::{HostCommand, HostStatus, Peer};
use std::net::SocketAddrV4;

pub enum VisitorCommand {
    Pair {
        request: u64,
        address: SocketAddrV4,
        secret: String,
        remember: bool,
    },
    CancelPair {
        request: u64,
    },
    Disconnect(ServerId),
    Forget(ServerId),
    Retry(ServerId),
    Attach(WorkspaceKey),
    Remove(WorkspaceKey),
}

#[cfg(feature = "local")]
pub enum DeviceCommand {
    Host(HostCommand),
    Visibility(Vec<String>),
    Discover,
    Pair {
        request: u64,
        address: SocketAddrV4,
        secret: String,
        remember: bool,
    },
    CancelPair {
        request: u64,
    },
    Disconnect(ServerId),
    Forget(ServerId),
    Retry(ServerId),
    Attach(WorkspaceKey),
    Remove(WorkspaceKey),
}

#[derive(Clone)]
pub struct VisitorView {
    pub server: ServerId,
    pub name: String,
    pub address: SocketAddrV4,
    pub connected: bool,
    pub reconnecting: bool,
    pub trusted: bool,
    pub available: Vec<Workspace>,
}

#[derive(Clone)]
pub struct ProjectView {
    pub key: WorkspaceKey,
    pub catalog_generation: u64,
    pub label: String,
    pub host: String,
    pub path: Option<String>,
    pub reconnecting: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pairing {
    Waiting,
    Complete,
    Failed,
    Incompatible,
}

#[derive(Clone, Default)]
pub struct VisitorState {
    pub pairing: Option<(u64, Pairing)>,
    pub outgoing: Vec<VisitorView>,
    pub projects: Vec<ProjectView>,
}

#[cfg(feature = "local")]
#[derive(Clone, Default)]
pub struct Devices {
    pub host: HostStatus,
    pub discovering: bool,
    pub pairing: Option<(u64, Pairing)>,
    pub discovered: Vec<(Peer, SocketAddrV4)>,
    pub outgoing: Vec<VisitorView>,
    pub projects: Vec<ProjectView>,
}
