//! Separate interactive and bulk streams on an admitted connection.
pub mod activity;
mod content;
use crate::{
    host_catalog::{ConversationCursor, ConversationPage, Models, Workspace, WorkspaceId},
    session_client::remote::SessionStream,
};
use anyhow::{bail, ensure, Result};
#[cfg(feature = "local")]
pub use content::relay_content;
pub(crate) use content::upload;
pub use content::{download, Transfer, TransferRequest};
use quinn::{Connection, RecvStream, SendStream};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::{io::AsyncReadExt, time::timeout};

const RPC: u8 = 1;
const SESSION: u8 = 2;
const MAX_REQUEST: usize = 8192;
const MAX_REPLY: usize = 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(8);

/// The bookmark ID survives removal. Every scoped request echoes the revision
/// of its mount on this link, including after transport recovery.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listing {
    pub workspace: Workspace,
    pub revision: u64,
    /// Changes only for a mounted workspace; never used for admission.
    pub catalog_generation: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Ping,
    Directory,
    Mount {
        workspace: WorkspaceId,
        revision: u64,
    },
    Unmount {
        workspace: WorkspaceId,
        revision: u64,
    },
    Conversations {
        workspace: WorkspaceId,
        revision: u64,
        before: Option<ConversationCursor>,
    },
    Branch {
        workspace: WorkspaceId,
        revision: u64,
    },
    Models {
        workspace: WorkspaceId,
        revision: u64,
    },
    Complete {
        workspace: WorkspaceId,
        revision: u64,
        query: String,
    },
    Disconnect,
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "reply",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Reply {
    Ok,
    CatalogChanged,
    Unavailable,
    Unmounted { revision: u64 },
    Directory(Vec<Listing>),
    Conversations(ConversationPage),
    Branch(Option<crate::host_catalog::Branch>),
    Models(Models),
    Completions(Vec<String>),
}

pub enum Incoming {
    Rpc(Request, Responder),
    Session(SessionStream),
    Content(Transfer),
    Activity(Vec<crate::session_activity::Mount>, SendStream),
}

pub struct Responder(SendStream);

impl Responder {
    pub async fn reply(mut self, value: &Reply) -> Result<()> {
        let bytes = serde_json::to_vec(value)?;
        ensure!(bytes.len() <= MAX_REPLY, "reply too large");
        timeout(DEADLINE, self.0.write_all(&bytes)).await??;
        self.0.finish()?;
        Ok(())
    }
}

pub async fn incoming((send, mut recv): (SendStream, RecvStream)) -> Result<Incoming> {
    timeout(DEADLINE, async {
        match recv.read_u8().await? {
            RPC => {
                let request = serde_json::from_slice(&recv.read_to_end(MAX_REQUEST).await?)?;
                Ok(Incoming::Rpc(request, Responder(send)))
            }
            SESSION => {
                let index = recv.id().index();
                Ok(Incoming::Session(
                    SessionStream::new(tokio::io::join(recv, send)).numbered(index),
                ))
            }
            activity::TAG => activity::accept(send, recv).await,
            content::CONTENT => Ok(Incoming::Content(Transfer::receive(send, recv).await?)),
            _ => bail!("unknown visitor stream"),
        }
    })
    .await?
}

pub async fn call(connection: &Connection, request: Request) -> Result<Reply> {
    timeout(DEADLINE, async {
        let mut bytes = vec![RPC];
        serde_json::to_writer(&mut bytes, &request)?;
        ensure!(bytes.len() <= MAX_REQUEST + 1, "request too large");
        let (mut send, mut recv) = connection.open_bi().await?;
        send.write_all(&bytes).await?;
        send.finish()?;
        Ok(serde_json::from_slice(&recv.read_to_end(MAX_REPLY).await?)?)
    })
    .await?
}

pub async fn session(connection: &Connection) -> Result<SessionStream> {
    timeout(DEADLINE, async {
        let (mut send, recv) = connection.open_bi().await?;
        send.write_all(&[SESSION]).await?;
        let index = send.id().index();
        Ok(SessionStream::new(tokio::io::join(recv, send))
            .numbered(index)
            .on_connection(connection.clone()))
    })
    .await?
}
