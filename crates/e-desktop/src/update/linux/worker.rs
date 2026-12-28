use super::{
    Installation,
    files::{self, Identity},
};
use crate::update::{
    Offer, Plan, PrepareError, Progress, RESTART_ARG, RestartMode,
    guard::Reservation,
    manifest::{Artifact, METADATA_LIMIT, Package, Signed, UpdateKind},
    service,
};
use anyhow::{Context as _, Result, bail, ensure};
use rustix::fs::{RenameFlags, renameat_with};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, Permissions},
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        fd::{AsFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::PermissionsExt, net::UnixStream},
    },
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[path = "recovery.rs"]
mod recovery;
pub(crate) use recovery::verify_previous;

#[cfg(test)]
#[path = "../tests/linux_worker.rs"]
pub(in crate::update) mod tests;

const PAYLOAD: &str = "image-or-backup";
const STARTED: &[u8] = b"desktop-started\n";

pub(in crate::update) struct Prepared {
    dir: tempfile::TempDir,
    identity: Identity,
    old: Signed,
    new: Signed,
    pub(in crate::update) tag: String,
    pub(in crate::update) kind: UpdateKind,
}

impl Prepared {
    pub(in crate::update) fn prepare(
        plan: &Plan,
        offer: &Offer,
        mut progress: impl FnMut(Progress),
    ) -> Result<Self, PrepareError> {
        let old = plan.trust.verify(&offer.old)?;
        let new = plan.trust.verify(&offer.new)?;
        new.plan_upgrade(&old, &plan.tag)?;
        plan.installation.verify_baseline(&old)?;
        let package = plan.installation.package();
        let (name, asset) = new.asset(package);
        let (dir, kind) = match &plan.installation {
            Installation::Image { path, .. } => (
                files::stage(path.parent().unwrap(), ".e-update-")?,
                UpdateKind::FullBundle,
            ),
            Installation::Managed(kind) => {
                let user = directories::UserDirs::new().context("No user download directory")?;
                let home = user.home_dir();
                files::directory(home)?;
                let downloads = user
                    .download_dir()
                    .filter(|d| {
                        d.to_str().is_some() && d.starts_with(home) && files::directory(d).is_ok()
                    })
                    .unwrap_or(home);
                downloads
                    .to_str()
                    .context("Cannot display the package path")?;
                (
                    files::stage(downloads, "e-desktop-update-")?,
                    UpdateKind::Managed(*kind),
                )
            }
        };
        let path = dir.path().join(PAYLOAD);
        let mut out = files::create(&path).map_err(|e| PrepareError::Transfer(e.into()))?;
        let source = plan
            .source
            .archive(&new.tag, name)
            .map_err(PrepareError::Transfer)?;
        let mut last = 0;
        asset
            .transfer(source, &mut out, |done| {
                let percent = (done * 100 / asset.size) as u8;
                if percent != last {
                    progress(Progress::Transfer(percent));
                    last = percent;
                }
            })
            .map_err(|e| {
                if e.is::<io::Error>() {
                    PrepareError::Transfer(e)
                } else {
                    PrepareError::Unavailable(e)
                }
            })?;
        progress(Progress::Verify);
        if kind == UpdateKind::FullBundle {
            out.set_permissions(Permissions::from_mode(0o700))
                .map_err(anyhow::Error::from)?;
        }
        out.sync_all().map_err(anyhow::Error::from)?;
        drop(out);
        let identity = Identity::read(&path, kind == UpdateKind::FullBundle)?;
        identity.verify(&path, asset, kind == UpdateKind::FullBundle)?;
        Ok(Self {
            dir,
            identity,
            old: offer.old.clone(),
            new: offer.new.clone(),
            tag: new.tag,
            kind,
        })
    }

    pub(in crate::update) fn save_package(self, plan: &Plan) -> Result<(String, String)> {
        let Installation::Managed(package) = plan.installation else {
            bail!("Not a system package")
        };
        ensure!(
            self.kind == UpdateKind::Managed(package),
            "Mismatched package type"
        );
        let new = plan.trust.verify(&self.new)?;
        new.plan_upgrade(&plan.trust.verify(&self.old)?, &plan.tag)?;
        let (name, asset) = new.asset(package);
        let dir = files::directory(self.dir.path())?;
        self.identity
            .verify(&self.dir.path().join(PAYLOAD), asset, false)?;
        renameat_with(&dir, PAYLOAD, &dir, name, RenameFlags::NOREPLACE)?;
        let file = self.dir.path().join(name);
        let saved = Identity::read(&file, false)?;
        ensure!(
            self.identity.same_inode(saved),
            "Package changed during handoff"
        );
        saved.verify(&file, asset, false)?;
        dir.sync_all()?;
        let path = file
            .to_str()
            .context("Cannot display the package path")?
            .to_owned();
        let _ = self.dir.keep();
        Ok((self.tag, path))
    }

    pub(in crate::update) fn start(
        self,
        plan: &Plan,
        mode: RestartMode,
        reservation: Reservation,
    ) -> Result<()> {
        ensure!(
            self.kind == UpdateKind::FullBundle
                && matches!(
                    mode,
                    RestartMode::Update | RestartMode::RestoreTabs | RestartMode::SkipTabs
                ),
            "Not an AppImage update"
        );
        plan.handoff
            .as_ref()
            .context("Missing image guard")?
            .tx
            .send(Pending {
                reservation,
                plan: plan.clone(),
                ready: self,
                skip: mode == RestartMode::SkipTabs,
            })
            .map_err(|_| anyhow::anyhow!("Desktop update handoff is unavailable"))
    }
}

pub(in crate::update) struct Pending {
    reservation: Reservation,
    plan: Plan,
    ready: Prepared,
    skip: bool,
}

impl Pending {
    pub(super) fn install(self) -> Result<()> {
        let Self {
            plan,
            ready,
            skip,
            reservation,
        } = self;
        let (parent, image_lock) = reservation.commit();
        let Installation::Image { path, original } = &plan.installation else {
            bail!("Not an AppImage")
        };
        let baseline = plan.trust.verify(&ready.old)?;
        let target = plan.trust.verify(&ready.new)?;
        target.plan_upgrade(&baseline, &plan.tag)?;
        let current = files::directory(path.parent().unwrap())?;
        ensure!(
            files::same_directory(&parent, &current)?,
            "AppImage directory changed"
        );
        let stage = files::directory(ready.dir.path())?;
        let old = baseline.asset(Package::AppImage).1;
        let new = target.asset(Package::AppImage).1;
        let candidate = ready.dir.path().join(PAYLOAD);
        original.verify(path, old, true)?;
        ready.identity.verify(&candidate, new, true)?;
        files::regular(path)?.sync_all()?;
        recovery::prepare(&stage, path, &ready.old, &ready.new)?;
        parent.sync_all()?;
        let mut dir = ready.dir.keep();
        let maintenance = service::acquire_maintenance_and_stop(&plan.state_dir, &plan.install)
            .inspect_err(|error| recovery::record(&stage, &dir, error))?;
        let mut swap = Swap {
            parent,
            stage,
            path,
            candidate: &candidate,
            original: *original,
            replacement: ready.identity,
            old,
            new,
        };
        let saved = (|| {
            swap.exchange(false)?;
            let handoff = Handoff {
                dev: ready.identity.dev,
                ino: ready.identity.ino,
                skip,
                state: plan.state_dir.as_os_str().as_bytes().to_owned(),
                json: ready.new.json.clone(),
                signature: ready.new.sig.clone(),
            };
            match restart(path, &plan, &target.tag, &handoff) {
                Ok(status) => {
                    drop(maintenance);
                    let saved = recovery::publish(&swap, &mut dir, &ready.old, &ready.new)
                        .context("Cannot publish recovery image; keeping transaction files")?;
                    match status {
                        Startup::Started => Ok(saved),
                        Startup::Uncertain => {
                            bail!("Replacement may still be running; backups retained")
                        }
                    }
                }
                Err(failure) => {
                    let endpoint = e_runtime::local_ipc::Endpoint::new(&plan.state_dir)?;
                    let _idle = endpoint
                        .try_lock_service()
                        .context("Cannot safely roll back while service is running")?;
                    let replacement = files::regular(path)?;
                    replacement
                        .try_lock()
                        .context("Another Desktop is using the replacement; retaining backup")?;
                    swap.exchange(true)
                        .with_context(|| format!("{failure:#}; refusing unsafe rollback"))?;
                    let failure = match recovery::rebind_after_rollback(&swap, &plan, &ready.old) {
                        Ok(()) => failure,
                        Err(error) => failure
                            .context(format!("Could not refresh recovery binding: {error:#}")),
                    };
                    swap.check_identity(false)?;
                    image_lock.release()?;
                    outer(path)
                        .args(&plan.args)
                        .spawn()
                        .context("Restored original AppImage but could not restart it")?;
                    Err(failure.context("Restored original AppImage"))
                }
            }
        })()
        .inspect_err(|error| recovery::record(&swap.stage, &dir, error))?;
        recovery::retire_predecessor(saved, &swap, &plan)
            .inspect_err(|error| recovery::record_rotation_failure(&swap, error))
    }
}

struct Swap<'a> {
    parent: File,
    stage: File,
    path: &'a Path,
    candidate: &'a Path,
    original: Identity,
    replacement: Identity,
    old: &'a Artifact,
    new: &'a Artifact,
}

impl Swap<'_> {
    fn paths(&self, swapped: bool) -> (&Path, &Path) {
        if swapped {
            (self.candidate, self.path)
        } else {
            (self.path, self.candidate)
        }
    }

    fn check_identity(&self, swapped: bool) -> Result<()> {
        let (old, new) = self.paths(swapped);
        ensure!(
            Identity::read(old, true)? == self.original
                && Identity::read(new, true)? == self.replacement,
            "AppImage identity changed"
        );
        Ok(())
    }

    fn exchange(&mut self, rollback: bool) -> Result<()> {
        let (old, new) = self.paths(rollback);
        self.original.verify(old, self.old, true)?;
        self.replacement.verify(new, self.new, true)?;
        self.check_identity(rollback)?;
        renameat_with(
            &self.parent,
            self.path.file_name().unwrap(),
            &self.stage,
            PAYLOAD,
            RenameFlags::EXCHANGE,
        )?;
        self.parent.sync_all()?;
        self.stage.sync_all()?;
        // Exchange changes ctime. Bind the post-swap stamps only to the expected inodes.
        let (old, new) = self.paths(!rollback);
        let original = Identity::read(old, true)?;
        let replacement = Identity::read(new, true)?;
        ensure!(
            self.original.same_inode(original) && self.replacement.same_inode(replacement),
            "Unexpected AppImage exchange"
        );
        let (installed, asset) = if rollback {
            (original, self.old)
        } else {
            (replacement, self.new)
        };
        installed.verify(self.path, asset, true)?;
        self.original = original;
        self.replacement = replacement;
        self.check_identity(!rollback)
    }
}

#[derive(Serialize, Deserialize)]
struct Handoff {
    dev: u64,
    ino: u64,
    skip: bool,
    state: Vec<u8>,
    json: Vec<u8>,
    signature: Vec<u8>,
}

fn outer(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    for name in [
        "APPDIR",
        "APPIMAGE",
        "ARGV0",
        "OWD",
        "APPIMAGE_EXTRACT_AND_RUN",
        "APPIMAGE_MOUNT",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
    ] {
        cmd.env_remove(name);
    }
    cmd
}

enum Startup {
    Started,
    Uncertain,
}

fn restart(path: &Path, plan: &Plan, tag: &str, handoff: &Handoff) -> Result<Startup> {
    let (mut parent, child) = UnixStream::pair()?;
    parent.set_write_timeout(Some(Duration::from_secs(10)))?;
    parent.set_read_timeout(Some(Duration::from_secs(35)))?;
    let child = outer(path)
        .arg(RESTART_ARG)
        .arg(tag)
        .args(&plan.args)
        .stdin(Stdio::from(OwnedFd::from(child)))
        .spawn()?;
    // After spawn, only a confirmed exit can authorize rollback.
    let confirmed = (|| -> Result<()> {
        parent.write_all(&serde_json::to_vec(handoff)?)?;
        parent.shutdown(Shutdown::Write)?;
        let mut receipt = [0; STARTED.len()];
        parent.read_exact(&mut receipt)?;
        ensure!(receipt == STARTED, "Unexpected startup acknowledgement");
        Ok(())
    })();
    if confirmed.is_ok() {
        return Ok(Startup::Started);
    }
    failed_startup(child)
}

fn failed_startup(mut child: Child) -> Result<Startup> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                bail!("Replacement exited before startup acknowledgement ({status})")
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            _ => return Ok(Startup::Uncertain),
        }
    }
}

pub(super) fn verify_restart(plan: &Plan) -> Result<(UnixStream, bool)> {
    let Installation::Image { original, .. } = &plan.installation else {
        bail!("Not an AppImage restart")
    };
    let socket = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    socket.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut bytes = Vec::new();
    (&socket).take(5 * METADATA_LIMIT).read_to_end(&mut bytes)?;
    ensure!(
        (bytes.len() as u64) < 5 * METADATA_LIMIT,
        "Oversized update handoff"
    );
    let message: Handoff = serde_json::from_slice(&bytes)?;
    ensure!(
        (message.dev, message.ino) == (original.dev, original.ino)
            && message.state == plan.state_dir.as_os_str().as_bytes(),
        "Replacement or state directory changed"
    );
    let target = plan.trust.verify(&Signed {
        json: message.json,
        sig: message.signature,
    })?;
    target.check_running(&plan.tag)?;
    plan.installation.verify_baseline(&target)?;
    let probe = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    service::probe(&plan.install, probe.path())?;
    Ok((socket, message.skip))
}

pub(crate) fn acknowledge(mut socket: UnixStream) {
    if let Err(error) = socket.write_all(STARTED) {
        eprintln!("Could not confirm Desktop update startup: {error}");
    }
}
