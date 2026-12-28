mod activity;
mod branch;
use super::content::Streams;
use crate::shared_session::activity::ReaderSlots;
#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
mod tests;
use super::{RemoteHold, Scope, Service};
use crate::{host_catalog::HostCatalog, storage::ConversationId};
use anyhow::{ensure, Context, Result};
use e_runtime::{
    host_catalog::WorkspaceId,
    lan::{
        quinn::Connection,
        streams::{self, Incoming, Listing, Reply, Request},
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
    branch: Arc<branch::Probe>,
    catalog_generation: u64,
}

#[derive(Clone, Copy, Default)]
struct Revision {
    mount: u64,
    visibility: u64,
}

enum Retirement {
    Unmount(u64),
    Unavailable(u64),
    Excluded,
}

#[derive(Default)]
struct Mounts {
    active: HashMap<WorkspaceId, Mounted>,
    revisions: HashMap<WorkspaceId, Revision>,
    closed: bool,
    catalog_dirty: bool,
}

impl Mounts {
    fn revision(&self, id: &WorkspaceId) -> u64 {
        self.revisions.get(id).map_or(0, |r| r.mount)
    }
}

/// Lives for the admitted link, not the current QUIC connection. Each mount
/// has a distinct cancellation channel so unmount never affects another root.
pub(crate) struct Link {
    service: Service,
    catalog: HostCatalog,
    mounts: Mutex<Mounts>,
    retired: tokio::sync::watch::Sender<()>,
    _hold: RemoteHold,
}

impl Link {
    pub fn new(service: Service, catalog: HostCatalog, name: &str) -> Result<Arc<Self>> {
        let hold = service.hold_remote(name)?;
        Ok(Arc::new(Self {
            service,
            catalog,
            mounts: Mutex::default(),
            retired: tokio::sync::watch::channel(()).0,
            _hold: hold,
        }))
    }

    fn scope(&self, id: &WorkspaceId, revision: u64) -> Result<(Arc<Scope>, String)> {
        let mounts = self.mounts.lock().unwrap();
        ensure!(mounts.revision(id) == revision, "mount retired");
        let mount = mounts.active.get(id).context("not attached")?;
        Ok((mount.scope.clone(), mount.hold.name.clone()))
    }

    pub(crate) fn catalog_changed(&self, workspace: &std::path::Path) {
        let mut mounts = self.mounts.lock().unwrap();
        let Mounts {
            active,
            catalog_dirty,
            ..
        } = &mut *mounts;
        for mount in active.values_mut() {
            if mount.scope.workspace == workspace {
                mount.catalog_generation = mount.catalog_generation.wrapping_add(1);
                *catalog_dirty = true;
            }
        }
    }

    pub async fn exclude(&self, id: &WorkspaceId) {
        self.retire(id, Retirement::Excluded).await;
    }

    async fn retire(&self, id: &WorkspaceId, reason: Retirement) -> u64 {
        let (removed, revision) = {
            let mut mounts = self.mounts.lock().unwrap();
            if let Retirement::Unmount(expected) | Retirement::Unavailable(expected) = reason {
                let current = mounts.revision(id);
                if current != expected || !mounts.active.contains_key(id) {
                    return current;
                }
            }
            let revision = mounts.revisions.entry(id.clone()).or_default();
            revision.mount += 1;
            // A visitor unmount invalidates access, not the host's directory listing.
            if !matches!(reason, Retirement::Unmount(_)) {
                revision.visibility += 1;
            }
            let next = revision.mount;
            (mounts.active.remove(id), next)
        };
        if let Some(mount) = removed {
            self.retired.send_replace(());
            self.service.release_remote(&mount.hold.name).await;
        }
        revision
    }

    pub async fn close(&self) {
        let mounts = {
            let mut mounts = self.mounts.lock().unwrap();
            mounts.closed = true;
            std::mem::take(&mut mounts.active)
        };
        self.retired.send_replace(());
        for mount in mounts.values() {
            self.service.release_remote(&mount.hold.name).await;
        }
    }

    async fn request(&self, request: Request) -> Result<Reply> {
        match request {
            Request::Directory => {
                let (before, active) = {
                    let mounts = self.mounts.lock().unwrap();
                    (
                        mounts.revisions.clone(),
                        mounts.active.keys().cloned().collect::<Vec<_>>(),
                    )
                };
                let rows = self.catalog.list_workspaces().await?;
                for id in active {
                    if !rows.iter().any(|row| row.id == id) {
                        let revision = before.get(&id).map_or(0, |r| r.mount);
                        self.retire(&id, Retirement::Unavailable(revision)).await;
                    }
                }
                let mounts = self.mounts.lock().unwrap();
                let listings = rows
                    .into_iter()
                    .filter_map(|workspace| {
                        let revision = mounts
                            .revisions
                            .get(&workspace.id)
                            .copied()
                            .unwrap_or_default();
                        (before.get(&workspace.id).map_or(0, |r| r.visibility)
                            == revision.visibility)
                            .then(|| Listing {
                                catalog_generation: mounts
                                    .active
                                    .get(&workspace.id)
                                    .map_or(0, |m| m.catalog_generation),
                                workspace,
                                revision: revision.mount,
                            })
                    })
                    .collect();
                Ok(Reply::Directory(listings))
            }
            Request::Mount {
                workspace,
                revision,
            } => {
                let result = Scope::open(self.catalog.clone(), workspace.clone()).await;
                let scope = self.checked(&workspace, revision, result).await?;
                let mut mounts = self.mounts.lock().unwrap();
                ensure!(
                    !mounts.closed && mounts.revision(&workspace) == revision,
                    "share retired"
                );
                if !mounts.active.contains_key(&workspace) {
                    ensure!(
                        mounts.active.len() < e_runtime::session_activity::MAX_MOUNTS,
                        "too many mounts"
                    );
                    let name = ConversationId::random()?;
                    let hold = self.service.hold_remote(name.as_str())?;
                    mounts.active.insert(
                        workspace,
                        Mounted {
                            scope,
                            hold,
                            branch: Default::default(),
                            catalog_generation: 0,
                        },
                    );
                }
                Ok(Reply::Ok)
            }
            Request::Unmount {
                workspace,
                revision,
            } => Ok(Reply::Unmounted {
                revision: self.retire(&workspace, Retirement::Unmount(revision)).await,
            }),
            Request::Conversations {
                workspace,
                revision,
                before,
            } => {
                self.scoped(&workspace, revision, async {
                    Ok(Reply::Conversations(
                        self.catalog.list_conversations(&workspace, before).await?,
                    ))
                })
                .await
            }
            Request::Branch {
                workspace,
                revision,
            } => {
                self.scoped(&workspace, revision, async {
                    let (scope, probe) = {
                        let mounts = self.mounts.lock().unwrap();
                        ensure!(mounts.revision(&workspace) == revision, "mount retired");
                        let mount = mounts.active.get(&workspace).context("not attached")?;
                        (mount.scope.clone(), mount.branch.clone())
                    };
                    scope.check(None).await?;
                    let status = probe.read(&scope.workspace).await;
                    scope.check(None).await?;
                    Ok(Reply::Branch(status))
                })
                .await
            }
            Request::Models {
                workspace,
                revision,
            } => {
                self.scoped(&workspace, revision, async {
                    Ok(Reply::Models(self.catalog.models(&workspace).await?))
                })
                .await
            }
            Request::Complete {
                workspace,
                revision,
                query,
            } => {
                self.scoped(&workspace, revision, async {
                    Ok(Reply::Completions(
                        self.catalog.complete(&workspace, &query).await?,
                    ))
                })
                .await
            }
            Request::Ping | Request::Disconnect => anyhow::bail!("not a directory request"),
        }
    }

    async fn scoped(
        &self,
        id: &WorkspaceId,
        revision: u64,
        read: impl std::future::Future<Output = Result<Reply>>,
    ) -> Result<Reply> {
        self.scope(id, revision)?;
        let result = read.await;
        self.scope(id, revision)?;
        self.checked(id, revision, result).await
    }

    async fn checked<T>(&self, id: &WorkspaceId, revision: u64, result: Result<T>) -> Result<T> {
        if matches!(&result, Err(error) if error.is::<crate::host_catalog::WorkspaceUnavailable>())
        {
            self.retire(id, Retirement::Unavailable(revision)).await;
        }
        result
    }

    async fn subscribe(
        &self,
        mut stream: e_runtime::session_client::remote::SessionStream,
        streams: Streams,
    ) -> Result<()> {
        let open = stream.accept().await?;
        let revision = open.revision();
        let (scope, link) = self.scope(&WorkspaceId(open.workspace().to_owned()), revision)?;
        let target = self
            .checked(&scope.id, revision, scope.target(open).await)
            .await?;
        self.scope(&scope.id, revision)?;
        let registration = streams.register(stream.index().context("missing stream")?);
        let session = self.service.serve_remote(
            stream.split(),
            target,
            link,
            scope.clone(),
            Some(registration.content.clone()),
        );
        tokio::select! {
            result = session => result?,
            _ = async {
                loop {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    if scope.check(None).await.is_err() { break; }
                }
            } => {
                self.retire(&scope.id, Retirement::Unavailable(revision)).await;
            }
        }
        Ok(())
    }

    /// True means an explicit, non-recoverable disconnect. A read deadline
    /// applies even to a device that never opens a conversation.
    pub async fn run(self: &Arc<Self>, connection: &Connection) -> bool {
        let streams = Streams::default();
        let readers = Arc::new(ReaderSlots::new());
        let mut activity = JoinSet::new();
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
                Some(_) = activity.join_next() => (),
                Some(result) = headers.join_next() => {
                    let Ok(Ok(stream)) = result else { continue };
                    let link = self.clone();
                    match stream {
                        Incoming::Rpc(Request::Ping, response) => {
                            last_ping = Instant::now();
                            if tasks.len() < 40 {
                                let dirty = std::mem::take(&mut self.mounts.lock().unwrap().catalog_dirty);
                                let reply = if dirty { Reply::CatalogChanged } else { Reply::Ok };
                                tasks.spawn(async move { let _ = response.reply(&reply).await; });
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
                        Incoming::Activity(mounts, send) if activity.len() < ReaderSlots::CAPACITY => {
                            let readers = readers.clone();
                            activity.spawn(async move {
                                let _ = link.activity(&readers, mounts, send).await;
                            });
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
