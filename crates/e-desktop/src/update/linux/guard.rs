use anyhow::{Context as _, Result};
use std::{
    fs::File,
    sync::{Arc, OnceLock},
};

pub(super) struct Reservation {
    guard: Arc<ImageGuard>,
    parent: Option<File>,
}

impl Reservation {
    pub(super) fn commit(mut self) -> (File, Arc<ImageGuard>) {
        (self.parent.take().unwrap(), self.guard.clone())
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(parent) = self.parent.take()
            && let Err(error) = self.guard.restore(parent, true)
        {
            eprintln!("Desktop update cancelled: {error:#}");
        }
    }
}

pub(super) struct ImageGuard {
    image: File,
    failed_restore: OnceLock<File>,
}

impl ImageGuard {
    pub(super) fn shared(image: File) -> Result<Self> {
        image
            .try_lock_shared()
            .context("AppImage update in progress")?;
        Ok(Self {
            image,
            failed_restore: OnceLock::new(),
        })
    }

    pub(super) fn reserve(self: &Arc<Self>, parent: File) -> Result<Reservation> {
        // flock conversions can lose the shared lock even on failure. Serialize
        // all updaters until we own the image exclusively or have restored it.
        parent.try_lock().context("Another update is in progress")?;
        if let Err(error) = self.image.unlock() {
            let _ = self.failed_restore.set(parent);
            return Err(error).context("Could not release the shared AppImage lock");
        }
        if let Err(error) = self.image.try_lock() {
            self.restore(parent, false)?;
            return Err(error).context("Another Desktop is using this AppImage");
        }
        Ok(Reservation {
            guard: self.clone(),
            parent: Some(parent),
        })
    }

    fn restore(&self, parent: File, exclusive: bool) -> Result<()> {
        let result = (|| -> Result<()> {
            if exclusive {
                self.release()?;
            }
            self.image.try_lock_shared()?;
            Ok(())
        })();
        if let Err(error) = result {
            // Fail closed: never let another updater mistake us for an idle image.
            let _ = self.failed_restore.set(parent);
            return Err(error).context("Could not restore the running AppImage lock");
        }
        Ok(())
    }

    pub(super) fn release(&self) -> std::io::Result<()> {
        self.image.unlock()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn competing_desktops_stay_protected_until_a_single_owner_hands_off() -> Result<()> {
        let root = tempfile::tempdir()?;
        let image = root.path().join("outer image");
        let gate = root.path().join("gate");
        File::create(&image)?;
        File::create(&gate)?;
        let launch = || ImageGuard::shared(File::open(&image)?).map(Arc::new);
        let a = launch()?;
        let b = launch()?;
        assert!(a.reserve(File::open(&gate)?).is_err());
        assert!(b.reserve(File::open(&gate)?).is_err());
        drop(b);
        assert!(File::open(&image)?.try_lock().is_err());
        drop(a.reserve(File::open(&gate)?)?);
        drop(launch()?);
        assert!(File::open(&image)?.try_lock().is_err());
        let held = a.reserve(File::open(&gate)?)?;
        assert!(launch().is_err());
        assert!(File::open(&gate)?.try_lock().is_err());
        let (gate, guard) = held.commit();
        assert!(launch().is_err());
        guard.release()?;
        drop(gate);
        let _restarted = launch()?;
        Ok(())
    }
}
