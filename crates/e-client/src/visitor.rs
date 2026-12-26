//! Both providers supply generation-scoped streams, never local session authority.
use crate::directory::{Directory, Link, Mount, WorkspaceKey};
use anyhow::{bail, ensure, Result};
use e_runtime::{
    host_catalog::{ConversationCursor, ConversationPage, Models, WorkspaceId},
    lan::{
        streams::{Reply, Request},
        visit::Transport,
    },
    session_client::{remote::Open, Attachment, ResumePoint, SessionClient},
    shared_session::Route,
};

mod content;

#[derive(Clone)]
pub(crate) struct Visitor {
    pub(crate) link: Link,
    pub(crate) connection: Transport,
}

#[derive(Clone)]
pub struct RemoteWorkspace {
    pub(crate) mount: Mount,
    pub(crate) revision: u64,
    pub(crate) connection: Transport,
}

pub struct RemoteResume {
    workspace: WorkspaceKey,
    revision: u64,
    point: ResumePoint,
}

impl Visitor {
    pub(crate) fn workspace(
        &self,
        directory: &Directory,
        key: &WorkspaceKey,
        revision: u64,
    ) -> Option<RemoteWorkspace> {
        if &key.server != self.link.server()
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
    ) -> Result<Option<u64>> {
        ensure!(&key.server == self.link.server(), "wrong execution host");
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
        match self.connection.call(request).await {
            Ok(Reply::Ok) if enabled => Ok(Some(revision)),
            Ok(Reply::Unmounted { revision: next }) if !enabled && next >= revision => {
                Ok(Some(next))
            }
            Err(_) => Ok(None),
            _ => bail!("workspace unavailable"),
        }
    }
}

impl RemoteWorkspace {
    pub fn key(&self) -> &WorkspaceKey {
        self.mount.key()
    }

    pub fn live(&self) -> bool {
        self.mount.live()
    }

    fn id(&self) -> WorkspaceId {
        WorkspaceId(self.key().workspace.clone())
    }

    async fn read(&self, request: Request) -> Result<Reply> {
        ensure!(self.live(), "workspace offline");
        let reply = self.connection.call(request).await?;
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
        let subscription = self.connection.session().await?.attach(request).await?;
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
        let subscription = self
            .connection
            .session()
            .await?
            .resume(self.key().workspace.clone(), self.revision, &saved.point)
            .await?;
        ensure!(self.live(), "workspace retired");
        Ok(subscription)
    }
}
