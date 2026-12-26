//! A same-user owner keeps one visiting link alive, including during recovery.
//! Secondary connections can only use that owner's current, admitted transport.
use super::{closed_service, Service, WRITE_TIMEOUT};
use anyhow::{Context, Result};
use e_runtime::{
    lan::visit::{Access, Control, Dial, Driver, OpenStream, Publisher, Status, Update},
    local_ipc::{self, Writer},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::{sync::Semaphore, time::timeout};

mod streams;
use streams::{Active, Mounts};

const OWNERS: usize = 32;
pub(super) const ACTIVITY_READERS: usize =
    OWNERS * e_runtime::lan::streams::activity::READERS as usize;

pub(super) struct Outgoing {
    owners: Semaphore,
    links: Mutex<HashMap<String, Arc<Active>>>,
    bulk: Semaphore,
}

impl Default for Outgoing {
    fn default() -> Self {
        Self {
            owners: Semaphore::new(OWNERS),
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
        self.active.retire();
    }
}

struct Owner<'a> {
    registry: &'a Outgoing,
    mounts: Mounts,
    current: Option<Registration<'a>>,
    writer: Writer,
}

impl Publisher for Owner<'_> {
    async fn publish(&mut self, update: Update<Access>) -> Result<()> {
        match &update {
            Update::Connected { available, .. } | Update::Directory(available) => {
                self.mounts.reconcile(available)
            }
            Update::Recovering => {
                self.current.take();
            }
            _ => (),
        }
        let status = update.map(|access| {
            let registration = self.registry.register(access, self.mounts.clone())?;
            let handle = registration.handle.clone();
            self.current = Some(registration);
            Ok(handle)
        })?;
        report(&mut self.writer, status).await
    }
}

impl Service {
    pub(super) async fn visit_host(&self, mut ipc: local_ipc::Connection) -> Result<()> {
        let outgoing = &self.0.outgoing;
        let _slot = outgoing.owners.try_acquire()?;
        let attachment = self
            .0
            .lifecycle
            .reserve(ipc.peer_pid())
            .ok_or_else(closed_service)?;
        attachment.confirm();
        let dial = timeout(WRITE_TIMEOUT, ipc.recv::<Dial>())
            .await??
            .context("missing dial")?;
        let (mut reader, writer) = ipc.split();
        let mut owner = Owner {
            registry: outgoing,
            mounts: Mounts::default(),
            current: None,
            writer,
        };
        let mut stop = self.0.lifecycle.stop_signal();
        let mut driver = Driver::default();
        let status = tokio::select! {
            biased;
            _ = async { let _ = stop.wait_for(|stop| *stop).await; } => return Ok(()),
            _ = reader.recv::<Control>() => {
                drop(owner);
                driver.disconnect().await;
                return Ok(());
            }
            result = async {
                let key = self.0.identity.get().await?;
                driver.run(&key, dial, &mut owner).await
            } => Status::terminal(result),
        };
        drop(driver);
        owner.current.take();
        report(&mut owner.writer, status).await
    }
}

async fn report(writer: &mut Writer, status: Status) -> Result<()> {
    timeout(WRITE_TIMEOUT, writer.send(&status)).await??;
    Ok(())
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

    fn register(&self, access: Access, mounts: Mounts) -> Result<Registration<'_>> {
        let handle = crate::storage::ConversationId::random()?
            .as_str()
            .to_owned();
        let active = Arc::new(Active::new(access, mounts));
        self.links
            .lock()
            .unwrap()
            .insert(handle.clone(), active.clone());
        Ok(Registration {
            registry: self,
            handle,
            active,
        })
    }
}
