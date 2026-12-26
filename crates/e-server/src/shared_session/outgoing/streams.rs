use super::WRITE_TIMEOUT;
use crate::shared_session::activity::ReaderSlots;
use anyhow::{ensure, Context, Result};
use e_runtime::{
    host_catalog::WorkspaceId,
    lan::{
        streams::{self, Reply, Request, TransferRequest},
        visit::{Access, Operation},
    },
    local_ipc,
    session_client::remote::Open,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::{sync::watch, time::timeout};

type Lifetime = watch::Sender<()>;
#[derive(Clone, Default)]
pub(super) struct Mounts(Arc<Mutex<HashMap<WorkspaceId, (u64, Lifetime)>>>);

impl Mounts {
    fn live(&self, id: &WorkspaceId, revision: u64) -> Result<watch::Receiver<()>> {
        let mounts = self.0.lock().unwrap();
        let (current, live) = mounts.get(id).context("workspace not mounted")?;
        ensure!(*current == revision, "mount retired");
        Ok(live.subscribe())
    }

    pub(super) fn reconcile(&self, rows: &[streams::Listing]) {
        self.0.lock().unwrap().retain(|id, (revision, _)| {
            rows.iter()
                .any(|row| row.workspace.id == *id && row.revision <= *revision)
        });
    }
}

pub(super) struct Active {
    connection: Access,
    mounts: Mounts,
    sessions: Mutex<HashMap<u64, Lifetime>>,
    activity: ReaderSlots,
    retired: watch::Sender<bool>,
}

struct Session<'a>(&'a Active, u64);
impl Drop for Session<'_> {
    fn drop(&mut self) {
        self.0.sessions.lock().unwrap().remove(&self.1);
    }
}

impl Active {
    pub(super) fn retire(&self) {
        self.retired.send_replace(true);
    }

    pub(super) async fn serve(
        &self,
        ipc: local_ipc::Connection,
        operation: Operation,
        bulk: &tokio::sync::Semaphore,
    ) -> Result<()> {
        let mut retired = self.retired.subscribe();
        tokio::select! {
            biased;
            _ = retired.wait_for(|done| *done) => Ok(()),
            _ = self.connection.closed() => Ok(()),
            result = async {
                match operation {
                    Operation::Call(request) => self.call(ipc, request).await,
                    Operation::Session => self.session(ipc).await,
                    Operation::Activity(mounts) => self.activity(ipc, mounts).await,
                    Operation::Content(request) => {
                        let _permit = bulk.try_acquire()?;
                        self.content(ipc, request).await
                    }
                }
            } => result,
        }
    }

    pub(super) fn new(connection: Access, mounts: Mounts) -> Self {
        Self {
            connection,
            mounts,
            sessions: Mutex::default(),
            activity: ReaderSlots::new(),
            retired: watch::channel(false).0,
        }
    }

    async fn activity(
        &self,
        ipc: local_ipc::Connection,
        mounts: Vec<e_runtime::session_activity::Mount>,
    ) -> Result<()> {
        streams::activity::validate(&mounts)?;
        let (mut reader, mut writer) = ipc.split();
        let _permit = tokio::select! {
            biased;
            _ = reader.recv::<()>() => return Ok(()),
            permit = self.activity.acquire() => permit?,
        };
        let mut tickets = mounts
            .iter()
            .map(|m| self.mounts.live(&m.workspace, m.revision))
            .collect::<Result<Vec<_>>>()?;
        tokio::select! {
            biased;
            // One retired mount must not disconnect the other readers on this transport.
            _ = futures_util::future::join_all(tickets.iter_mut().map(|ticket| ticket.changed())) => Ok(()),
            _ = reader.recv::<()>() => Ok(()),
            result = async {
                let transport = e_runtime::lan::visit::Transport::from(self.connection.clone());
                let mut remote = transport.activity(&mounts).await?;
                loop {
                    let mut frame = remote.next().await?;
                    ensure!(frame.valid_for(&mounts), "invalid activity frame");
                    frame.changes.retain(|(key, value)| {
                        value.is_none() || key.mount.as_ref().is_some_and(|mount| {
                            self.mounts.live(&mount.workspace, mount.revision).is_ok()
                        })
                    });
                    timeout(WRITE_TIMEOUT, writer.send(&frame)).await??;
                }
            } => result,
        }
    }

    async fn call(&self, mut ipc: local_ipc::Connection, request: Request) -> Result<()> {
        let (workspace, revision, enabled) = match &request {
            Request::Mount {
                workspace,
                revision,
            } => (workspace.clone(), *revision, true),
            Request::Unmount {
                workspace,
                revision,
            } => (workspace.clone(), *revision, false),
            Request::Complete {
                workspace,
                revision,
                ..
            }
            | Request::Branch {
                workspace,
                revision,
            }
            | Request::Models {
                workspace,
                revision,
            }
            | Request::Conversations {
                workspace,
                revision,
                ..
            } => {
                let mut live = self.mounts.live(workspace, *revision)?;
                return tokio::select! {
                    biased;
                    _ = live.changed() => Ok(()),
                    _ = ipc.recv::<()>() => Ok(()),
                    result = self.connection.call(request) => {
                        timeout(WRITE_TIMEOUT, ipc.send(&result?)).await??;
                        Ok(())
                    },
                };
            }
            Request::Ping | Request::Directory | Request::Disconnect => {
                anyhow::bail!("not a workspace request")
            }
        };
        let result = self.connection.call(request).await?;
        {
            let mut mounts = self.mounts.0.lock().unwrap();
            if enabled && matches!(result, Reply::Ok) {
                if mounts
                    .get(&workspace)
                    .is_none_or(|(old, _)| *old < revision)
                {
                    ensure!(
                        mounts.len() < e_runtime::session_activity::MAX_MOUNTS
                            || mounts.contains_key(&workspace),
                        "too many mounts"
                    );
                    mounts.insert(workspace, (revision, watch::channel(()).0));
                }
            } else if !enabled
                && matches!(result, Reply::Unmounted { .. })
                && mounts
                    .get(&workspace)
                    .is_some_and(|(old, _)| *old == revision)
            {
                mounts.remove(&workspace);
            }
        }
        timeout(WRITE_TIMEOUT, ipc.send(&result)).await??;
        Ok(())
    }

    async fn session(&self, mut ipc: local_ipc::Connection) -> Result<()> {
        let remote = self.connection.session().await?;
        let index = remote.index().context("missing session stream")?;
        timeout(WRITE_TIMEOUT, ipc.send(&index)).await??;
        let open = timeout(WRITE_TIMEOUT, ipc.recv::<Open>())
            .await??
            .context("session cancelled")?;
        let mut live = self
            .mounts
            .live(&WorkspaceId(open.workspace().into()), open.revision())?;
        self.sessions
            .lock()
            .unwrap()
            .insert(index, watch::channel(()).0);
        let _session = Session(self, index);
        tokio::select! {
            biased;
            _ = live.changed() => (),
            result = remote.relay(ipc, open) => result?,
        }
        Ok(())
    }

    async fn content(&self, ipc: local_ipc::Connection, request: TransferRequest) -> Result<()> {
        let session = match request {
            TransferRequest::Upload { session, .. } | TransferRequest::Download { session, .. } => {
                session
            }
        };
        let mut live = self
            .sessions
            .lock()
            .unwrap()
            .get(&session)
            .context("session retired")?
            .subscribe();
        tokio::select! {
            biased;
            _ = live.changed() => Ok(()),
            result = self.connection.relay_content(ipc, request) => result,
        }
    }
}
