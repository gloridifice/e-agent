//! A same-user owner keeps one visiting link alive, including during recovery.
//! Secondary connections can only use that owner's current, admitted transport.
use super::{closed_service, Service, WRITE_TIMEOUT};
use anyhow::{ensure, Context, Result};
use e_runtime::{
    lan::{
        admission::{self, Welcome},
        discovery,
        quinn::{Connection, ConnectionError},
        streams::{call, Listing, Reply, Request},
        visit::{Control, Dial, OpenStream, Status},
        Identity, IncompatibleAdmission,
    },
    local_ipc::{self, Writer},
};
use std::{
    collections::HashMap,
    net::SocketAddrV4,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::Semaphore,
    time::{interval, timeout, timeout_at, Instant, MissedTickBehavior},
};

mod streams;
use streams::{Active, Mounts};

pub(super) struct Outgoing {
    owners: Semaphore,
    links: Mutex<HashMap<String, Arc<Active>>>,
    bulk: Semaphore,
}

impl Default for Outgoing {
    fn default() -> Self {
        Self {
            owners: Semaphore::new(32),
            links: Mutex::default(),
            bulk: Semaphore::new(4),
        }
    }
}

struct Registration<'a> {
    registry: &'a Outgoing,
    handle: String,
    active: Arc<Active>,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.registry.links.lock().unwrap().remove(&self.handle);
        self.active
            .connection
            .close(1u32.into(), b"visitor retired");
    }
}

impl Service {
    pub(super) async fn visit_host(&self, mut ipc: local_ipc::Connection) -> Result<()> {
        let outgoing = &self.0.outgoing;
        let _slot = outgoing.owners.try_acquire()?;
        let attachment = self.0.lifecycle.reserve().ok_or_else(closed_service)?;
        attachment.confirm();
        let dial = timeout(WRITE_TIMEOUT, ipc.recv::<Dial>())
            .await??
            .context("missing dial")?;
        let (mut reader, mut writer) = ipc.split();
        let mut current: Option<Registration<'_>> = None;
        let mut stop = self.0.lifecycle.stop_signal();
        let status = tokio::select! {
            biased;
            _ = async { let _ = stop.wait_for(|stop| *stop).await; } => return Ok(()),
            _ = reader.recv::<Control>() => {
                if let Some(registration) = current.as_ref() {
                    outgoing.links.lock().unwrap().remove(&registration.handle);
                    registration.active.retire();
                    let link = &registration.active.connection;
                    let _ = timeout(Duration::from_secs(2), call(link, Request::Disconnect)).await;
                    link.close(0u32.into(), b"disconnect");
                }
                return Ok(());
            }
            result = async {
                let key = self.0.identity.get().await?;
                outgoing.drive(&key, dial, &mut writer, &mut current).await
            } => match result {
                Ok(()) => Status::Closed,
                Err(error) if error.is::<IncompatibleAdmission>() => Status::Incompatible,
                Err(_) => Status::Failed,
            },
        };
        drop(current);
        report(&mut writer, status).await
    }
}

async fn report(writer: &mut Writer, status: Status) -> Result<()> {
    timeout(WRITE_TIMEOUT, writer.send(&status)).await??;
    Ok(())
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

impl Outgoing {
    pub(super) async fn stream(&self, mut ipc: local_ipc::Connection) -> Result<()> {
        let request = timeout(WRITE_TIMEOUT, ipc.recv::<OpenStream>())
            .await??
            .context("missing visitor stream")?;
        let active = self
            .links
            .lock()
            .unwrap()
            .get(&request.handle)
            .cloned()
            .context("retired link")?;
        active.serve(ipc, request.operation, &self.bulk).await
    }

    async fn drive<'a>(
        &'a self,
        key: &Identity,
        dial: Dial,
        writer: &mut Writer,
        current: &mut Option<Registration<'a>>,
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
        let mounts = Mounts::default();
        let mut recovery: Option<RetryWindow> = None;
        loop {
            // Admission rotates the credential before the directory can fail.
            let available = match &recovery {
                Some(window) => timeout_at(window.deadline, directory(&connection)).await?,
                None => directory(&connection).await,
            };
            if let Ok(available) = available {
                let handle = crate::storage::ConversationId::random()?
                    .as_str()
                    .to_owned();
                mounts.reconcile(&available);
                let active = Arc::new(Active::new(connection.clone(), mounts.clone()));
                self.links
                    .lock()
                    .unwrap()
                    .insert(handle.clone(), active.clone());
                *current = Some(Registration {
                    registry: self,
                    handle: handle.clone(),
                    active,
                });
                report(
                    writer,
                    Status::Connected {
                        handle,
                        peer: welcome.peer.clone(),
                        remembered: welcome.remembered,
                        available,
                    },
                )
                .await?;
                recovery = None;
                tokio::select! {
                    _ = connection.closed() => (),
                    _ = heartbeat(&connection) => (),
                    result = refresh(&connection, &mounts, writer) => result?,
                }
            }
            let terminated = matches!(connection.close_reason(), Some(ConnectionError::ApplicationClosed(reason)) if reason.error_code == 0u32.into());
            current.take();
            connection.close(1u32.into(), b"link unavailable");
            if terminated {
                return Ok(());
            }
            let window = recovery.get_or_insert_with(|| RetryWindow::new(Instant::now()));
            loop {
                report(writer, Status::Recovering).await?;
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

async fn refresh(connection: &Connection, mounts: &Mounts, writer: &mut Writer) -> Result<()> {
    loop {
        tokio::time::sleep(Duration::from_secs(10)).await;
        let Ok(rows) = directory(connection).await else {
            return Ok(());
        };
        mounts.reconcile(&rows);
        report(writer, Status::Directory(rows)).await?;
    }
}

async fn heartbeat(connection: &Connection) {
    let mut timer = interval(Duration::from_secs(3));
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut missed = 0;
    loop {
        timer.tick().await;
        match timeout(Duration::from_secs(3), call(connection, Request::Ping)).await {
            Ok(Ok(Reply::Ok)) => missed = 0,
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
