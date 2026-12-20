//! Bounded session substreams on an already authenticated device link.
//! A substream is deliberately not a local IPC `Connection`.

use super::{
    invalid, preamble, subscribed, Attachment, Cursor, Reader, ResumePoint, SessionClient, Writer,
    ATTACH_TIMEOUT, WRITE_TIMEOUT,
};
use crate::shared_session::Route;
use serde::{Deserialize, Serialize};
use std::io;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};

#[derive(Serialize, Deserialize)]
#[serde(tag = "session", rename_all = "snake_case", deny_unknown_fields)]
pub enum Open {
    Observe {
        workspace: String,
        revision: u64,
        conversation: String,
        cursor: Option<Cursor>,
    },
    Create {
        workspace: String,
        revision: u64,
        route: Route,
    },
}

impl Open {
    pub fn workspace(&self) -> &str {
        match self {
            Self::Observe { workspace, .. } | Self::Create { workspace, .. } => workspace,
        }
    }

    pub fn revision(&self) -> u64 {
        match self {
            Self::Observe { revision, .. } | Self::Create { revision, .. } => *revision,
        }
    }

    fn validate(&self) -> io::Result<()> {
        let id = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        };
        if !id(self.workspace())
            || matches!(self, Self::Observe { conversation, .. } if !id(conversation))
        {
            return Err(invalid("invalid remote session identity"));
        }
        Ok(())
    }
}

#[cfg(feature = "lan")]
#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum VisitorFrame<T = crate::shared_session::ClientMessage> {
    Files { batch: u64, message: T },
    Ordinary(T),
}

pub struct SessionStream {
    #[cfg(feature = "lan")]
    index: Option<u64>,
    #[cfg(feature = "lan")]
    connection: Option<crate::lan::visit::Transport>,
    reader: Reader,
    writer: Writer,
}

impl SessionStream {
    pub fn new(io: impl AsyncRead + AsyncWrite + Send + Unpin + 'static) -> Self {
        let (reader, writer) = crate::session_frame::session_frames(io);
        Self {
            #[cfg(feature = "lan")]
            index: None,
            #[cfg(feature = "lan")]
            connection: None,
            reader,
            writer,
        }
    }

    #[cfg(feature = "lan")]
    pub(crate) fn numbered(mut self, index: u64) -> Self {
        self.index = Some(index);
        self
    }

    #[cfg(feature = "lan")]
    pub(crate) fn on_connection(mut self, connection: quinn::Connection) -> Self {
        self.connection = Some(crate::lan::visit::Transport::Direct(connection));
        self
    }

    #[cfg(all(feature = "lan", feature = "local"))]
    pub(crate) fn proxied(
        ipc: crate::local_ipc::Connection,
        visit: crate::lan::visit::Visit,
        index: u64,
    ) -> Self {
        let (reader, writer) = ipc.split();
        Self {
            reader,
            writer,
            index: Some(index),
            connection: Some(crate::lan::visit::Transport::Local(visit)),
        }
    }

    #[cfg(all(feature = "lan", feature = "local"))]
    pub async fn relay(self, ipc: crate::local_ipc::Connection, open: Open) -> io::Result<()> {
        open.validate()?;
        let (local_read, local_write) = ipc.split();
        let (remote_read, mut remote_write) = self.split();
        timeout(WRITE_TIMEOUT, remote_write.send(&open)).await??;
        tokio::select! {
            result = local_read.relay(remote_write) => result,
            result = remote_read.relay(local_write) => result,
        }
    }

    #[cfg(feature = "lan")]
    pub fn index(&self) -> Option<u64> {
        self.index
    }

    /// The gateway must still check the admitted link, scope and membership.
    pub async fn accept(&mut self) -> io::Result<Open> {
        let open = timeout(WRITE_TIMEOUT, self.reader.recv::<Open>())
            .await??
            .ok_or_else(|| invalid("missing remote session request"))?;
        open.validate()?;
        Ok(open)
    }

    pub fn split(self) -> (Reader, Writer) {
        (self.reader, self.writer)
    }

    pub async fn attach(mut self, request: Open) -> io::Result<(SessionClient, Attachment)> {
        request.validate()?;
        timeout(WRITE_TIMEOUT, self.writer.send(&request)).await??;
        let expected = match &request {
            Open::Observe {
                conversation,
                cursor,
                ..
            } => Some((conversation.as_str(), cursor.as_ref())),
            Open::Create { .. } => None,
        };
        let (cursor, attachment, _) =
            timeout(ATTACH_TIMEOUT, preamble(&mut self.reader, expected)).await??;
        if attachment.seed_draft.is_some() {
            return Err(invalid("remote server sent a private draft"));
        }
        let result = subscribed(self.reader, self.writer, cursor, attachment);
        #[cfg(feature = "lan")]
        if let Some((connection, index)) = self.connection.zip(self.index) {
            let (mut client, attachment) = result;
            client.remote = Some((connection, request.workspace().to_owned(), index));
            return Ok((client, attachment));
        }
        Ok(result)
    }

    pub async fn resume(
        self,
        workspace: String,
        revision: u64,
        point: &ResumePoint,
    ) -> io::Result<(SessionClient, Attachment)> {
        let (client, attachment) = self
            .attach(Open::Observe {
                workspace,
                revision,
                conversation: point.conversation.clone(),
                cursor: point.cursor.clone(),
            })
            .await?;
        Ok(point.restore_binding(client, attachment))
    }
}
