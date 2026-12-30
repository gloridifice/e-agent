//! Desktop-only management and discovery. Neither is required to visit a host.
use super::{Event, Provider, Visitors, WorkspaceUpdates};
use crate::{
    devices::{DeviceCommand, Devices, VisitorCommand},
    directory::WorkspaceKey,
    LocalHost,
};
use anyhow::{anyhow, Context, Result};
use e_runtime::{
    lan::discovery,
    remote::{HostCommand, HostEvent, Peer},
};
use std::{net::SocketAddrV4, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
    time::timeout,
};

enum Done {
    Discovery(Result<Vec<(Peer, SocketAddrV4)>>),
    Host(Box<HostEvent>),
    HostClosed,
}

pub struct Fleet {
    local: LocalHost,
    visitors: Visitors,
    host: Option<mpsc::Sender<HostCommand>>,
    hidden: watch::Sender<std::sync::Arc<[String]>>,
    devices: Devices,
    tasks: JoinSet<Done>,
    updates: mpsc::Sender<Done>,
    events: mpsc::Receiver<Done>,
}

impl Fleet {
    pub async fn open(local: LocalHost) -> Result<Self> {
        let visitors =
            Visitors::open(Provider::Proxy(local.clone()), local.state_dir().to_owned()).await?;
        let (updates, events) = mpsc::channel(32);
        Ok(Self {
            local,
            visitors,
            host: None,
            hidden: watch::channel(Default::default()).0,
            devices: Devices::default(),
            tasks: JoinSet::new(),
            updates,
            events,
        })
    }

    pub fn workspace(&self, key: &WorkspaceKey) -> Option<WorkspaceUpdates> {
        self.visitors.workspace(key)
    }

    pub fn view(&self) -> Devices {
        let view = self.visitors.view();
        Devices {
            pairing: view.pairing,
            outgoing: view.outgoing,
            projects: view.projects,
            ..self.devices.clone()
        }
    }

    pub fn command(&mut self, command: DeviceCommand) -> Result<()> {
        match command {
            DeviceCommand::Visibility(ids) => {
                self.hidden.send_replace(ids.into());
            }
            DeviceCommand::Host(command) => {
                if self.host.is_none() {
                    let (tx, rx) = mpsc::channel(16);
                    self.host = Some(tx);
                    let local = self.local.clone();
                    let updates = self.updates.clone();
                    let visibility = self.hidden.subscribe();
                    self.tasks.spawn(async move {
                        let _ = manage(local, rx, updates, visibility).await;
                        Done::HostClosed
                    });
                }
                self.host
                    .as_ref()
                    .unwrap()
                    .try_send(command)
                    .map_err(|_| anyhow!("management unavailable"))?;
            }
            DeviceCommand::Discover => {
                if !self.devices.discovering {
                    self.devices.discovering = true;
                    self.tasks
                        .spawn(async { Done::Discovery(discovery::discover().await) });
                }
            }
            command => {
                let command = match command {
                    DeviceCommand::Pair {
                        request,
                        address,
                        secret,
                        remember,
                    } => VisitorCommand::Pair {
                        request,
                        address,
                        secret,
                        remember,
                    },
                    DeviceCommand::CancelPair { request } => VisitorCommand::CancelPair { request },
                    DeviceCommand::Retry(server) => VisitorCommand::Retry(server),
                    DeviceCommand::Disconnect(server) => VisitorCommand::Disconnect(server),
                    DeviceCommand::Forget(server) => VisitorCommand::Forget(server),
                    DeviceCommand::Attach(key) => VisitorCommand::Attach(key),
                    DeviceCommand::Remove(key) => VisitorCommand::Remove(key),
                    _ => unreachable!(),
                };
                let name = self
                    .devices
                    .host
                    .identity
                    .as_ref()
                    .map(|peer| peer.name.clone());
                self.visitors.command_with_name(command, name)?;
            }
        }
        Ok(())
    }

    pub async fn shutdown(self) {
        drop(self.tasks);
        self.visitors.shutdown().await;
    }

    pub async fn next(&mut self) -> Event {
        let result = tokio::select! {
            event = self.visitors.next() => return event,
            Some(event) = self.events.recv() => event,
            Some(result) = self.tasks.join_next(), if !self.tasks.is_empty() => match result {
                Ok(event) => event,
                Err(_) => return Event::Failed,
            },
        };
        match result {
            Done::HostClosed => {
                self.host = None;
                self.devices.host = Default::default();
                return Event::Failed;
            }
            Done::Host(event) => match *event {
                HostEvent::Status { state } => self.devices.host = state,
                HostEvent::Issued {
                    request,
                    challenge,
                    code,
                } => {
                    self.devices.host.challenge = Some(challenge);
                    return Event::Issued {
                        request,
                        generation: challenge.generation,
                        code,
                    };
                }
                HostEvent::IssueFailed { request } => return Event::IssueFailed(request),
                HostEvent::BlocklistFailed => return Event::BlocklistFailed,
                HostEvent::Failed if self.devices.host.listening.is_none() => {
                    return Event::HostFailed;
                }
                HostEvent::Failed => return Event::Failed,
            },
            Done::Discovery(hints) => {
                self.devices.discovering = false;
                let Ok(hints) = hints else {
                    return Event::Failed;
                };
                self.devices.discovered = hints;
            }
        }
        Event::Changed
    }
}

async fn manage(
    local: LocalHost,
    mut commands: mpsc::Receiver<HostCommand>,
    updates: mpsc::Sender<Done>,
    mut visibility: watch::Receiver<std::sync::Arc<[String]>>,
) -> Result<()> {
    use e_runtime::remote::VISIBILITY_BATCH;
    let (mut reader, mut writer) = local.management().await?.split();
    visibility.mark_changed();
    loop {
        tokio::select! {
            biased;
            result = visibility.changed() => {
                result?;
                let ids = visibility.borrow_and_update().clone();
                let mut rest = ids.as_ref();
                loop {
                    let (batch, remaining) = rest.split_at(rest.len().min(VISIBILITY_BATCH));
                    let command = HostCommand::Visibility { hidden: batch.to_vec(), more: !remaining.is_empty() };
                    timeout(Duration::from_secs(5), writer.send(&command)).await??;
                    if remaining.is_empty() { break; }
                    rest = remaining;
                }
            }
            command = commands.recv() => match command {
                Some(command) => timeout(Duration::from_secs(5), writer.send(&command)).await??,
                None => return Ok(()),
            },
            event = reader.recv::<HostEvent>() => {
                let event = event?.context("management closed")?;
                if updates.send(Done::Host(Box::new(event))).await.is_err() { return Ok(()); }
            }
        }
    }
}
