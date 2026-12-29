use super::*;
use e_client::{
    devices::{DeviceCommand, Devices, Pairing, ProjectView, VisitorView},
    directory::WorkspaceKey,
};
use e_runtime::{
    host_catalog::{Workspace, WorkspaceId},
    remote::{BlockTarget, BlockedPeer, ChallengeStatus, HostCommand, HostStatus, Peer},
};
use std::net::{Ipv4Addr, SocketAddrV4};

fn address(n: u8) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, n), 8443)
}

fn workspaces(root: &str, names: &[&str]) -> Vec<Workspace> {
    names
        .iter()
        .map(|name| Workspace {
            id: WorkspaceId((*name).into()),
            name: (*name).into(),
            path: format!("{root}/{name}"),
        })
        .collect()
}

fn attach(data: &mut Devices, key: WorkspaceKey) {
    let Some(v) = data
        .outgoing
        .iter()
        .find(|v| v.server == key.server && v.connected)
    else {
        return;
    };
    let Some(project) = v.available.iter().find(|p| p.id.0 == key.workspace) else {
        return;
    };
    if !data.projects.iter().any(|p| p.key == key) {
        data.projects.push(ProjectView {
            catalog_generation: 0,
            key,
            label: project.name.clone(),
            host: v.name.clone(),
            path: Some(project.path.clone()),
            reconnecting: false,
        });
    }
}

fn demo_host(addr: SocketAddrV4, trusted: bool) -> VisitorView {
    let n = addr.ip().octets()[3];
    let sample = if addr == address(n) { n } else { 0 };
    let (name, pin, root, names): (_, _, _, &[&str]) = match sample {
        18 | 19 => (
            "MacBook Pro",
            "8f172cd3",
            "/Users/alex/Projects",
            &["e-agent", "ferra-web"],
        ),
        42 => (
            "Studio Desktop",
            "2b53ef0a",
            "D:/Projects",
            &["design-system"],
        ),
        21 | 22 => ("Design-PC", "15ac15ac", "D:/Projects", &["playground"]),
        36 => ("Dev-Laptop", "24242424", "D:/Projects", &["playground"]),
        _ => ("Demo-PC", "abababab", "D:/Projects", &["playground"]),
    };
    VisitorView {
        server: pin.repeat(8).parse().unwrap(),
        name: name.into(),
        address: addr,
        connected: true,
        reconnecting: false,
        trusted,
        available: workspaces(root, names),
    }
}

pub(super) fn sample(rows: &[Fixture]) -> Devices {
    let mac = demo_host(address(18), true);
    let project = WorkspaceKey {
        server: mac.server.clone(),
        workspace: mac.available[0].id.0.clone(),
    };
    let mut desktop = demo_host(address(42), true);
    desktop.connected = false;
    let mut data = Devices {
        outgoing: vec![mac, desktop],
        ..Default::default()
    };
    local_host(&mut data.host, rows);
    data.host.trusted.push(Peer {
        name: "ThinkPad X1".into(),
        fingerprint: "b1e46a32".repeat(8),
    });
    attach(&mut data, project);
    data
}

fn local_host(host: &mut HostStatus, rows: &[Fixture]) {
    host.identity = Some(Peer {
        name: "Studio-PC".into(),
        fingerprint: "c31f05b4".repeat(8),
    });
    for row in rows.iter().filter(|row| !row.info.temporary) {
        let path = &row.info.cwd;
        let Some(name) = path.file_name() else {
            continue;
        };
        if !host
            .projects
            .iter()
            .any(|(project, _)| project.path == path.to_string_lossy())
        {
            host.projects.push((
                Workspace {
                    id: WorkspaceId(format!("demo-{}", host.projects.len())),
                    name: name.to_string_lossy().into_owned(),
                    path: path.to_string_lossy().into_owned(),
                },
                true,
            ));
        }
    }
}

impl Demo {
    pub(super) fn device_command(&mut self, command: DeviceCommand, batch: &mut Vec<Event>) {
        let data = &mut self.devices;
        let host = &mut data.host;
        if host.identity.is_none() {
            local_host(host, &self.rows);
        }
        let mut issued = None;
        match command {
            DeviceCommand::Discover => {
                data.discovered = [19, 42, 21, 22, 36]
                    .into_iter()
                    .map(|n| {
                        let device = demo_host(address(n), false);
                        let mut fingerprint = device.server.fingerprint().to_owned();
                        if matches!(n, 19 | 22) {
                            fingerprint.make_ascii_uppercase();
                        }
                        (
                            Peer {
                                name: device.name,
                                fingerprint,
                            },
                            device.address,
                        )
                    })
                    .collect();
            }
            DeviceCommand::Host(HostCommand::Start { name, address }) => {
                if let Some(me) = &mut host.identity {
                    me.name = name;
                }
                host.listening = Some(address);
            }
            DeviceCommand::Host(HostCommand::Stop) => {
                host.listening = None;
                host.challenge = None;
            }
            DeviceCommand::Host(HostCommand::Issue { request, password }) => {
                if host.listening.is_some() {
                    let expires_at_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as u64
                        + 300_000;
                    host.challenge = Some(ChallengeStatus {
                        generation: request,
                        expires_at_ms,
                    });
                    issued = Some(Event::PairingIssued {
                        request,
                        generation: request,
                        code: password.is_none().then(|| "00001234".into()),
                    });
                } else {
                    issued = Some(Event::PairingIssueFailed(request));
                }
            }
            DeviceCommand::Host(HostCommand::Share { workspace, enabled }) => {
                if let Some((_, shared)) = host.projects.iter_mut().find(|(p, _)| p.id == workspace)
                {
                    *shared = enabled;
                }
            }
            DeviceCommand::Pair {
                request,
                address,
                remember,
                ..
            } => {
                let device = demo_host(address, remember);
                data.pairing = Some((request, Pairing::Complete));
                data.outgoing.retain(|v| v.server != device.server);
                data.outgoing.push(device);
            }
            DeviceCommand::CancelPair { request } => {
                if data.pairing.is_some_and(|(id, _)| id == request) {
                    data.pairing = None;
                }
            }
            DeviceCommand::Attach(key) => attach(data, key),
            DeviceCommand::Remove(key) => data.projects.retain(|p| p.key != key),
            DeviceCommand::Forget(id) => {
                data.outgoing.retain(|v| v.server != id);
                data.projects.retain(|p| p.key.server != id);
            }
            DeviceCommand::Host(HostCommand::Decide { request, allow }) => {
                let Some(index) = host.pending.iter().position(|c| c.request == request) else {
                    return;
                };
                let consent = host.pending.remove(index);
                if allow {
                    if consent.remember {
                        host.trusted.push(consent.peer.clone());
                    }
                    host.incoming.push(consent.peer);
                }
            }
            DeviceCommand::Host(HostCommand::Block { target }) => {
                let peer = match target {
                    BlockTarget::Request(request) => host
                        .pending
                        .iter()
                        .find(|c| c.request == request)
                        .map(|c| &c.peer),
                    BlockTarget::Visitor(pin) => host
                        .incoming
                        .iter()
                        .chain(&host.trusted)
                        .find(|p| p.fingerprint == pin),
                };
                let Some(peer) = peer.cloned() else { return };
                host.pending
                    .retain(|c| c.peer.fingerprint != peer.fingerprint);
                host.incoming.retain(|p| p.fingerprint != peer.fingerprint);
                host.trusted.retain(|p| p.fingerprint != peer.fingerprint);
                host.blocked.push(BlockedPeer {
                    peer,
                    blocked_at_ms: chrono::Utc::now().timestamp_millis() as u64,
                });
            }
            DeviceCommand::Host(HostCommand::Unblock { fingerprint }) => {
                host.blocked.retain(|b| b.peer.fingerprint != fingerprint);
            }
            DeviceCommand::Host(HostCommand::Disconnect { fingerprint }) => {
                host.incoming.retain(|v| v.fingerprint != fingerprint);
            }
            DeviceCommand::Host(HostCommand::Revoke { fingerprint }) => {
                host.incoming.retain(|v| v.fingerprint != fingerprint);
                host.trusted.retain(|v| v.fingerprint != fingerprint);
            }
            DeviceCommand::Disconnect(id) => {
                if let Some(v) = data.outgoing.iter_mut().find(|v| v.server == id) {
                    v.connected = false;
                    for p in data.projects.iter_mut().filter(|p| p.key.server == id) {
                        p.path = None;
                    }
                }
            }
            DeviceCommand::Retry(id) => {
                if let Some(v) = data.outgoing.iter_mut().find(|v| v.server == id) {
                    v.connected = true;
                    for p in data.projects.iter_mut().filter(|p| p.key.server == id) {
                        p.path = v
                            .available
                            .iter()
                            .find(|a| a.id.0 == p.key.workspace)
                            .map(|a| a.path.clone());
                    }
                }
            }
            _ => return,
        }
        batch.push(Event::Devices(Box::new(data.clone())));
        batch.extend(issued);
    }
}
