//! Only the same-user management connection can enable LAN admission.
use super::{closed_service, remote::Link, Connection, Service, WRITE_TIMEOUT};
use crate::{host_catalog::HostCatalog, storage};
use anyhow::{ensure, Context, Result};
use e_runtime::{
    lan::{admission::Gate, discovery, quinn, Identity},
    remote::{HostCommand, HostEvent, HostStatus, Peer},
};
use std::{
    collections::{HashMap, HashSet},
    io,
    net::{SocketAddr, SocketAddrV4},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::Semaphore,
    task::{JoinHandle, JoinSet},
    time::{interval, timeout, MissedTickBehavior},
};

mod bonjour;
#[cfg(all(test, windows))]
pub(super) mod tests;

pub(super) struct Gateway {
    manager: Semaphore,
    catalog: HostCatalog,
    key: Identity,
    gate: Gate,
    listener: Mutex<Option<Listener>>,
    links: Mutex<HashMap<String, Arc<Link>>>,
}

struct Listener {
    endpoint: quinn::Endpoint,
    peer: Peer,
    address: SocketAddrV4,
    enabled: bool,
    advertising: Option<JoinHandle<()>>,
    task: JoinHandle<()>,
}

impl Listener {
    fn pause(&mut self) {
        self.enabled = false;
        if let Some(task) = self.advertising.take() {
            task.abort();
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.pause();
        self.endpoint.close(0u32.into(), b"sharing stopped");
        self.task.abort();
    }
}

struct Presence<'a>(&'a Gateway);

impl Drop for Presence<'_> {
    fn drop(&mut self) {
        self.0.gate.absent();
        if let Some(listener) = self.0.listener.lock().unwrap().as_mut() {
            listener.pause();
        }
    }
}

impl Service {
    pub(super) async fn manage_host(&self, connection: Connection) -> io::Result<()> {
        let attachment = self
            .0
            .lifecycle
            .reserve(connection.peer_pid())
            .ok_or_else(closed_service)?;
        attachment.confirm();
        let gateway = self
            .0
            .gateway
            .get_or_try_init(|| Gateway::open(self))
            .await
            .map_err(io::Error::other)?;
        gateway
            .manage(self, connection)
            .await
            .map_err(io::Error::other)
    }
}

impl Gateway {
    pub(super) fn catalog_changed(&self, workspace: &std::path::Path) {
        for link in self.links.lock().unwrap().values() {
            link.catalog_changed(workspace);
        }
    }

    pub(super) fn publishing(&self) -> Option<HostCatalog> {
        let listening = self
            .listener
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|l| l.enabled);
        (listening || !self.links.lock().unwrap().is_empty()).then(|| self.catalog.clone())
    }

    async fn open(service: &Service) -> Result<Arc<Self>> {
        let root = service.0.store.root.clone();
        let config = storage::config_root()
            .context("missing host configuration directory")?
            .join("config.toml");
        let catalog = HostCatalog::open(Some(root.clone()), config).await?;
        let gate = Gate::open(root.clone()).await?;
        let key = service.0.identity.get().await?;
        Ok(Arc::new(Self {
            manager: Semaphore::new(1),
            catalog,
            key,
            gate,
            listener: Mutex::default(),
            links: Mutex::default(),
        }))
    }

    async fn manage(self: &Arc<Self>, service: &Service, connection: Connection) -> Result<()> {
        let _permit = self.manager.try_acquire()?;
        let _presence = Presence(self);
        let (mut reader, mut writer) = connection.split();
        let mut previous = None;
        let mut hidden = HashSet::new();
        let mut projects = self.catalog.managed_workspaces().await?;
        let mut ticks = interval(Duration::from_millis(400));
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            let status = self.gate.status().await;
            let (identity, listening) = self.listener.lock().unwrap().as_ref().map_or_else(
                || {
                    (
                        Some(Peer {
                            name: discovery::local_name(),
                            fingerprint: self.key.fingerprint().into(),
                        }),
                        None,
                    )
                },
                |listener| {
                    (
                        Some(listener.peer.clone()),
                        listener.enabled.then_some(listener.address),
                    )
                },
            );
            let state = HostStatus {
                identity,
                listening,
                pending: status.pending,
                incoming: status.incoming,
                trusted: status.trusted,
                blocked: status.blocked,
                projects: projects.clone(),
                challenge: status.challenge,
            };
            if previous.as_ref() != Some(&state) {
                previous = Some(state.clone());
                timeout(WRITE_TIMEOUT, writer.send(&HostEvent::Status { state })).await??;
            }
            let command = tokio::select! {
                _ = ticks.tick() => continue,
                command = reader.recv::<HostCommand>() => match command? {
                    Some(command) => command,
                    None => return Ok(()),
                },
            };
            let refresh = matches!(
                command,
                HostCommand::Register { .. }
                    | HostCommand::Share { .. }
                    | HostCommand::Start { .. }
            );
            let blocklist = matches!(
                command,
                HostCommand::Block { .. } | HostCommand::Unblock { .. }
            );
            let result = self.command(service, command, &mut hidden).await;
            if refresh {
                projects = self.catalog.managed_workspaces().await?;
            }
            let response = match result {
                Ok(Some(event)) => event,
                Ok(None) => continue,
                Err(_) if blocklist => HostEvent::BlocklistFailed,
                Err(_) => HostEvent::Failed,
            };
            timeout(WRITE_TIMEOUT, writer.send(&response)).await??;
        }
    }

    async fn command(
        self: &Arc<Self>,
        service: &Service,
        command: HostCommand,
        pending: &mut HashSet<storage::ConversationId>,
    ) -> Result<Option<HostEvent>> {
        match command {
            HostCommand::Start { address, name } => {
                self.catalog.refresh().await?;
                self.start(service, address, name).await?;
            }
            HostCommand::Stop => self.stop().await,
            HostCommand::Issue { request, password } => {
                let event = match self.gate.issue(password).await {
                    Ok((challenge, code)) => HostEvent::Issued {
                        request,
                        challenge,
                        code,
                    },
                    Err(_) => HostEvent::IssueFailed { request },
                };
                return Ok(Some(event));
            }
            HostCommand::Decide { request, allow } => self.gate.decide(request, allow).await?,
            HostCommand::Disconnect { fingerprint } => {
                self.gate.disconnect(&fingerprint).await;
                self.retire().await;
            }
            HostCommand::Revoke { fingerprint } => {
                let revoked = self.gate.revoke(&fingerprint).await;
                self.retire().await;
                revoked?;
            }
            HostCommand::Block { target } => {
                self.gate.block(target).await?;
                self.retire().await;
            }
            HostCommand::Unblock { fingerprint } => self.gate.unblock(fingerprint).await?,
            HostCommand::Visibility { hidden, more } => {
                ensure!(
                    hidden.len() <= e_runtime::remote::VISIBILITY_BATCH
                        && pending.len() + hidden.len() <= 1_000_000,
                    "oversized visibility update"
                );
                for id in hidden {
                    pending.insert(storage::ConversationId::parse(&id)?);
                }
                if !more {
                    self.catalog.replace_hidden(std::mem::take(pending));
                }
            }
            HostCommand::Register { paths } => {
                ensure!(paths.len() <= 512, "too many registrations");
                self.catalog.refresh().await?;
                for path in paths {
                    // Stale and unshareable local sidebar entries are not a sharing grant.
                    let _ = self.catalog.register(path).await;
                }
            }
            HostCommand::Share { workspace, enabled } => {
                self.catalog.set_shared(&workspace, enabled).await?;
                if !enabled {
                    let links: Vec<_> = self.links.lock().unwrap().values().cloned().collect();
                    for link in links {
                        link.exclude(&workspace).await;
                    }
                }
            }
        }
        Ok(None)
    }

    async fn start(
        self: &Arc<Self>,
        service: &Service,
        address: SocketAddrV4,
        name: String,
    ) -> Result<()> {
        ensure!(discovery::valid_name(&name), "invalid name");
        let peer = Peer {
            name,
            fingerprint: self.key.fingerprint().into(),
        };
        {
            let mut slot = self.listener.lock().unwrap();
            if slot.is_none() {
                let endpoint = self.key.listen(address.into())?;
                let SocketAddr::V4(address) = endpoint.local_addr()? else {
                    anyhow::bail!("IPv4 required")
                };
                let host = self.clone();
                let service = service.clone();
                let source = endpoint.clone();
                let task = tokio::spawn(async move { host.listen(service, source).await });
                *slot = Some(Listener {
                    endpoint,
                    address,
                    peer: peer.clone(),
                    enabled: false,
                    advertising: None,
                    task,
                });
            }
            let listener = slot.as_mut().unwrap();
            ensure!(
                address == listener.address
                    || (address.port() == 0 && address.ip() == listener.address.ip()),
                "address in use"
            );
            listener.pause();
            listener.enabled = true;
            listener.peer = peer.clone();
            if !address.ip().is_loopback() {
                let hint = peer.clone();
                let address = listener.address;
                listener.advertising = Some(tokio::spawn(async move {
                    let announcement = bonjour::Announcement::publish(&hint, address).ok();
                    let _ = discovery::advertise(hint, address).await;
                    // A failed broadcast must not withdraw Bonjour before sharing stops.
                    if announcement.is_some() {
                        std::future::pending::<()>().await;
                    }
                }));
            }
        }
        self.gate.present(peer).await;
        Ok(())
    }

    async fn listen(self: Arc<Self>, service: Service, endpoint: quinn::Endpoint) {
        let pending = Arc::new(Semaphore::new(16));
        let mut connections = JoinSet::new();
        let mut reaper = interval(Duration::from_millis(500));
        reaper.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = reaper.tick() => {
                    self.retire().await;
                    if self.gate.status().await.incoming.is_empty() {
                        let mut slot = self.listener.lock().unwrap();
                        if slot.as_ref().is_some_and(|l| !l.enabled) {
                            slot.take();
                            break;
                        }
                    }
                }
                Some(_) = connections.join_next() => (),
                incoming = endpoint.accept() => {
                    let Some(incoming) = incoming else { break };
                    let SocketAddr::V4(source) = incoming.remote_address() else { incoming.ignore(); continue };
                    if !(source.ip().is_private() || source.ip().is_link_local() || source.ip().is_loopback()) {
                        incoming.ignore();
                        continue;
                    }
                    let Ok(permit) = pending.clone().try_acquire_owned() else { incoming.refuse(); continue };
                    let host = self.clone();
                    let service = service.clone();
                    connections.spawn(async move {
                        let Ok(Ok(connection)) = timeout(Duration::from_secs(10), incoming).await else { return };
                        let Ok(grant) = host.gate.accept(&connection).await else {
                            connection.close(1u32.into(), b"unavailable");
                            return;
                        };
                        drop(permit);
                        let link = {
                            let mut links = host.links.lock().unwrap();
                            if grant.resumed { links.get(&grant.link).cloned() } else {
                                Link::new(service, host.catalog.clone(), &grant.link).ok().inspect(|link| {
                                    links.insert(grant.link.clone(), link.clone());
                                })
                            }
                        };
                        let Some(link) = link else {
                            host.gate.disconnect(&grant.peer.fingerprint).await;
                            return;
                        };
                        if link.run(&connection).await {
                            host.gate.disconnect(&grant.peer.fingerprint).await;
                        } else {
                            host.gate.lost(&grant.link, &connection).await;
                            connection.close(1u32.into(), b"link lost");
                        }
                        host.retire().await;
                    });
                }
            }
        }
    }

    async fn retire(&self) {
        let names: Vec<_> = self.links.lock().unwrap().keys().cloned().collect();
        for name in names {
            if !self.gate.retained(&name).await {
                let expired = self.links.lock().unwrap().remove(&name);
                if let Some(link) = expired {
                    link.close().await;
                }
            }
        }
    }

    pub(super) async fn stop(&self) {
        self.gate.absent();
        self.listener.lock().unwrap().take();
        for peer in self.gate.status().await.incoming {
            self.gate.disconnect(&peer.fingerprint).await;
        }
        self.retire().await;
    }
}
