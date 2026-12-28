use super::{
    Installation, METADATA_LIMIT, PAYLOAD, Package, Plan, Signed, Swap,
    files::{self, Identity},
};
use crate::update::{
    manifest::{Manifest, Trust},
    running_tag, trust,
};
use anyhow::{Context as _, Result, ensure};
use rustix::fs::{AtFlags, Mode, OFlags, RenameFlags, openat, renameat_with, unlinkat};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

const IMAGE: &str = "previous.AppImage";
const CONTENTS: [&str; 7] = [
    IMAGE,
    "baseline.json",
    "baseline.json.sig",
    "target.json",
    "target.json.sig",
    "outer",
    "retained.json",
];

// The installed inode selects a single generation without scanning sibling installations.
fn slot(outer: &Path, installed: Identity) -> PathBuf {
    outer.with_file_name(format!("e-desktop-previous-{}", installed.ino))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    directory: u64,
    installed: Identity,
    previous: Identity,
}

fn write(dir: &File, name: &str, bytes: &[u8]) -> Result<()> {
    let mut file = File::from(openat(
        dir,
        name,
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::RUSR | Mode::WUSR,
    )?);
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

pub(super) fn prepare(dir: &File, outer: &Path, old: &Signed, new: &Signed) -> Result<()> {
    write(dir, "outer", outer.as_os_str().as_bytes())?;
    for (name, signed) in [("baseline", old), ("target", new)] {
        write(dir, &format!("{name}.json"), &signed.json)?;
        write(dir, &format!("{name}.json.sig"), &signed.sig)?;
    }
    dir.sync_all()?;
    Ok(())
}

pub(super) fn record(dir: &File, path: &Path, error: &anyhow::Error) {
    let _ = write(dir, "outcome.txt", format!("{error:#}\n").as_bytes());
    let _ = dir.sync_all();
    eprintln!("Desktop update evidence: {}: {error:#}", path.display());
}

// A problem with an older directory must not make every later backup unrotatable.
pub(super) fn record_rotation_failure(swap: &Swap<'_>, error: &anyhow::Error) {
    let evidence = (|| -> Result<()> {
        let parent = swap.path.parent().unwrap();
        ensure!(
            files::same_directory(&swap.parent, &files::directory(parent)?)?,
            "AppImage directory changed"
        );
        let path = files::stage(parent, ".e-update-")?.keep();
        let dir = files::directory(&path)?;
        write(&dir, "outer", swap.path.as_os_str().as_bytes())?;
        write(
            &dir,
            "predecessor",
            slot(swap.path, swap.original).as_os_str().as_bytes(),
        )?;
        record(&dir, &path, error);
        swap.parent.sync_all()?;
        Ok(())
    })();
    if let Err(failure) = evidence {
        eprintln!("Could not log AppImage rotation failure ({failure:#}): {error:#}");
    }
}

pub(super) struct Backup {
    path: PathBuf,
    dir: File,
    previous: Identity,
    stamps: Vec<Identity>,
    baseline: Signed,
    target: Signed,
}

fn stamps(path: &Path) -> Result<Vec<Identity>> {
    CONTENTS
        .iter()
        .map(|name| Identity::read(&path.join(name), *name == IMAGE))
        .collect()
}

impl Backup {
    fn load(outer: &Path, installed: Identity) -> Result<Self> {
        let path = slot(outer, installed);
        let dir = files::directory(&path)?;
        let meta = dir.metadata()?;
        ensure!(
            meta.mode() & 0o077 == 0 && meta.dev() == installed.dev,
            "Unsafe recovery directory"
        );
        let stamps = stamps(&path)?;
        let read = |name: &str, limit: u64| -> Result<Vec<u8>> {
            let file = files::regular(&path.join(name))?;
            let md = file.metadata()?;
            ensure!(
                md.uid() == meta.uid() && md.mode() & 0o7077 == 0 && md.len() <= limit,
                "Unsafe recovery metadata"
            );
            let mut data = Vec::new();
            file.take(limit + 1).read_to_end(&mut data)?;
            ensure!(data.len() as u64 == md.len(), "Recovery metadata changed");
            Ok(data)
        };
        let binding: Binding = serde_json::from_slice(&read("retained.json", 4096)?)?;
        ensure!(
            binding.directory == meta.ino()
                && binding.installed == installed
                && read("outer", 4096)? == outer.as_os_str().as_bytes()
                && binding.previous == Identity::read(&path.join(IMAGE), true)?,
            "Recovery identity changed"
        );
        let signed = |name: &str| -> Result<Signed> {
            Ok(Signed {
                json: read(&format!("{name}.json"), METADATA_LIMIT)?,
                sig: read(&format!("{name}.json.sig"), 64)?,
            })
        };
        let baseline = signed("baseline")?;
        let target = signed("target")?;
        Ok(Self {
            path,
            dir,
            previous: binding.previous,
            stamps,
            baseline,
            target,
        })
    }

    fn verify(&self, trust: &Trust, running: &str) -> Result<(Manifest, Manifest)> {
        let (previous, current) =
            Manifest::verify_history(trust, &self.baseline, &self.target, running)?;
        self.previous.verify(
            &self.path.join(IMAGE),
            previous.asset(Package::AppImage).1,
            true,
        )?;
        Ok((previous, current))
    }

    fn check_directory(&self) -> Result<()> {
        ensure!(
            files::same_directory(&self.dir, &files::directory(&self.path)?)?,
            "Recovery directory changed"
        );
        Ok(())
    }

    fn unchanged(&self) -> Result<()> {
        self.check_directory()?;
        ensure!(self.stamps == stamps(&self.path)?, "Recovery files changed");
        Ok(())
    }

    fn retire(self, parent: &File) -> Result<()> {
        for entry in fs::read_dir(&self.path)? {
            let name = entry?.file_name();
            ensure!(
                CONTENTS.iter().any(|expected| name == *expected),
                "Unexpected recovery file"
            );
        }
        self.unchanged()?;
        for (name, stamp) in CONTENTS.into_iter().zip(&self.stamps) {
            ensure!(
                *stamp == Identity::read(&self.path.join(name), name == IMAGE)?,
                "Recovery file changed"
            );
            unlinkat(&self.dir, name, AtFlags::empty())?;
        }
        self.dir.sync_all()?;
        self.check_directory()?;
        unlinkat(parent, self.path.file_name().unwrap(), AtFlags::REMOVEDIR)?;
        parent.sync_all()?;
        Ok(())
    }
}

pub(crate) fn verify_previous() -> Result<()> {
    let trust = trust()?.context("No configured AppImage update channel")?;
    let installation = Installation::running()?;
    println!(
        "{}",
        inspect(&installation, &trust, &running_tag(trust.channel)?)?
    );
    Ok(())
}

pub(super) fn inspect(
    installation: &Installation,
    trust: &Trust,
    running: &str,
) -> Result<serde_json::Value> {
    let Installation::Image { path, original } = installation else {
        anyhow::bail!("Recovery requires the installed AppImage")
    };
    let image = files::regular(path)?;
    image.try_lock_shared()?;
    ensure!(original.matches(&image)?, "AppImage changed");
    let saved = Backup::load(path, *original)?;
    let (prior, current) = saved.verify(trust, running)?;
    original.verify(path, current.asset(Package::AppImage).1, true)?;
    saved.unchanged()?;
    Ok(serde_json::json!({
        "tag": prior.tag,
        "sha256": prior.asset(Package::AppImage).1.sha256,
        "path": saved.path.join(IMAGE).to_str().context("Non-UTF-8 recovery path")?,
    }))
}

pub(super) fn publish(
    swap: &Swap<'_>,
    dir: &mut PathBuf,
    old: &Signed,
    new: &Signed,
) -> Result<Backup> {
    swap.check_identity(true)?;
    swap.original.verify(swap.candidate, swap.old, true)?;
    ensure!(
        files::same_directory(&swap.stage, &files::directory(dir)?)?,
        "Staging directory changed"
    );
    renameat_with(
        &swap.stage,
        PAYLOAD,
        &swap.stage,
        IMAGE,
        RenameFlags::NOREPLACE,
    )?;
    let previous = Identity::read(&dir.join(IMAGE), true)?;
    ensure!(
        previous.same_inode(swap.original),
        "Unexpected recovery image"
    );
    let binding = Binding {
        directory: swap.stage.metadata()?.ino(),
        installed: swap.replacement,
        previous,
    };
    write(&swap.stage, "retained.json", &serde_json::to_vec(&binding)?)?;
    swap.stage.sync_all()?;
    let published = slot(swap.path, swap.replacement);
    renameat_with(
        &swap.parent,
        dir.file_name().unwrap(),
        &swap.parent,
        published.file_name().unwrap(),
        RenameFlags::NOREPLACE,
    )?;
    *dir = published;
    swap.parent.sync_all()?;

    // Never retire an older generation until this one is durable and verified by its public path.
    let saved = Backup::load(swap.path, swap.replacement)?;
    ensure!(
        files::same_directory(&saved.dir, &swap.stage)?
            && saved.previous == previous
            && saved.baseline.json == old.json
            && saved.baseline.sig == old.sig
            && saved.target.json == new.json
            && saved.target.sig == new.sig,
        "Published recovery files changed"
    );
    previous.verify(&dir.join(IMAGE), swap.old, true)?;
    swap.replacement.verify(swap.path, swap.new, true)?;
    saved.unchanged()?;
    Ok(saved)
}

fn predecessor(swap: &Swap<'_>, plan: &Plan, baseline: &Signed) -> Result<Option<Backup>> {
    let Installation::Image { original, .. } = &plan.installation else {
        anyhow::bail!("Missing original image")
    };
    ensure!(
        original.same_inode(swap.original),
        "Unexpected original AppImage"
    );
    match fs::symlink_metadata(slot(swap.path, *original)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    // Always authenticate the binding against the full pre-exchange stamp.
    let prior = Backup::load(swap.path, *original)?;
    prior.dir.try_lock()?;
    ensure!(
        prior.target.json == baseline.json && prior.target.sig == baseline.sig,
        "Unrelated recovery generation"
    );
    Ok(Some(prior))
}

pub(super) fn rebind_after_rollback(swap: &Swap<'_>, plan: &Plan, baseline: &Signed) -> Result<()> {
    let Some(prior) = predecessor(swap, plan, baseline)? else {
        return Ok(());
    };
    prior.verify(&plan.trust, &plan.tag)?;
    let binding = Binding {
        directory: prior.dir.metadata()?.ino(),
        installed: swap.original,
        previous: prior.previous,
    };
    // Exchange, rather than truncate, so even the former binding survives in the failed stage.
    const STAGED: &str = "rollback-binding.json";
    write(&swap.stage, STAGED, &serde_json::to_vec(&binding)?)?;
    swap.stage.sync_all()?;
    prior.unchanged()?;
    swap.check_identity(false)?;
    renameat_with(
        &swap.stage,
        STAGED,
        &prior.dir,
        "retained.json",
        RenameFlags::EXCHANGE,
    )?;
    prior.dir.sync_all()?;
    swap.stage.sync_all()?;
    let restored = Backup::load(swap.path, swap.original)?;
    ensure!(
        files::same_directory(&prior.dir, &restored.dir)? && restored.previous == prior.previous,
        "Recovery generation changed during rollback"
    );
    Ok(())
}

pub(super) fn retire_predecessor(saved: Backup, swap: &Swap<'_>, plan: &Plan) -> Result<()> {
    let Some(prior) = predecessor(swap, plan, &saved.baseline)? else {
        return Ok(());
    };
    let image = files::regular(&prior.path.join(IMAGE))?;
    image.try_lock().context("Previous AppImage still in use")?;
    ensure!(prior.previous.matches(&image)?, "Previous AppImage changed");
    prior.verify(&plan.trust, &plan.tag)?;
    saved.unchanged()?;
    ensure!(
        swap.replacement == Identity::read(swap.path, true)?,
        "Installed image changed during rotation"
    );
    prior.retire(&swap.parent)
}
