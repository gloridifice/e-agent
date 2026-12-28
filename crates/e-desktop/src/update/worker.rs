use super::{
    Offer, Plan, RESTART_ARG, RestartMode, WORKER_ARG, files,
    manifest::{CRT, DESKTOP, METADATA_LIMIT, Manifest, Signed, Trust, UpdateKind, UpgradePlan},
    running_tag, service,
    transaction::{self, BACKUP, NEXT, Transaction},
    trust,
};
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};

#[cfg(test)]
#[path = "tests/worker.rs"]
mod tests;
use std::{
    ffi::OsString,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

const WORKER: &str = "update-worker.exe";
const PLAN: &str = "plan.json";
const ARCHIVE: &str = "bundle.zip";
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
    pub(super) kind: UpdateKind,
}

#[derive(Deserialize, Serialize)]
struct StagedPlan {
    #[serde(flatten)]
    upgrade: UpgradePlan,
    state_dir: PathBuf,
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
        let upgrade = new.plan_upgrade(&old, &offer.baseline_tag)?;
        let kind = upgrade.kind;
        old.check_installed(&plan.install)?;
        let dir = tempfile::Builder::new()
            .prefix(files::STAGE_PREFIX)
            .rand_bytes(12)
            .tempdir_in(&plan.install)
            .context("Cannot stage the update in this installation")?;
        files::fixed_directory(dir.path())?;
        let (name, asset) = new.archive_for(kind)?;
        let path = dir.path().join(ARCHIVE);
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
        new.extract_plan(&path, &dir.path().join(NEXT), &upgrade)?;
        write_signed(dir.path(), "baseline", &offer.old)?;
        write_signed(dir.path(), "target", &offer.new)?;
        let staged = StagedPlan {
            upgrade,
            state_dir: plan.state_dir.clone(),
        };
        files::write_new(
            &dir.path().join(PLAN),
            &serde_json::to_vec(&staged).context("Cannot encode update plan")?,
        )?;
        transaction::copy(
            &plan.install.join(DESKTOP),
            &dir.path().join(WORKER),
            Some(old.desktop()),
        )?;
        transaction::copy(
            &plan.install.join(CRT),
            &dir.path().join(CRT),
            Some(old.runtime()),
        )?;
        Ok(Self {
            dir,
            tag: new.tag,
            kind,
        })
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
    pin: &Trust,
    running: &str,
    exe: &Path,
    state_dir: &Path,
) -> Result<()> {
    let target = pin.verify(&read_signed(dir, "target")?)?;
    let baseline = pin.verify(&read_signed(dir, "baseline")?)?;
    ensure!(
        target.identifies_running(running)
            || (target.matches_build() && target.desktop() == baseline.desktop()),
        "The replacement build does not match the signed release identity"
    );
    target.desktop().check(exe)?;
    let staged = read_plan(dir)?;
    ensure!(
        staged.state_dir == state_dir,
        "Desktop state root changed during update"
    );
    if target.update_kind(&baseline) == UpdateKind::FullBundle {
        service::probe(exe.parent().context("Missing Desktop installation")?, dir)?;
    }
    Ok(())
}

fn read_plan(dir: &Path) -> Result<StagedPlan> {
    Ok(serde_json::from_slice(&files::read_small(
        &dir.join(PLAN),
        METADATA_LIMIT,
    )?)?)
}

// A bundle can advance without changing the build identity embedded in Desktop.
pub(super) fn installed_baseline(
    install: &Path,
    pin: &Trust,
    running: &str,
) -> Result<Option<(Signed, Manifest)>> {
    let mut latest = super::manifest::ReleaseId::parse(pin.channel, running)?;
    let mut baseline = None;
    for entry in fs::read_dir(install)? {
        let entry = entry?;
        if !entry.file_name().to_str().is_some_and(files::is_stage_name) {
            continue;
        }
        let dir = entry.path();
        if files::fixed_directory(&dir).is_err()
            || !files::read_small(&dir.join(OUTCOME), 4096)
                .is_ok_and(|bytes| bytes == SUCCESS.as_bytes())
        {
            continue;
        }
        let Ok(signed) = read_signed(&dir, "target") else {
            continue;
        };
        let Ok(manifest) = pin.verify(&signed) else {
            continue;
        };
        let id = manifest.id()?;
        if id > latest && manifest.matches_build() && manifest.check_installed(install).is_ok() {
            latest = id;
            baseline = Some((signed, manifest));
        }
    }
    Ok(baseline)
}

fn read_signed(dir: &Path, name: &str) -> Result<Signed> {
    Ok(Signed {
        json: files::read_small(&dir.join(format!("{name}.json")), METADATA_LIMIT)?,
        sig: files::read_small(&dir.join(format!("{name}.sig")), 64)?,
    })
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
    let mut maintenance = None;
    let installation = (|| -> Result<_, transaction::InstallError> {
        let (pin, old, new, staged) = verify_stage(dir, install, &self_exe)?;
        if staged.upgrade.kind == UpdateKind::FullBundle {
            maintenance = Some(service::acquire_maintenance_and_stop(
                &staged.state_dir,
                install,
            )?);
        }
        old.check_installed(install)?;
        Transaction {
            stage: dir,
            install,
            old: &old,
            new: &new,
        }
        .apply(&staged.upgrade.files)?;
        Ok((pin, old, new, staged))
    })();
    drop(guard);
    let (pin, old, new, staged) = match installation {
        Ok(installed) => installed,
        Err(failure) => {
            outcome(dir, &format!("Update not installed: {:#}", failure.error))?;
            drop(maintenance);
            if failure.can_restart {
                restart(&desktop, stage, &args)?;
            }
            return Err(failure.error);
        }
    };

    let failure = match restart(&desktop, stage, &args) {
        Ok(child) => match wait_for_startup(dir, child)? {
            Startup::Ready => {
                outcome(dir, SUCCESS)?;
                drop(maintenance);
                if pin.label != "rehearsal" {
                    crate::installation::refresh_version(
                        install,
                        pin.channel == super::Channel::Preview,
                        new.release_label(),
                    );
                }
                let _ = fs::remove_dir_all(dir.join(BACKUP));
                return Ok(());
            }
            Startup::TimedOut => {
                outcome(
                    dir,
                    "Updated Desktop has not confirmed startup. Previous files retained in this directory.",
                )?;
                return Ok(());
            }
            Startup::Exited(exit) => format!("Updated Desktop exited before opening ({exit})"),
        },
        Err(error) => format!("{error:#}"),
    };
    let rollback = rollback_startup(
        &Transaction {
            stage: dir,
            install,
            old: &old,
            new: &new,
        },
        &staged.upgrade.files,
    );
    match rollback {
        Ok(()) => {
            outcome(dir, &format!("Update rolled back: {failure}"))?;
            drop(maintenance);
            let _ = fs::remove_dir_all(dir.join(BACKUP));
            let _ = fs::remove_dir_all(dir.join("probe-state"));
            restart(&desktop, stage, &args)?;
            Ok(())
        }
        Err(err) => {
            outcome(
                dir,
                &format!("{failure}. Rollback deferred: {err:#}. Previous files retained."),
            )?;
            Err(err)
        }
    }
}

fn verify_stage(
    dir: &Path,
    install: &Path,
    worker: &Path,
) -> Result<(Trust, Manifest, Manifest, StagedPlan)> {
    let pin = trust()?.context("Missing update trust")?;
    let baseline = read_signed(dir, "baseline")?;
    let old = pin.verify(&baseline)?;
    let new = pin.verify(&read_signed(dir, "target")?)?;
    let running = running_tag(pin.channel)?;
    let installed = installed_baseline(install, &pin, &running)?;
    let current_tag = if let Some((signed, manifest)) = installed {
        ensure!(
            signed.json == baseline.json,
            "Installed update baseline changed while staging"
        );
        manifest.tag
    } else {
        running
    };
    let staged = read_plan(dir)?;
    ensure!(
        new.plan_upgrade(&old, &current_tag)? == staged.upgrade,
        "Staged update plan does not match signed manifests"
    );
    old.desktop().check(worker)?;
    old.runtime().check(&dir.join(CRT))?;
    let archive = dir.join(ARCHIVE);
    new.check_staged_licenses(staged.upgrade.kind, &archive, &dir.join(NEXT))?;
    fs::remove_file(archive).context("Cannot remove the verified update archive")?;
    Ok((pin, old, new, staged))
}

#[derive(Debug)]
enum Startup {
    Ready,
    Exited(std::process::ExitStatus),
    TimedOut,
}

fn wait_for_startup(dir: &Path, mut child: Child) -> Result<Startup> {
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let exit = child.try_wait()?;
        if files::open_regular(&dir.join(READY)).is_ok() {
            return Ok(Startup::Ready);
        }
        if let Some(exit) = exit {
            return Ok(Startup::Exited(exit));
        }
        if Instant::now() >= deadline {
            // Do not roll back a possibly active client or kill it to restore a backup.
            return Ok(Startup::TimedOut);
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn rollback_startup(transaction: &Transaction<'_>, names: &[String]) -> Result<()> {
    let _guard = acquire(transaction.install, Duration::from_secs(2))?;
    transaction.rollback(names)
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
