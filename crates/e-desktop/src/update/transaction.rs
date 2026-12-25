use super::{
    files,
    manifest::{Artifact, Manifest},
};
use anyhow::{Context as _, Result, ensure};
use std::{
    fs, io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

pub(super) const NEXT: &str = "next";
pub(super) const BACKUP: &str = "backup";

pub(super) struct Transaction<'a> {
    pub(super) stage: &'a Path,
    pub(super) install: &'a Path,
    pub(super) old: &'a Manifest,
    pub(super) new: &'a Manifest,
}

pub(super) struct InstallError {
    pub(super) error: anyhow::Error,
    pub(super) can_restart: bool,
}

impl From<anyhow::Error> for InstallError {
    fn from(error: anyhow::Error) -> Self {
        Self {
            error,
            can_restart: true,
        }
    }
}

impl Transaction<'_> {
    fn precheck(&self, names: &[String]) -> Result<Vec<bool>> {
        match fs::symlink_metadata(self.install.join("licenses")) {
            Ok(_) => files::fixed_directory(&self.install.join("licenses"))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        names
            .iter()
            .map(|name| {
                let exists = files::precheck(&self.install.join(name))?;
                ensure!(
                    exists || self.old.binary(name).is_none(),
                    "Installed binary is missing: {name}"
                );
                Ok(exists)
            })
            .collect()
    }

    pub(super) fn apply(&self, names: &[String]) -> Result<(), InstallError> {
        let present = self.precheck(names)?;
        let next = self.stage.join(NEXT);
        let backup = self.stage.join(BACKUP);
        files::fixed_directory(&next.join("licenses"))?;
        for name in names {
            let path = next.join(name);
            if let Some(binary) = self.new.binary(name) {
                binary.check(&path)?;
            } else {
                files::open_regular(&path)?;
            }
        }
        fs::create_dir(&backup).context("Cannot create update backup directory")?;
        fs::create_dir(backup.join("licenses"))
            .context("Cannot create license backup directory")?;
        for name in names
            .iter()
            .zip(present)
            .filter_map(|(name, present)| present.then_some(name))
        {
            copy(
                &self.install.join(name),
                &backup.join(name),
                self.old.binary(name),
            )?;
        }
        if !self
            .install
            .join("licenses")
            .try_exists()
            .context("Cannot inspect installed licenses")?
        {
            fs::create_dir(self.install.join("licenses"))
                .context("Cannot create installed license directory")?;
        }
        for (i, name) in names.iter().enumerate() {
            if let Err(error) = files::replace(&next.join(name), &self.install.join(name)) {
                return match self.rollback(&names[..i]) {
                    Ok(()) => Err(error.into()),
                    Err(rollback) => Err(InstallError {
                        error: error.context(format!(
                            "Rollback could not finish: {rollback:#}. Backups retained in {}",
                            backup.display()
                        )),
                        can_restart: false,
                    }),
                };
            }
        }
        Ok(())
    }

    pub(super) fn rollback(&self, names: &[String]) -> Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match self.precheck(names) {
                Ok(_) => break,
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
                Err(error) => return Err(error),
            }
        }
        let backup = self.stage.join(BACKUP);
        files::fixed_directory(&backup.join("licenses"))?;
        let restore = self.stage.join("restore");
        fs::create_dir(&restore)?;
        fs::create_dir(restore.join("licenses"))?;
        let mut present = Vec::with_capacity(names.len());
        for name in names {
            if let Some(binary) = self.new.binary(name) {
                binary.check(&self.install.join(name))?;
            }
            let path = backup.join(name);
            let exists = self.old.binary(name).is_some() || path.try_exists()?;
            if exists {
                copy(&path, &restore.join(name), self.old.binary(name))?;
            }
            present.push(exists);
        }
        for (name, exists) in names.iter().zip(present).rev() {
            let dst = self.install.join(name);
            if exists {
                files::replace(&restore.join(name), &dst)?;
            } else {
                fs::remove_file(dst)?;
            }
        }
        let _ = fs::remove_dir_all(restore);
        Ok(())
    }
}

pub(super) fn copy(from: &Path, to: &Path, expected: Option<&Artifact>) -> Result<()> {
    let mut input = files::open_regular(from)?;
    let mut output =
        files::new_file(to).with_context(|| format!("Cannot stage {}", to.display()))?;
    if let Some(expected) = expected {
        expected.transfer(input, &mut output, |_| {})?;
    } else {
        io::copy(&mut input, &mut output)?;
    }
    output.sync_all()?;
    Ok(())
}
