use super::*;
use crate::update::{
    Source,
    guard::ImageGuard,
    linux::ImageHandoff,
    manifest::{
        Channel, Trust,
        fixtures::{anchor, release, signed},
    },
};
use ring::signature::Ed25519KeyPair;
use serde_json::json;
use std::{
    fs,
    os::unix::fs::symlink,
    sync::{Arc, mpsc},
};

pub(in crate::update) fn private_root() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn executable(path: &Path, contents: &[u8]) -> Result<()> {
    fs::write(path, contents)?;
    fs::set_permissions(path, Permissions::from_mode(0o700))?;
    Ok(())
}

#[test]
fn extracted_marker_and_unsafe_files_do_not_authorize_updates() -> Result<()> {
    let root = private_root();
    let exe = root.path().join("e-desktop");
    let marker = root.path().join("install-kind");
    executable(&exe, b"image")?;
    for kind in ["appimage\n", "deb\n", "rpm\n", "appimage", "unknown\n"] {
        fs::write(&marker, kind)?;
        fs::set_permissions(&marker, Permissions::from_mode(0o644))?;
        assert!(Installation::detect(&exe).is_err());
    }
    fs::write(&marker, [0; 10])?;
    assert!(files::marker(&marker).is_err());
    fs::remove_file(&marker)?;
    symlink(&exe, &marker)?;
    assert!(files::marker(&marker).is_err());
    assert!(Identity::read(&marker, true).is_err());
    let link = root.path().join("also-image");
    fs::hard_link(&exe, &link)?;
    assert!(Identity::read(&exe, true).is_err());
    fs::remove_file(&link)?;
    fs::set_permissions(&exe, Permissions::from_mode(0o777))?;
    assert!(Identity::read(&exe, true).is_err());
    Ok(())
}

const ORIGINAL: &[u8] = b"#!/bin/sh\nexit 0\n";
const FAIL: &[u8] = b"#!/bin/sh\nexit 1\n";

pub(in crate::update) fn prepared(
    root: &Path,
    replacement: &[u8],
) -> Result<(Plan, Prepared, mpsc::Receiver<Pending>)> {
    let (key, trust) = anchor(Channel::Preview);
    executable(&root.join("renamed outer image"), ORIGINAL)?;
    stage(root, &key, &trust, 1, replacement)
}

fn stage(
    root: &Path,
    key: &Ed25519KeyPair,
    trust: &Trust,
    version: u32,
    replacement: &[u8],
) -> Result<(Plan, Prepared, mpsc::Receiver<Pending>)> {
    let image = |tag: &str, bytes: &[u8]| {
        let mut data = release(Some(tag));
        let digest: String = ring::digest::digest(&ring::digest::SHA256, bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        data["assets"][format!("e-desktop-{tag}-linux-x64.AppImage")] =
            json!({"size":bytes.len(), "sha256":digest});
        signed(key, &data)
    };
    let path = root.join("renamed outer image");
    let original = fs::read(&path)?;
    let dir = files::stage(root, ".e-update-")?;
    let candidate = dir.path().join(PAYLOAD);
    executable(&candidate, replacement)?;
    let tag = format!("preview-20260201.{version}");
    let next = format!("preview-20260201.{}", version + 1);
    let (tx, rx) = mpsc::channel();
    let guard = Arc::new(ImageGuard::shared(files::regular(&path)?)?);
    let plan = Plan {
        installation: Installation::Image {
            original: Identity::read(&path, true)?,
            path,
        },
        tag: tag.clone(),
        trust: trust.clone(),
        source: Source::Remote,
        args: Vec::new(),
        install: root.to_owned(),
        state_dir: root.join("state"),
        handoff: Some(ImageHandoff { guard, tx }),
    };
    Ok((
        plan,
        Prepared {
            old: image(&tag, &original),
            new: image(&next, replacement),
            dir,
            kind: UpdateKind::FullBundle,
            identity: Identity::read(&candidate, true)?,
            tag: next,
        },
        rx,
    ))
}

fn pending(root: &Path, replacement: &[u8]) -> Result<Pending> {
    let (plan, ready, rx) = prepared(root, replacement)?;
    ready.start(&plan, RestartMode::Update, plan.reserve_image()?)?;
    Ok(rx.try_recv()?)
}

// Stand in only for the new process. The real worker still verifies signatures,
// fences disposable state, exchanges files and reads the inherited socket.
const B: &[u8] = b"#!/bin/sh\n[ \"$1\" = --desktop-update-restart ] || exit 0\ncat >/dev/null\nprintf 'desktop-started\\n' >&0\n";
const C: &[u8] = b"#!/bin/sh\n[ \"$2\" = preview-20260201.3 ] || exit 1\ncat >/dev/null\nprintf 'desktop-started\\n' >&0\n";

struct Chain {
    root: tempfile::TempDir,
    key: Ed25519KeyPair,
    trust: Trust,
}

impl Chain {
    fn new() -> Result<Self> {
        let (key, trust) = anchor(Channel::Preview);
        let chain = Self {
            root: private_root(),
            key,
            trust,
        };
        executable(&chain.outer(), ORIGINAL)?;
        Ok(chain)
    }

    fn outer(&self) -> std::path::PathBuf {
        self.root.path().join("renamed outer image")
    }

    fn update(&self, from: u32, bytes: &[u8]) -> Result<Pending> {
        let (plan, ready, rx) = stage(self.root.path(), &self.key, &self.trust, from, bytes)?;
        ready.start(&plan, RestartMode::Update, plan.reserve_image()?)?;
        Ok(rx.try_recv()?)
    }

    fn previous(&self, current: u32) -> Result<std::path::PathBuf> {
        let path = self.outer();
        let original = Identity::read(&path, true)?;
        let info = recovery::inspect(
            &Installation::Image { path, original },
            &self.trust,
            &format!("preview-20260201.{current}"),
        )?;
        assert_eq!(info["tag"], format!("preview-20260201.{}", current - 1));
        let saved = std::path::PathBuf::from(info["path"].as_str().unwrap());
        assert_eq!(
            saved,
            self.root.path().join(format!(
                "e-desktop-previous-{}/previous.AppImage",
                original.ino
            ))
        );
        Ok(saved)
    }
}

#[test]
fn restart_and_cancellation_retain_the_original_until_the_next_confirmed_upgrade() -> Result<()> {
    let chain = Chain::new()?;
    let a = Identity::read(&chain.outer(), true)?;
    chain.update(1, B)?.install()?;
    let prior = chain.previous(2)?;
    assert!(a.matches(&File::open(&prior)?)?);
    assert_eq!(fs::read(&prior)?, ORIGINAL);
    let b = Identity::read(&chain.outer(), true)?;
    drop(stage(chain.root.path(), &chain.key, &chain.trust, 2, C)?);
    assert_eq!(chain.previous(2)?, prior);
    assert!(chain.previous(3).is_err());
    chain.update(2, C)?.install()?;
    let saved = chain.previous(3)?;
    assert_eq!(fs::read(chain.outer())?, C);
    assert!(b.matches(&File::open(&saved)?)?);
    assert_eq!(fs::read(saved)?, B);
    assert!(!prior.parent().unwrap().try_exists()?);
    Ok(())
}

#[test]
fn rollback_reopens_verified_history_and_retry_rotates_the_original() -> Result<()> {
    let chain = Chain::new()?;
    chain.update(1, B)?.install()?;
    let a = chain.previous(2)?;
    let retained = Identity::read(&a, true)?;
    let b = Identity::read(&chain.outer(), true)?;
    let candidate = b"#!/bin/sh\ncat >/dev/null\nif [ -f \"$0.fail\" ]; then printf 'desktop-ready\\n' >&0; exit 1; fi\nprintf 'desktop-started\\n' >&0\n";
    let fail = chain.outer().with_extension("fail");
    fs::write(&fail, b"")?;
    let error = chain.update(2, candidate)?.install().unwrap_err();
    assert!(
        format!("{error:#}").contains("Restored original"),
        "{error:#}"
    );
    assert_eq!(fs::read(chain.outer())?, B);
    assert!(b.matches(&File::open(chain.outer())?)?);
    assert_eq!(chain.previous(2)?, a);
    assert_eq!(Identity::read(&a, true)?, retained);
    fs::remove_file(fail)?;
    chain.update(2, candidate)?.install()?;
    let saved = chain.previous(3)?;
    assert_eq!(fs::read(chain.outer())?, candidate);
    assert!(b.matches(&File::open(&saved)?)?);
    assert_eq!(fs::read(saved)?, B);
    assert!(!a.parent().unwrap().try_exists()?);
    Ok(())
}

#[test]
fn rollback_does_not_rebind_a_preexisting_identity_mismatch() -> Result<()> {
    let chain = Chain::new()?;
    chain.update(1, B)?.install()?;
    let a = chain.previous(2)?;
    let binding = a.with_file_name("retained.json");
    // Only the pre-transaction ctime disagrees; do not depend on filesystem clock resolution.
    let mut stale: serde_json::Value = serde_json::from_slice(&fs::read(&binding)?)?;
    stale["installed"]["changed"][0] = json!(0);
    let before = serde_json::to_vec(&stale)?;
    fs::write(&binding, &before)?;
    assert!(chain.previous(2).is_err());
    let error = chain.update(2, FAIL)?.install().unwrap_err();
    assert!(
        format!("{error:#}").contains("Restored original"),
        "{error:#}"
    );
    assert!(
        format!("{error:#}").contains("Recovery identity changed"),
        "{error:#}"
    );
    assert_eq!(fs::read(chain.outer())?, B);
    assert!(chain.previous(2).is_err());
    assert_eq!(fs::read(binding)?, before);
    assert_eq!(fs::read(a)?, ORIGINAL);
    Ok(())
}

#[test]
fn interrupted_publication_does_not_retire_a_generation() -> Result<()> {
    let chain = Chain::new()?;
    chain.update(1, B)?.install()?;
    let a = chain.previous(2)?;
    let pending = chain.update(2, C)?;
    let dir = pending.ready.dir.path().to_owned();
    let collision = chain
        .root
        .path()
        .join(format!("e-desktop-previous-{}", pending.ready.identity.ino));
    fs::create_dir(&collision)?;
    fs::write(collision.join("user-data"), b"unrelated")?;
    assert!(pending.install().is_err());
    assert_eq!(fs::read(collision.join("user-data"))?, b"unrelated");
    assert_eq!(fs::read(chain.outer())?, C);
    assert_eq!(fs::read(dir.join("previous.AppImage"))?, B);
    assert!(dir.join("outcome.txt").is_file());
    assert_eq!(fs::read(a)?, ORIGINAL);
    Ok(())
}

#[test]
fn live_candidate_without_a_valid_receipt_keeps_both_generations_and_releases_maintenance()
-> Result<()> {
    let chain = Chain::new()?;
    chain.update(1, B)?.install()?;
    let a = chain.previous(2)?;
    let gate = chain.outer().with_extension("gate");
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        &gate,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
    )?;
    let mut pipe = fs::OpenOptions::new().read(true).write(true).open(&gate)?;
    let script = b"#!/bin/sh\ncat >/dev/null\nprintf 'invalid-acknowledgement' >&0\nread finish < \"$0.gate\"\n";
    let pending = chain.update(2, script)?;
    let state = pending.plan.state_dir.clone();
    let result = pending.install();
    writeln!(pipe, "done")?;
    let error = result.unwrap_err();
    assert!(
        error.to_string().contains("may still be running"),
        "{error:#}"
    );
    let _free = e_runtime::local_ipc::Endpoint::new(&state)?.lock_maintenance()?;
    assert_eq!(fs::read(chain.outer())?, script);
    let b = chain.previous(3)?;
    assert_eq!(fs::read(&b)?, B);
    assert!(b.with_file_name("outcome.txt").is_file());
    assert_eq!(fs::read(a)?, ORIGINAL);
    Ok(())
}

#[test]
fn rotation_refuses_untrusted_busy_or_unrelated_history_after_saving_the_new_backup() -> Result<()>
{
    for case in ["signature", "busy", "extra", "linked", "replaced"] {
        let chain = Chain::new()?;
        chain.update(1, B)?.install()?;
        let a = chain.previous(2)?;
        let dir = a.parent().unwrap();
        let file = File::open(&a)?;
        match case {
            "signature" => fs::write(dir.join("baseline.json.sig"), [0; 64])?,
            "busy" => file.try_lock_shared()?,
            "extra" => fs::write(dir.join("personal"), b"mine")?,
            "linked" => fs::hard_link(&a, chain.root.path().join("other"))?,
            "replaced" => {
                let copy = chain.root.path().join("copy");
                executable(&copy, ORIGINAL)?;
                fs::rename(copy, &a)?;
            }
            _ => unreachable!(),
        }
        if matches!(case, "signature" | "linked" | "replaced") {
            assert!(chain.previous(2).is_err(), "{case}");
        }
        assert!(chain.update(2, C)?.install().is_err(), "{case}");
        let b = chain.previous(3)?;
        assert_eq!(fs::read(&b)?, B);
        assert!(fs::read_dir(chain.root.path())?.flatten().any(|entry| {
            entry.path().join("outcome.txt").is_file() && entry.path().join("predecessor").is_file()
        }));
        assert_eq!(fs::read(&a)?, ORIGINAL);
        if case == "extra" {
            chain.update(3, B)?.install()?;
            assert_eq!(fs::read(chain.previous(4)?)?, C);
            assert!(!b.try_exists()?);
            assert_eq!(fs::read(dir.join("personal"))?, b"mine");
        }
    }
    Ok(())
}

#[test]
fn failed_handoff_restores_the_running_image_before_releasing_the_directory() -> Result<()> {
    let root = private_root();
    let (plan, ready, rx) = prepared(root.path(), FAIL)?;
    let outer = root.path().join("renamed outer image");
    let peer = files::regular(&outer)?;
    let reservation = plan.reserve_image()?;
    assert!(peer.try_lock_shared().is_err());
    drop(rx);
    assert!(
        ready
            .start(&plan, RestartMode::Update, reservation)
            .is_err()
    );
    peer.try_lock_shared()?;
    peer.unlock()?;
    assert!(peer.try_lock().is_err());
    files::directory(root.path())?.try_lock()?;
    assert_eq!(fs::read(outer)?, ORIGINAL);
    assert!(!plan.state_dir.exists());
    Ok(())
}

#[test]
fn managed_handoff_releases_only_the_authenticated_format() -> Result<()> {
    for (kind, bytes, suffix) in [
        (Package::Deb, b"debian".as_slice(), "deb"),
        (Package::Rpm, b"rpm", "rpm"),
    ] {
        let root = private_root();
        let (mut plan, mut ready, _) = prepared(root.path(), FAIL)?;
        plan.installation = Installation::Managed(kind);
        plan.handoff = None;
        ready.kind = UpdateKind::Managed(kind);
        let path = ready.dir.path().join(PAYLOAD);
        fs::write(&path, bytes)?;
        fs::set_permissions(&path, Permissions::from_mode(0o600))?;
        ready.identity = Identity::read(&path, false)?;
        let expected =
            path.with_file_name(format!("e-desktop-preview-20260201.2-linux-x64.{suffix}"));
        let (_, saved) = ready.save_package(&plan)?;
        assert_eq!(Path::new(&saved), expected);
        assert_eq!(fs::read(saved)?, bytes);
        assert!(!plan.state_dir.exists());
    }
    Ok(())
}

#[test]
fn a_concurrent_maintenance_fence_prevents_replacement() -> Result<()> {
    let root = private_root();
    let tx = pending(root.path(), FAIL)?;
    let endpoint = e_runtime::local_ipc::Endpoint::new(&tx.plan.state_dir)?;
    let _guard = endpoint.lock_maintenance()?;
    let stage = tx.ready.dir.path().to_owned();
    let error = tx.install().unwrap_err();
    assert!(
        error.to_string().contains("service maintenance"),
        "{error:#}"
    );
    assert_eq!(fs::read(root.path().join("renamed outer image"))?, ORIGINAL);
    assert_eq!(fs::read(stage.join(PAYLOAD))?, FAIL);
    Ok(())
}

#[test]
#[ignore = "requires cargo build -p e-agent --bin e-server"]
fn candidate_probe_uses_the_real_sibling_with_disposable_state() -> Result<()> {
    let root = private_root();
    let exe = std::env::current_exe()?;
    let install = exe
        .parent()
        .and_then(Path::parent)
        .context("Missing Cargo profile directory")?;
    service::probe(install, root.path())?;
    assert!(!root.path().join("probe-state").exists());
    Ok(())
}

#[test]
fn changed_baseline_identity_or_candidate_bytes_block_exchange() -> Result<()> {
    for replace_old in [true, false] {
        let root = private_root();
        let transaction = pending(root.path(), FAIL)?;
        let outer = root.path().join("renamed outer image");
        if replace_old {
            let other = root.path().join("copy");
            executable(&other, ORIGINAL)?;
            fs::rename(other, &outer)?;
        } else {
            fs::write(transaction.ready.dir.path().join(PAYLOAD), ORIGINAL)?;
        }
        let error = transaction.install().unwrap_err();
        assert!(
            error.to_string().contains("identity changed")
                || (!replace_old && error.to_string().contains("SHA-256")),
            "{error:#}"
        );
        assert_eq!(fs::read(outer)?, ORIGINAL);
    }
    Ok(())
}

#[test]
fn failed_startup_restores_only_unchanged_images_and_keeps_evidence() -> Result<()> {
    for mutate in [false, true] {
        let root = private_root();
        let script = if mutate {
            b"#!/bin/sh\nprintf changed > \"$0\"\nexit 1\n".as_slice()
        } else {
            FAIL
        };
        let transaction = pending(root.path(), script)?;
        let stage = transaction.ready.dir.path().to_owned();
        let outer = root.path().join("renamed outer image");
        let initial = Identity::read(&outer, true)?;
        let error = transaction.install().unwrap_err();
        assert!(stage.join("outcome.txt").is_file(), "{error:#}");
        if mutate {
            assert!(error.to_string().contains("unsafe rollback"), "{error:#}");
            assert_eq!(fs::read(outer)?, b"changed");
            assert_eq!(fs::read(stage.join(PAYLOAD))?, ORIGINAL);
        } else {
            assert!(
                format!("{error:#}").contains("exited before startup acknowledgement"),
                "{error:#}"
            );
            assert!(initial.matches(&File::open(&outer)?)?, "{error:#}");
            assert_eq!(fs::read(outer)?, ORIGINAL);
            assert_eq!(fs::read(stage.join(PAYLOAD))?, FAIL);
        }
    }
    Ok(())
}
