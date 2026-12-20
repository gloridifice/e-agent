//! One lazy, cancellation-safe load per service, shared by both LAN directions.
use anyhow::{anyhow, Result};
use e_runtime::lan::Identity;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;

trait IdentityStore: Send + Sync + 'static {
    fn load_or_create(&self) -> Result<Identity>;
}

struct PlatformStore(PathBuf);

impl IdentityStore for PlatformStore {
    fn load_or_create(&self) -> Result<Identity> {
        Identity::load_or_create(&self.0)
    }
}

type Load = watch::Receiver<Option<Result<Identity, ()>>>;

pub(super) struct Provider {
    store: Arc<dyn IdentityStore>,
    current: Mutex<Option<Load>>,
}

impl Provider {
    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            store: Arc::new(PlatformStore(root)),
            current: Mutex::default(),
        }
    }

    fn subscribe(&self) -> Load {
        let mut current = self.current.lock().unwrap();
        if let Some(load) = current.as_ref() {
            match &*load.borrow() {
                Some(Ok(_)) => return load.clone(),
                None if load.has_changed().is_ok() => return load.clone(),
                _ => (),
            }
        }
        let (tx, rx) = watch::channel(None);
        *current = Some(rx.clone());
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            tx.send_replace(Some(store.load_or_create().map_err(|_| ())));
        });
        rx
    }

    pub(super) async fn get(&self) -> Result<Identity> {
        let mut load = self.subscribe();
        let value = load.wait_for(Option::is_some).await?.clone();
        value
            .unwrap()
            .map_err(|_| anyhow!("LAN device identity unavailable"))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingStore(PathBuf, AtomicUsize);
    impl IdentityStore for CountingStore {
        fn load_or_create(&self) -> Result<Identity> {
            if self.1.fetch_add(1, Ordering::SeqCst) == 0 {
                anyhow::bail!("denied")
            }
            Identity::load_or_create(&self.0)
        }
    }

    #[tokio::test]
    async fn retries_denial_and_shares_one_success_even_if_first_waiter_leaves() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = Arc::new(CountingStore(root.path().into(), AtomicUsize::new(0)));
        let provider = Provider {
            store: store.clone(),
            current: Mutex::default(),
        };
        assert_eq!(store.1.load(Ordering::SeqCst), 0);
        assert!(provider.get().await.is_err());
        drop(provider.subscribe());
        let (inbound, outbound) = tokio::try_join!(provider.get(), provider.get())?;
        assert_eq!(inbound.fingerprint(), outbound.fingerprint());
        assert_eq!(provider.get().await?.fingerprint(), inbound.fingerprint());
        assert_eq!(store.1.load(Ordering::SeqCst), 2);
        Ok(())
    }
}
