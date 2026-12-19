use super::*;
use e_client::devices::{DeviceCommand, Pairing, VisitorView};
use e_runtime::{
    host_catalog::{Workspace, WorkspaceId},
    remote::{ChallengeStatus, HostCommand, Peer},
};

impl Demo {
    pub(super) fn device_command(&mut self, command: DeviceCommand, batch: &mut Vec<Event>) {
        let data = &mut self.devices;
        let host = &mut data.host;
        if host.identity.is_none() {
            host.identity = Some(Peer {
                name: "Studio-PC".into(),
                fingerprint: "c31f05b4".repeat(8),
            });
            for row in self.rows.iter().filter(|row| !row.info.temporary) {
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
        let mut issued = None;
        match command {
            DeviceCommand::Discover => {
                data.discovered = [("Design-PC", 21), ("Dev-Laptop", 36)]
                    .into_iter()
                    .map(|(name, n)| {
                        (
                            Peer {
                                name: name.into(),
                                fingerprint: format!("{n:02x}").repeat(32),
                            },
                            std::net::SocketAddrV4::new(
                                std::net::Ipv4Addr::new(192, 168, 1, n),
                                8443,
                            ),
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
                let (name, pin) = data
                    .discovered
                    .iter()
                    .find(|(_, addr)| *addr == address)
                    .map(|(p, _)| (p.name.clone(), p.fingerprint.clone()))
                    .unwrap_or_else(|| ("Demo-PC".into(), "ab".repeat(32)));
                let Ok(server) = pin.parse() else { return };
                data.pairing = Some((request, Pairing::Complete));
                data.outgoing.retain(|v| v.server != server);
                data.outgoing.push(VisitorView {
                    server,
                    name,
                    address,
                    connected: true,
                    reconnecting: false,
                    trusted: remember,
                    available: vec![],
                });
            }
            DeviceCommand::CancelPair { request } => {
                if data.pairing.is_some_and(|(id, _)| id == request) {
                    data.pairing = None;
                }
            }
            DeviceCommand::Forget(id) => data.outgoing.retain(|v| v.server != id),
            DeviceCommand::Disconnect(id) => {
                if let Some(v) = data.outgoing.iter_mut().find(|v| v.server == id) {
                    v.connected = false;
                }
            }
            DeviceCommand::Retry(id) => {
                if let Some(v) = data.outgoing.iter_mut().find(|v| v.server == id) {
                    v.connected = true;
                }
            }
            _ => return,
        }
        batch.push(Event::Devices(Box::new(data.clone())));
        batch.extend(issued);
    }
}
