//! One owner per dial. Continuation credentials stay inside the driver.
use super::{Dial, Update};
use crate::lan::{
    admission::{self, Welcome},
    discovery,
    quinn::{Connection, ConnectionError},
    streams::{self, call, Listing, Reply, Request},
    Identity, IncompatibleAdmission,
};
use anyhow::{ensure, Context, Result};
use std::{net::SocketAddrV4, time::Duration};
use tokio::time::{interval, timeout, timeout_at, Instant, MissedTickBehavior};

/// Scoped to one admitted transport, never rebound on recovery.
#[derive(Clone)]
pub struct Access(pub(super) Connection);

impl Access {
    pub async fn closed(&self) {
        self.0.closed().await;
    }

    pub async fn call(&self, request: Request) -> Result<Reply> {
        let membership = matches!(request, Request::Mount { .. } | Request::Unmount { .. });
        ensure!(
            !matches!(
                request,
                Request::Ping | Request::Disconnect | Request::Directory
            ),
            "not a workspace request"
        );
        call(&self.0, request).await.inspect_err(|_| {
            if membership {
                self.0.close(1u32.into(), b"membership uncertain");
            }
        })
    }

    pub async fn session(&self) -> Result<crate::session_client::remote::SessionStream> {
        streams::session(&self.0).await
    }

    #[cfg(feature = "local")]
    pub async fn relay_content(
        &self,
        ipc: crate::local_ipc::Connection,
        request: streams::TransferRequest,
    ) -> Result<()> {
        streams::relay_content(&self.0, ipc, request).await
    }
}

pub trait Publisher: Send {
    fn publish(
        &mut self,
        update: Update<Access>,
    ) -> impl std::future::Future<Output = Result<()>> + Send;
}

#[derive(Default)]
pub struct Driver {
    current: Option<Connection>,
}

impl Drop for Driver {
    fn drop(&mut self) {
        if let Some(link) = self.current.take() {
            link.close(1u32.into(), b"visitor retired");
        }
    }
}

async fn pinned(
    key: &Identity,
    address: SocketAddrV4,
    pin: &str,
    token: Option<String>,
) -> Result<(Connection, Welcome)> {
    ensure!(key.fingerprint() != pin, "cannot connect to self");
    let connection = key.connect(address.into(), pin).await?;
    let welcome = admission::join(&connection, discovery::local_name(), token).await?;
    Ok((connection, welcome))
}

impl Driver {
    pub async fn disconnect(&mut self) {
        if let Some(link) = self.current.as_ref() {
            let _ = timeout(Duration::from_secs(2), call(link, Request::Disconnect)).await;
            link.close(0u32.into(), b"disconnect");
            self.current = None;
        }
    }

    /// Keep polling for the lifetime of the owner. Cancel only to disconnect or drop.
    pub async fn run(
        &mut self,
        key: &Identity,
        dial: Dial,
        owner: &mut impl Publisher,
    ) -> Result<()> {
        let (address, (mut connection, mut welcome)) = match dial {
            Dial::Pair {
                address,
                name,
                mut secret,
                remember,
            } => (
                address,
                admission::pair(
                    key,
                    address.into(),
                    name,
                    std::mem::take(&mut secret.0),
                    remember,
                )
                .await?,
            ),
            Dial::Return { address, pin } => (address, pinned(key, address, &pin, None).await?),
        };
        let mut recovery: Option<RetryWindow> = None;
        loop {
            // Admission rotates the credential before the directory can fail.
            let available = match &recovery {
                Some(window) => timeout_at(window.deadline, directory(&connection)).await?,
                None => directory(&connection).await,
            };
            if let Ok(available) = available {
                self.current = Some(connection.clone());
                owner
                    .publish(Update::Connected {
                        handle: Access(connection.clone()),
                        peer: welcome.peer.clone(),
                        remembered: welcome.remembered,
                        available,
                    })
                    .await?;
                recovery = None;
                let changed = tokio::sync::Notify::new();
                tokio::select! {
                    _ = connection.closed() => (),
                    _ = heartbeat(&connection, &changed) => (),
                    result = refresh(&connection, owner, &changed) => result?,
                }
            }
            let terminated = matches!(connection.close_reason(), Some(ConnectionError::ApplicationClosed(reason)) if reason.error_code == 0u32.into());
            self.current.take();
            connection.close(1u32.into(), b"link unavailable");
            if terminated {
                return Ok(());
            }
            let window = recovery.get_or_insert_with(|| RetryWindow::new(Instant::now()));
            loop {
                owner.publish(Update::Recovering).await?;
                let next = window
                    .next_attempt(Instant::now())
                    .context("recovery expired")?;
                tokio::time::sleep_until(next).await;
                let attempt = pinned(
                    key,
                    address,
                    &welcome.peer.fingerprint,
                    Some(welcome.resume.clone()),
                );
                match timeout_at(window.deadline, attempt).await? {
                    Ok(joined) => {
                        (connection, welcome) = joined;
                        break;
                    }
                    Err(error) if error.is::<IncompatibleAdmission>() => return Err(error),
                    Err(_) => (),
                }
            }
        }
    }
}

async fn directory(connection: &Connection) -> Result<Vec<Listing>> {
    let Reply::Directory(rows) = call(connection, Request::Directory).await? else {
        anyhow::bail!("directory unavailable")
    };
    Ok(rows)
}

async fn refresh(
    connection: &Connection,
    owner: &mut impl Publisher,
    changed: &tokio::sync::Notify,
) -> Result<()> {
    loop {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(10)) => (),
            _ = changed.notified() => (),
        }
        let Ok(rows) = directory(connection).await else {
            return Ok(());
        };
        owner.publish(Update::Directory(rows)).await?;
    }
}

async fn heartbeat(connection: &Connection, changed: &tokio::sync::Notify) {
    let mut timer = interval(Duration::from_secs(3));
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut missed = 0;
    loop {
        timer.tick().await;
        match timeout(Duration::from_secs(3), call(connection, Request::Ping)).await {
            Ok(Ok(Reply::Ok)) => missed = 0,
            Ok(Ok(Reply::CatalogChanged)) => {
                missed = 0;
                changed.notify_one();
            }
            _ => missed += 1,
        }
        if missed >= 3 {
            return;
        }
    }
}

struct RetryWindow {
    deadline: Instant,
    delay: Duration,
}

impl RetryWindow {
    fn new(lost: Instant) -> Self {
        Self {
            deadline: lost + Duration::from_secs(30),
            delay: Duration::from_secs(1),
        }
    }

    fn next_attempt(&mut self, now: Instant) -> Option<Instant> {
        let next = now.checked_add(self.delay)?;
        self.delay = (self.delay * 2).min(Duration::from_secs(8));
        (next < self.deadline).then_some(next)
    }
}

#[cfg(test)]
#[test]
fn retries_back_off_but_never_restart_the_recovery_deadline() {
    let loss = Instant::now();
    let mut retry = RetryWindow::new(loss);
    let mut now = loss;
    for second in [1, 3, 7, 15, 23] {
        now = retry.next_attempt(now).unwrap();
        assert_eq!(now.duration_since(loss), Duration::from_secs(second));
    }
    assert!(retry.next_attempt(now).is_none());
    let mut stalled = RetryWindow::new(loss);
    assert!(stalled
        .next_attempt(loss + Duration::from_secs(29))
        .is_none());
}
