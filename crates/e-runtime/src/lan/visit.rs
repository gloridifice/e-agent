//! Outbound visitor lifecycle and same-user proxy protocol.
mod driver;
use super::{
    quinn,
    streams::{Listing, Reply, Request, TransferRequest},
};
use crate::{
    local_ipc::{Connection, Endpoint},
    remote::Peer,
    session_client::remote::SessionStream,
    shared_session::ClientMessage,
};
use anyhow::{Context, Result};
pub use driver::{Access, Driver, Publisher};
use serde::{Deserialize, Serialize};
use std::{net::SocketAddrV4, sync::Arc, time::Duration};
use tokio::time::timeout;
use zeroize::Zeroize;

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct Password(pub String);
impl Drop for Password {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Dial {
    Pair {
        address: SocketAddrV4,
        name: String,
        secret: Password,
        remember: bool,
    },
    Return {
        address: SocketAddrV4,
        pin: String,
    },
}

pub type Status = Update<String>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Update<H> {
    Connected {
        handle: H,
        peer: Peer,
        remembered: bool,
        available: Vec<Listing>,
    },
    Directory(Vec<Listing>),
    Recovering,
    Closed,
    Failed,
    Incompatible,
}

impl<H> Update<H> {
    pub fn terminal(result: Result<()>) -> Self {
        match result {
            Ok(()) => Self::Closed,
            Err(error) if error.is::<super::IncompatibleAdmission>() => Self::Incompatible,
            Err(_) => Self::Failed,
        }
    }

    pub fn map<T>(self, convert: impl FnOnce(H) -> Result<T>) -> Result<Update<T>> {
        Ok(match self {
            Self::Connected {
                handle,
                peer,
                remembered,
                available,
            } => Update::Connected {
                handle: convert(handle)?,
                peer,
                remembered,
                available,
            },
            Self::Directory(rows) => Update::Directory(rows),
            Self::Recovering => Update::Recovering,
            Self::Closed => Update::Closed,
            Self::Failed => Update::Failed,
            Self::Incompatible => Update::Incompatible,
        })
    }
}

#[derive(Serialize, Deserialize)]
pub enum Control {
    Disconnect,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenStream {
    pub handle: String,
    pub operation: Operation,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Operation {
    Call(Request),
    Session,
    Content(TransferRequest),
}

#[derive(Clone)]
pub struct Visit {
    endpoint: Arc<Endpoint>,
    handle: String,
}

impl Visit {
    pub fn new(endpoint: Arc<Endpoint>, handle: String) -> Self {
        Self { endpoint, handle }
    }

    pub(super) async fn open(&self, operation: Operation) -> Result<Connection> {
        // Concurrent streams can race the next Windows pipe instance. Retry only
        // before writing a request; never launch a new service for an old handle.
        let mut ipc = timeout(Duration::from_secs(3), async {
            loop {
                match self.endpoint.connect().await {
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    result => break result,
                }
            }
        })
        .await??;
        ipc.send(&ClientMessage::VisitStream).await?;
        ipc.send(&OpenStream {
            handle: self.handle.clone(),
            operation,
        })
        .await?;
        Ok(ipc)
    }

    pub async fn call(&self, request: Request) -> Result<Reply> {
        timeout(Duration::from_secs(12), async {
            let mut ipc = self.open(Operation::Call(request)).await?;
            ipc.recv().await?.context("visitor stream closed")
        })
        .await?
    }

    pub async fn session(&self) -> Result<SessionStream> {
        timeout(Duration::from_secs(12), async {
            let mut ipc = self.open(Operation::Session).await?;
            let index = ipc.recv().await?.context("visitor session closed")?;
            Ok(SessionStream::proxied(ipc, self.clone(), index))
        })
        .await?
    }
}

#[derive(Clone)]
pub enum Transport {
    Direct(quinn::Connection),
    Local(Visit),
}

impl Transport {
    pub(crate) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Direct(a), Self::Direct(b)) => a.stable_id() == b.stable_id(),
            (Self::Local(a), Self::Local(b)) => {
                Arc::ptr_eq(&a.endpoint, &b.endpoint) && a.handle == b.handle
            }
            _ => false,
        }
    }
}

impl From<&quinn::Connection> for Transport {
    fn from(value: &quinn::Connection) -> Self {
        Self::Direct(value.clone())
    }
}
impl From<&Visit> for Transport {
    fn from(value: &Visit) -> Self {
        Self::Local(value.clone())
    }
}
