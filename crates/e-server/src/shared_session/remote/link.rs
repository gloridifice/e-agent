use super::content::Streams;
#[cfg(all(test, windows))]
mod tests;
use super::{RemoteHold, Scope, Service};
use crate::{host_catalog::HostCatalog, storage::ConversationId};
use anyhow::{ensure, Context, Result};
use e_runtime::{
    host_catalog::WorkspaceId,
    lan::{
        quinn::Connection,
        streams::{self, Incoming, Reply, Request},
    },
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    task::JoinSet,
    time::{timeout, Instant},
};

struct Mounted {
    scope: Arc<Scope>,
    hold: RemoteHold,
}

/// Lives for the admitted link, not the current QUIC connection. Each mount
/// has a distinct cancellation channel so unmount never affects another root.
pub(crate) struct Link {
    service: Service,
    catalog: HostCatalog,
    mounts: Mutex<HashMap<WorkspaceId, Mounted>>,
    _hold: RemoteHold,
}

impl Link {
    pub fn new(service: Service, catalog: HostCatalog, name: &str) -> Result<Arc<Self>> {
        let hold = service.hold_remote(name)?;
        Ok(Arc::new(Self {
            service,
            catalog,
            mounts: Mutex::default(),
            _hold: hold,
        }))
    }

    fn scope(&self, id: &WorkspaceId) -> Result<(Arc<Scope>, String)> {
        let mounts = self.mounts.lock().unwrap();
        let mount = mounts.get(id).context("not attached")?;
        Ok((mount.scope.clone(), mount.hold.name.clone()))
    }

    pub async fn remove(&self, id: &WorkspaceId) {
        let removed = self.mounts.lock().unwrap().remove(id);
        if let Some(mount) = removed {
            self.service.release_remote(&mount.hold.name).await;
        }
    }

    pub async fn close(&self) {
        let mounts = std::mem::take(&mut *self.mounts.lock().unwrap());
        for mount in mounts.values() {
            self.service.release_remote(&mount.hold.name).await;
        }
    }

    async fn request(&self, request: Request) -> Result<Reply> {
        match request {
            Request::Directory => Ok(Reply::Directory(self.catalog.list_workspaces().await?)),
            Request::Mount { workspace } => {
                let scope = Scope::open(self.catalog.clone(), workspace.clone()).await?;
                let mut mounts = self.mounts.lock().unwrap();
                if !mounts.contains_key(&workspace) {
                    ensure!(mounts.len() < 128, "too many mounts");
                    let name = ConversationId::random()?;
                    let hold = self.service.hold_remote(name.as_str())?;
                    mounts.insert(workspace, Mounted { scope, hold });
                }
                Ok(Reply::Ok)
            }
            Request::Unmount { workspace } => {
                self.remove(&workspace).await;
                Ok(Reply::Ok)
            }
            Request::Conversations { workspace, before } => {
                self.scope(&workspace)?;
                Ok(Reply::Conversations(
                    self.catalog.list_conversations(&workspace, before).await?,
                ))
            }
            Request::Models { workspace } => {
                self.scope(&workspace)?;
                Ok(Reply::Models(self.catalog.models(&workspace).await?))
            }
            Request::Complete { workspace, query } => {
                self.scope(&workspace)?;
                Ok(Reply::Completions(
                    self.catalog.complete(&workspace, &query).await?,
                ))
            }
            Request::Ping | Request::Disconnect => anyhow::bail!("not a directory request"),
        }
    }

    async fn subscribe(
        &self,
        mut stream: e_runtime::session_client::remote::SessionStream,
        streams: Streams,
    ) -> Result<()> {
        let open = stream.accept().await?;
        let (scope, link) = self.scope(&WorkspaceId(open.workspace().to_owned()))?;
        let target = scope.target(open).await?;
        let registration = streams.register(stream.index().context("missing stream")?);
        self.service
            .serve_remote(
                stream.split(),
                target,
                link,
                scope,
                Some(registration.content.clone()),
            )
            .await?;
        Ok(())
    }

    /// True means an explicit, non-recoverable disconnect. A read deadline
    /// applies even to a device that never opens a conversation.
    pub async fn run(self: &Arc<Self>, connection: &Connection) -> bool {
        let streams = Streams::default();
        let mut bulk = JoinSet::new();
        let mut tasks = JoinSet::new();
        let mut headers = JoinSet::new();
        let mut last_ping = Instant::now();
        loop {
            tokio::select! {
                biased;
                _ = connection.closed() => break,
                _ = tokio::time::sleep_until(last_ping + Duration::from_secs(9)) => break,
                Some(_) = tasks.join_next() => (),
                Some(_) = bulk.join_next() => (),
                Some(result) = headers.join_next() => {
                    let Ok(Ok(stream)) = result else { continue };
                    let link = self.clone();
                    match stream {
                        Incoming::Rpc(Request::Ping, response) => {
                            last_ping = Instant::now();
                            if tasks.len() < 40 {
                                tasks.spawn(async move { let _ = response.reply(&Reply::Ok).await; });
                            }
                        }
                        Incoming::Rpc(Request::Disconnect, response) => {
                            let _ = timeout(Duration::from_millis(200), response.reply(&Reply::Ok)).await;
                            return true;
                        }
                        Incoming::Rpc(request, response) if tasks.len() < 36 => {
                            tasks.spawn(async move {
                                let reply = link.request(request).await.unwrap_or(Reply::Unavailable);
                                let _ = response.reply(&reply).await;
                            });
                        }
                        Incoming::Session(stream) if tasks.len() < 28 => {
                            let streams = streams.clone();
                            tasks.spawn(async move { let _ = link.subscribe(stream, streams).await; });
                        }
                        Incoming::Content(transfer) if bulk.len() < 2 => {
                            let streams = streams.clone();
                            bulk.spawn(async move { let _ = streams.transfer(transfer).await; });
                        }
                        _ => (),
                    }
                }
                opened = connection.accept_bi(), if headers.len() < 12 => {
                    let Ok(pair) = opened else { break };
                    headers.spawn(streams::incoming(pair));
                }
            }
        }
        false
    }
}
