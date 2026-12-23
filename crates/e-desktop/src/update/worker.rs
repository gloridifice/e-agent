use super::{
    Offer, Plan, RESTART_ARG, RestartMode, WORKER_ARG, files,
    manifest::{DESKTOP, METADATA_LIMIT, Manifest, Signed},
    running_tag, trust,
};
use anyhow::{Context as _, Result, ensure};
use std::{
    ffi::OsString,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

const IMAGE: &str = "desktop.next";
const BACKUP: &str = "desktop.previous";
const WORKER: &str = "update-worker.exe";
const CRT: &str = "vcruntime140.dll";
pub(super) const READY: &str = "desktop.ready";
pub(super) const SKIP_OPEN_TABS: &str = "skip-open-tabs";
pub(super) const OUTCOME: &str = "outcome.txt";
const SUCCESS: &str = "Desktop started after update";

pub(super) enum Progress {
    Transfer(u8),
    Verify,
}

pub(super) struct Prepared {
    dir: tempfile::TempDir,
    pub(super) tag: String,
}

pub(super) enum PrepareError {
    Transfer(anyhow::Error),
    Unavailable(anyhow::Error),
}

impl From<anyhow::Error> for PrepareError {
    fn from(error: anyhow::Error) -> Self {
        Self::Unavailable(error)
    }
}

impl Prepared {
    pub(super) fn prepare(
        plan: &Plan,
        offer: &Offer,
        mut progress: impl FnMut(Progress),
    ) -> Result<Self, PrepareError> {
        let old = plan.trust.verify(&offer.old)?;
        let new = plan.trust.verify(&offer.new)?;
        new.check_upgrade(&old, &plan.tag)?;
        old.check_installed(&plan.install)?;
        let dir = tempfile::Builder::new()
            .prefix(files::STAGE_PREFIX)
            .rand_bytes(12)
            .tempdir_in(&plan.install)
            .context("Cannot stage the update in this installation")?;
        files::fixed_directory(dir.path())?;
        let (name, asset) = new.archive()?;
        let path = dir.path().join("client.zip");
        let mut zip = files::new_file(&path).map_err(PrepareError::Transfer)?;
        let source = plan
            .source
            .archive(&new.tag, &name)
            .map_err(PrepareError::Transfer)?;
        let mut last = 0;
        asset
            .transfer(source, &mut zip, |done| {
                let percent = (done * 100 / asset.size) as u8;
                if percent != last {
                    progress(Progress::Transfer(percent));
                    last = percent;
                }
            })
            .map_err(|error| {
                if error.is::<io::Error>() {
                    PrepareError::Transfer(error)
                } else {
                    PrepareError::Unavailable(error)
                }
            })?;
        zip.sync_all()
            .map_err(|error| PrepareError::Transfer(error.into()))?;
        drop(zip);
        progress(Progress::Verify);
        new.extract(&path, &dir.path().join(IMAGE))?;
        fs::remove_file(path).context("Cannot remove the staged update archive")?;
        write_signed(dir.path(), "baseline", &offer.old)?;
        write_signed(dir.path(), "target", &offer.new)?;
        copy_verified(
            &plan.install.join(DESKTOP),
            &dir.path().join(WORKER),
            old.desktop(),
        )?;
        copy_verified(
            &plan.install.join(CRT),
            &dir.path().join(CRT),
            old.runtime(),
        )?;
        Ok(Self { dir, tag: new.tag })
    }

    pub(super) fn start(self, plan: &Plan, mode: RestartMode) -> Result<()> {
        if mode == RestartMode::SkipTabs {
            files::write_new(&self.dir.path().join(SKIP_OPEN_TABS), b"")?;
        }
        // Keep the staged files only after Windows successfully starts the worker.
        Command::new(self.dir.path().join(WORKER))
            .arg(WORKER_ARG)
            .args(&plan.args)
            .spawn()
            .context("Cannot start the update worker")?;
        let _ = self.dir.keep();
        Ok(())
    }
}

fn write_signed(dir: &Path, name: &str, signed: &Signed) -> Result<()> {
    files::write_new(&dir.join(format!("{name}.json")), &signed.json)?;
    files::write_new(&dir.join(format!("{name}.sig")), &signed.sig)
}

pub(super) fn verify_restart(
    dir: &Path,
    pin: &super::manifest::Trust,
    running: &str,
) -> Result<()> {
    let target = pin.verify(&read_signed(dir, "target")?)?;
    ensure!(
        target.identifies_running(running),
        "The replacement build does not match the signed release identity"
    );
    Ok(())
}

fn read_signed(dir: &Path, name: &str) -> Result<Signed> {
    Ok(Signed {
        json: files::read_small(&dir.join(format!("{name}.json")), METADATA_LIMIT)?,
        sig: files::read_small(&dir.join(format!("{name}.sig")), 64)?,
    })
}

fn copy_verified(from: &Path, to: &Path, expected: &super::manifest::Artifact) -> Result<()> {
    let mut output = files::new_file(to)?;
    expected.transfer(files::open_regular(from)?, &mut output, |_| {})?;
    output.sync_all()?;
    Ok(())
}

fn acquire(root: &Path, wait: Duration) -> Result<File> {
    let deadline = Instant::now() + wait;
    loop {
        match files::guard(root, true) {
            Ok(lock) => return Ok(lock),
            Err(error)
                if error
                    .downcast_ref::<io::Error>()
                    .and_then(io::Error::raw_os_error)
                    == Some(32)
                    && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(120))
            }
            Err(error) => {
                return Err(error.context("Close other e Desktop windows before updating"));
            }
        }
    }
}

fn restart(exe: &Path, stage: &str, args: &[OsString]) -> Result<Child> {
    Command::new(exe)
        .arg(RESTART_ARG)
        .arg(stage)
        .args(args)
        .spawn()
        .context("Cannot restart e Desktop")
}

fn outcome(dir: &Path, message: &str) -> Result<()> {
    files::write_new(&dir.join(OUTCOME), message.as_bytes())
}

pub(super) fn run(args: Vec<OsString>) -> Result<()> {
    let self_exe = std::env::current_exe()?;
    ensure!(
        self_exe.file_name().is_some_and(|name| name == WORKER),
        "The update worker requires private staging"
    );
    let dir = self_exe.parent().context("No update staging directory")?;
    let stage = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| files::is_stage_name(n))
        .context("Invalid update staging directory")?;
    let desktop = dir
        .parent()
        .context("No Desktop installation directory")?
        .join(DESKTOP);
    let install = files::install_root(&desktop)?;
    files::fixed_directory(dir)?;
    let guard = match acquire(install, Duration::from_secs(12)) {
        Ok(guard) => guard,
        Err(err) => {
            outcome(dir, &format!("Update not installed: {err:#}"))?;
            return Err(err);
        }
    };
    let installation = verify_and_install(dir, &desktop, install, &self_exe);
    drop(guard);
    let old = match installation {
        Ok(old) => old,
        Err(err) => {
            outcome(dir, &format!("Update not installed: {err:#}"))?;
            restart(&desktop, stage, &args)?;
            return Err(err);
        }
    };

    let started = restart(&desktop, stage, &args);
    let failure = match started {
        Ok(mut child) => {
            let deadline = Instant::now() + Duration::from_secs(25);
            loop {
                if files::open_regular(&dir.join(READY)).is_ok() {
                    outcome(dir, SUCCESS)?;
                    let _ = fs::remove_file(dir.join(BACKUP));
                    return Ok(());
                }
                if let Some(exit) = child.try_wait()? {
                    break format!("Updated Desktop exited before opening ({exit})");
                }
                if Instant::now() >= deadline {
                    // Never kill a process to restore a backup. Do not roll back a possibly active client.
                    outcome(
                        dir,
                        "Updated Desktop has not confirmed startup. Previous executable retained in this directory.",
                    )?;
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
        Err(err) => format!("{err:#}"),
    };
    let rollback = (|| -> Result<()> {
        let _guard = acquire(install, Duration::from_secs(2))?;
        // The only other supported transition is to exactly the backed-up signed image.
        let target = trust()?
            .context("Missing update trust")?
            .verify(&read_signed(dir, "target")?)?;
        target.desktop().check(&desktop)?;
        old.desktop().check(&dir.join(BACKUP))?;
        files::replace(&dir.join(BACKUP), &desktop)
    })();
    match rollback {
        Ok(()) => {
            outcome(dir, &format!("Update rolled back: {failure}"))?;
            restart(&desktop, stage, &args)?;
            Ok(())
        }
        Err(err) => {
            outcome(
                dir,
                &format!("{failure}. Rollback deferred: {err:#}. Previous executable retained."),
            )?;
            Err(err)
        }
    }
}

fn verify_and_install(
    dir: &Path,
    desktop: &Path,
    install: &Path,
    worker: &Path,
) -> Result<Manifest> {
    let trust = trust()?.context("Missing update trust")?;
    let old = trust.verify(&read_signed(dir, "baseline")?)?;
    let new = trust.verify(&read_signed(dir, "target")?)?;
    new.check_upgrade(&old, &running_tag(trust.channel)?)?;
    old.check_installed(install)?;
    old.desktop().check(worker)?;
    old.runtime().check(&dir.join(CRT))?;
    new.desktop().check(&dir.join(IMAGE))?;
    copy_verified(desktop, &dir.join(BACKUP), old.desktop())?;
    files::replace(&dir.join(IMAGE), desktop)?;
    Ok(old)
}

pub(crate) fn acknowledge(path: PathBuf, cx: &yummy_gpui::kit::App) {
    let executor = cx.background_executor().clone();
    executor
        .clone()
        .spawn(async move {
            if let Err(error) = files::write_new(&path, b"Desktop window opened\n") {
                eprintln!("Could not confirm Desktop update startup: {error:#}");
                return;
            }
            let Some(dir) = path.parent() else {
                return;
            };
            let _ = fs::remove_file(dir.join(SKIP_OPEN_TABS));
            for _ in 0..16 {
                if files::read_small(&dir.join(OUTCOME), 4096)
                    .is_ok_and(|bytes| bytes == SUCCESS.as_bytes())
                    && fs::remove_file(dir.join(WORKER)).is_ok()
                {
                    let _ = fs::remove_file(dir.join(CRT));
                    return;
                }
                executor.timer(Duration::from_millis(150)).await;
            }
        })
        .detach();
}
