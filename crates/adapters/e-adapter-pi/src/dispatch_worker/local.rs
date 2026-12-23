use std::{
    future::Future,
    sync::{Arc, Mutex},
};
use tokio::{
    sync::{oneshot, watch},
    task::JoinSet,
};

use super::*;

pub(super) struct Local {
    jobs: Mutex<Option<JoinSet<()>>>,
    closing: watch::Sender<bool>,
}

impl Local {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            jobs: Mutex::new(Some(JoinSet::new())),
            closing: watch::channel(false).0,
        })
    }

    fn submit(&self, submit: impl FnOnce(&mut JoinSet<()>)) -> Result<()> {
        let mut jobs = self.jobs.lock().map_err(|_| uncertain())?;
        let jobs = jobs.as_mut().ok_or_else(uncertain)?;
        while let Some(result) = jobs.try_join_next() {
            result.map_err(|_| uncertain())?;
        }
        if jobs.len() >= 32 {
            return Err(rejected("Pi local work capacity exceeded"));
        }
        submit(jobs);
        Ok(())
    }

    pub async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (tx, rx) = oneshot::channel();
        self.submit(|jobs| {
            jobs.spawn_blocking(move || {
                let _ = tx.send(work());
            });
        })?;
        rx.await.map_err(|_| uncertain())?
    }

    pub fn supervise<F: Future<Output = ()> + Send + 'static>(
        &self,
        build: impl FnOnce(watch::Receiver<bool>) -> F,
    ) -> Result<()> {
        let stop = self.closing.subscribe();
        self.submit(|jobs| {
            jobs.spawn(build(stop));
        })
    }

    pub async fn close(&self) -> Result<()> {
        let mut jobs = self
            .jobs
            .lock()
            .map_err(|_| uncertain())?
            .take()
            .ok_or_else(uncertain)?;
        self.closing.send_replace(true);
        let mut ok = true;
        while let Some(result) = jobs.join_next().await {
            ok &= result.is_ok();
        }
        if ok {
            Ok(())
        } else {
            Err(uncertain())
        }
    }
}
