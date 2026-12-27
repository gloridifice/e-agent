//! Compose once. Never switch a failed service visit to a direct dial.
use anyhow::{Context, Result};
use e_runtime::lan::visit::{Dial, Transport, Update};
use std::time::Duration;
use tokio::time::timeout;

#[cfg(feature = "direct")]
use e_runtime::lan::{
    visit::{Access, Driver, Publisher},
    Identity,
};
#[cfg(feature = "lan")]
use e_runtime::{
    lan::visit::{self, Control, Visit},
    local_ipc,
    shared_session::ClientMessage,
};
#[cfg(feature = "direct")]
use tokio::sync::{mpsc, oneshot};

pub(super) struct Connection {
    pub transport: Transport,
    pub replaced_link: bool,
}

pub(super) type Status = Update<Connection>;

#[derive(Clone)]
pub(super) enum Provider {
    #[cfg(feature = "lan")]
    Proxy(crate::LocalHost),
    #[cfg(feature = "direct")]
    Direct(Identity),
}

pub(super) enum Reader {
    #[cfg(feature = "lan")]
    Proxy(local_ipc::Reader, std::sync::Arc<local_ipc::Endpoint>),
    #[cfg(feature = "direct")]
    Direct(mpsc::Receiver<Update<Access>>),
}

pub(super) enum Owner {
    #[cfg(feature = "lan")]
    Proxy(local_ipc::Writer),
    #[cfg(feature = "direct")]
    Direct(oneshot::Sender<()>, tokio::task::JoinHandle<()>),
}

impl Provider {
    pub(super) async fn open(
        self,
        dial: Dial,
        _retry: std::sync::Arc<tokio::sync::Notify>,
    ) -> Result<(Reader, Owner)> {
        match self {
            #[cfg(feature = "lan")]
            Self::Proxy(local) => {
                let endpoint = local.endpoint();
                let mut ipc = endpoint.connect_or_launch().await?;
                timeout(Duration::from_secs(5), ipc.send(&ClientMessage::VisitHost)).await??;
                timeout(Duration::from_secs(5), ipc.send(&dial)).await??;
                let (reader, writer) = ipc.split();
                Ok((Reader::Proxy(reader, endpoint), Owner::Proxy(writer)))
            }
            #[cfg(feature = "direct")]
            Self::Direct(key) => {
                let (tx, rx) = mpsc::channel(8);
                let (stop, stopped) = oneshot::channel();
                let task = tokio::spawn(async move {
                    let mut driver = Driver::direct(_retry);
                    let mut sink = Sink(tx);
                    tokio::select! {
                        biased;
                        _ = stopped => driver.disconnect().await,
                        result = driver.run(&key, dial, &mut sink) => {
                            drop(driver);
                            let _ = sink.publish(Update::terminal(result)).await;
                        }
                    }
                });
                Ok((Reader::Direct(rx), Owner::Direct(stop, task)))
            }
        }
    }
}

#[cfg(feature = "direct")]
struct Sink(mpsc::Sender<Update<Access>>);

#[cfg(feature = "direct")]
impl Publisher for Sink {
    async fn publish(&mut self, update: Update<Access>) -> Result<()> {
        timeout(Duration::from_secs(5), self.0.send(update))
            .await?
            .map_err(|_| anyhow::anyhow!("visitor owner closed"))
    }
}

impl Reader {
    pub(super) async fn next(&mut self) -> Result<Status> {
        match self {
            #[cfg(feature = "lan")]
            Self::Proxy(reader, endpoint) => reader
                .recv::<visit::Status>()
                .await?
                .context("visitor service closed")?
                .map(|handle| {
                    Ok(Connection {
                        transport: Transport::Local(Visit::new(endpoint.clone(), handle)),
                        replaced_link: false,
                    })
                }),
            #[cfg(feature = "direct")]
            Self::Direct(reader) => reader
                .recv()
                .await
                .context("visitor closed")?
                .map(|access| {
                    Ok(Connection {
                        replaced_link: access.replaced_link(),
                        transport: access.into(),
                    })
                }),
        }
    }
}

impl Owner {
    pub(super) async fn disconnect(self) {
        match self {
            #[cfg(feature = "lan")]
            Self::Proxy(mut writer) => {
                let _ = timeout(Duration::from_secs(2), writer.send(&Control::Disconnect)).await;
            }
            #[cfg(feature = "direct")]
            Self::Direct(stop, task) => {
                let _ = stop.send(());
                let _ = task.await;
            }
        }
    }
}
