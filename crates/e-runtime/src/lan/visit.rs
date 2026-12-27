//! Outbound visitor lifecycle and same-user proxy protocol.
mod driver;
use super::{
    quinn,
    streams::{Listing, Reply, Request, TransferRequest},
};
#[cfg(feature = "local")]
use crate::{
    local_ipc::{Connection, Endpoint},
    shared_session::ClientMessage,
};
use crate::{remote::Peer, session_client::remote::SessionStream};
#[cfg(feature = "local")]
use anyhow::Context;
use anyhow::Result;
pub use driver::{Access, Driver, Publisher};
use serde::{Deserialize, Serialize};
use std::net::SocketAddrV4;
#[cfg(feature = "local")]
use std::{sync::Arc, time::Duration};
#[cfg(feature = "local")]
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
    Activity(Vec<crate::session_activity::Mount>),
    Session,
    Content(TransferRequest),
}

#[cfg(feature = "local")]
#[derive(Clone)]
pub struct Visit {
    endpoint: Arc<Endpoint>,
    handle: String,
}

#[cfg(feature = "local")]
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
    #[cfg(feature = "local")]
    Local(Visit),
}

impl Transport {
    pub async fn call(&self, request: Request) -> Result<Reply> {
        match self {
            Self::Direct(link) => {
                Access {
                    connection: link.clone(),
                    replaced: false,
                }
                .call(request)
                .await
            }
            #[cfg(feature = "local")]
            Self::Local(visit) => visit.call(request).await,
        }
    }

    pub async fn session(&self) -> Result<SessionStream> {
        match self {
            Self::Direct(link) => super::streams::session(link).await,
            #[cfg(feature = "local")]
            Self::Local(visit) => visit.session().await,
        }
    }

    pub async fn download(
        &self,
        session: u64,
        occurrence: crate::remote_resources::Occurrence,
        kind: crate::remote_resources::ResourceKind,
    ) -> Result<(crate::remote_resources::Resource, Vec<u8>)> {
        match self {
            Self::Direct(link) => super::streams::download(link, session, occurrence, kind).await,
            #[cfg(feature = "local")]
            Self::Local(visit) => visit.download(session, occurrence, kind).await,
        }
    }

    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Direct(a), Self::Direct(b)) => a.stable_id() == b.stable_id(),
            #[cfg(feature = "local")]
            (Self::Local(a), Self::Local(b)) => {
                Arc::ptr_eq(&a.endpoint, &b.endpoint) && a.handle == b.handle
            }
            #[cfg(feature = "local")]
            _ => false,
        }
    }
}

impl From<Access> for Transport {
    fn from(access: Access) -> Self {
        Self::Direct(access.connection)
    }
}

impl From<&quinn::Connection> for Transport {
    fn from(value: &quinn::Connection) -> Self {
        Self::Direct(value.clone())
    }
}
#[cfg(feature = "local")]
impl From<&Visit> for Transport {
    fn from(value: &Visit) -> Self {
        Self::Local(value.clone())
    }
}
