//! A remote subscription never passes through LocalHost or opens a local database.
use crate::directory::{Directory, Link, Mount, ServerId, WorkspaceKey};
use anyhow::{bail, ensure, Result};
use e_runtime::{
    host_catalog::{ConversationCursor, ConversationPage, Models, WorkspaceId},
    lan::{
        peer_id,
        quinn::Connection,
        streams::{self, call, Listing, Reply, Request},
    },
    session_client::{remote::Open, Attachment, ResumePoint, SessionClient},
    shared_session::Route,
};
use std::time::Duration;
use tokio::time::{interval, timeout, MissedTickBehavior};

mod content;

#[derive(Clone)]
pub struct Visitor {
    pub(crate) link: Link,
    connection: Connection,
    server: ServerId,
}

#[derive(Clone)]
pub struct RemoteWorkspace {
    mount: Mount,
    revision: u64,
    connection: Connection,
}

pub struct RemoteResume {
    workspace: WorkspaceKey,
    revision: u64,
    point: ResumePoint,
}

impl Visitor {
    pub fn admitted(link: Link, connection: Connection) -> Result<Self> {
        let server = peer_id(&connection)?
            .parse::<ServerId>()
            .map_err(anyhow::Error::msg)?;
        ensure!(&server == link.server(), "unexpected host");
        Ok(Self {
            link,
            connection,
            server,
        })
    }

    pub async fn directory(&self) -> Result<Vec<Listing>> {
        Self::read_directory(&self.connection).await
    }

    pub(crate) async fn read_directory(connection: &Connection) -> Result<Vec<Listing>> {
        let Reply::Directory(items) = call(connection, Request::Directory).await? else {
            bail!("directory unavailable")
        };
        Ok(items)
    }

    pub(crate) fn workspace(
        &self,
        directory: &Directory,
        key: &WorkspaceKey,
        revision: u64,
    ) -> Option<RemoteWorkspace> {
        if key.server != self.server
            || !directory
                .available(&self.link)?
                .contains_key(&key.workspace)
        {
            return None;
        }
        Some(RemoteWorkspace {
            mount: directory.mount(key)?,
            revision,
            connection: self.connection.clone(),
        })
    }

    pub(crate) async fn set_mounted(
        &self,
        key: &WorkspaceKey,
        revision: u64,
        enabled: bool,
    ) -> Result<u64> {
        ensure!(key.server == self.server, "wrong execution host");
        let workspace = WorkspaceId(key.workspace.clone());
        let request = if enabled {
            Request::Mount {
                workspace,
                revision,
            }
        } else {
            Request::Unmount {
                workspace,
                revision,
            }
        };
        match call(&self.connection, request)
            .await
            .inspect_err(|_| self.abandon())?
        {
            Reply::Ok if enabled => Ok(revision),
            Reply::Unmounted { revision: next } if !enabled && next >= revision => Ok(next),
            _ => bail!("workspace unavailable"),
        }
    }

    pub async fn disconnect(&self) {
        let _ = timeout(
            Duration::from_secs(2),
            call(&self.connection, Request::Disconnect),
        )
        .await;
        self.connection.close(0u32.into(), b"disconnect");
    }

    pub(crate) fn abandon(&self) {
        self.connection.close(1u32.into(), b"link unavailable");
    }

    pub(crate) fn closed(&self) -> bool {
        self.connection.close_reason().is_some()
    }

    pub(crate) fn terminated(&self) -> bool {
        matches!(self.connection.close_reason(), Some(e_runtime::lan::quinn::ConnectionError::ApplicationClosed(reason)) if reason.error_code == 0u32.into())
    }

    /// Detect loss independently of slow directory or resource streams.
    pub async fn lost(&self) {
        let mut timer = interval(Duration::from_secs(3));
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut missed = 0;
        loop {
            tokio::select! {
                _ = self.connection.closed() => break,
                _ = timer.tick() => (),
            }
            match timeout(
                Duration::from_secs(3),
                call(&self.connection, Request::Ping),
            )
            .await
            {
                Ok(Ok(Reply::Ok)) => missed = 0,
                _ => missed += 1,
            }
            if missed >= 3 {
                self.abandon();
                break;
            }
        }
    }
}

impl RemoteWorkspace {
    pub fn key(&self) -> &WorkspaceKey {
        self.mount.key()
    }

    pub fn live(&self) -> bool {
        self.mount.live() && self.connection.close_reason().is_none()
    }

    fn id(&self) -> WorkspaceId {
        WorkspaceId(self.key().workspace.clone())
    }

    async fn read(&self, request: Request) -> Result<Reply> {
        ensure!(self.live(), "workspace offline");
        let reply = call(&self.connection, request).await?;
        ensure!(self.live(), "workspace retired");
        Ok(reply)
    }

    pub async fn conversations(
        &self,
        before: Option<ConversationCursor>,
    ) -> Result<ConversationPage> {
        match self
            .read(Request::Conversations {
                workspace: self.id(),
                revision: self.revision,
                before,
            })
            .await?
        {
            Reply::Conversations(page) => Ok(page),
            _ => bail!("conversations unavailable"),
        }
    }

    pub async fn models(&self) -> Result<Models> {
        match self
            .read(Request::Models {
                workspace: self.id(),
                revision: self.revision,
            })
            .await?
        {
            Reply::Models(models) => Ok(models),
            _ => bail!("models unavailable"),
        }
    }

    pub async fn complete(&self, query: String) -> Result<Vec<String>> {
        match self
            .read(Request::Complete {
                workspace: self.id(),
                revision: self.revision,
                query,
            })
            .await?
        {
            Reply::Completions(names) => Ok(names),
            _ => bail!("completion unavailable"),
        }
    }

    pub async fn attach(
        &self,
        existing: Option<String>,
        route: Route,
    ) -> Result<(SessionClient, Attachment)> {
        ensure!(self.live(), "workspace offline");
        let workspace = self.key().workspace.clone();
        let request = match existing {
            Some(conversation) => Open::Observe {
                workspace,
                revision: self.revision,
                conversation,
                cursor: None,
            },
            None => Open::Create {
                workspace,
                revision: self.revision,
                route,
            },
        };
        let subscription = streams::session(&self.connection)
            .await?
            .attach(request)
            .await?;
        ensure!(self.live(), "workspace retired");
        Ok(subscription)
    }

    pub fn checkpoint(&self, point: ResumePoint) -> RemoteResume {
        RemoteResume {
            workspace: self.key().clone(),
            revision: self.revision,
            point,
        }
    }

    pub async fn resume(&self, saved: &RemoteResume) -> Result<(SessionClient, Attachment)> {
        ensure!(
            self.live() && self.key() == &saved.workspace && self.revision == saved.revision,
            "wrong or retired workspace"
        );
        let subscription = streams::session(&self.connection)
            .await?
            .resume(self.key().workspace.clone(), self.revision, &saved.point)
            .await?;
        ensure!(self.live(), "workspace retired");
        Ok(subscription)
    }
}
