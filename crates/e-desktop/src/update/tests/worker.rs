use super::*;
use crate::update::manifest::{CRT, SERVICE, tests::Bundle};
use e_runtime::local_ipc::Endpoint;
use std::process::Stdio;
use tempfile::tempdir;

fn transaction<'a>(
    root: &'a Path,
    stage: &'a Path,
    old: &'a Bundle,
    new: &'a Bundle,
    plan: &UpgradePlan,
) -> Result<Transaction<'a>> {
    old.write_files(root, old.all_files())?;
    new.write_files(&stage.join(NEXT), &plan.files)?;
    Ok(Transaction {
        install: root,
        stage,
        old: &old.manifest,
        new: &new.manifest,
    })
}

fn ensure_installed(path: &Path, bundle: &Bundle, missing: Option<&str>) -> Result<()> {
    for (name, bytes) in &bundle.contents {
        if Some(name.as_str()) == missing {
            assert!(!path.join(name).exists(), "{name} was not removed");
        } else {
            assert_eq!(&fs::read(path.join(name))?, bytes, "{name}");
        }
    }
    Ok(())
}

#[test]
fn replaces_changed_binaries_and_adds_missing_licenses_from_the_bundle() -> Result<()> {
    let root = tempdir()?;
    let stage = root.path().join("stage");
    let old = Bundle::baseline();
    let missing = "licenses/LICENSE-MIT";
    let new = old.candidate(
        1,
        &[
            (DESKTOP, b"desktop next"),
            (SERVICE, b"server next"),
            (missing, b"license next"),
        ],
    );
    let plan = new.plan_from(&old)?;
    let tx = transaction(root.path(), &stage, &old, &new, &plan)?;
    fs::remove_file(root.path().join(missing))?;
    tx.apply(&plan.files).map_err(|failure| failure.error)?;
    ensure_installed(root.path(), &new, None)
}

#[test]
fn locked_install_target_aborts_before_any_replacement() -> Result<()> {
    let root = tempdir()?;
    let stage = root.path().join("stage");
    let old = Bundle::baseline();
    let new = old.candidate(1, &[(DESKTOP, b"desktop next"), ("e.exe", b"cli next")]);
    let plan = new.plan_from(&old)?;
    let tx = transaction(root.path(), &stage, &old, &new, &plan)?;
    let locked = files::open_regular(&root.path().join("e.exe"))?;
    let failure = tx
        .apply(&plan.files)
        .err()
        .context("install should abort")?;
    assert!(failure.can_restart);
    assert!(failure.error.to_string().contains("e.exe"));
    assert!(!stage.join(BACKUP).exists());
    drop(locked);
    ensure_installed(root.path(), &old, None)
}

#[test]
fn a_rename_failure_restores_replaced_files_and_removes_new_files() -> Result<()> {
    let root = tempdir()?;
    let stage = root.path().join("stage");
    let old = Bundle::baseline();
    let missing = "licenses/LICENSE-MIT";
    let new = old.candidate(
        1,
        &[
            (DESKTOP, b"desktop next"),
            (SERVICE, b"server next"),
            (missing, b"license next"),
        ],
    );
    let plan = new.plan_from(&old)?;
    let tx = transaction(root.path(), &stage, &old, &new, &plan)?;
    fs::remove_file(root.path().join(missing))?;
    let last = plan.files.last().unwrap();
    let _locked = files::open_regular(&stage.join(NEXT).join(last))?;
    let failure = tx.apply(&plan.files).err().context("swap should fail")?;
    assert!(failure.can_restart);
    assert!(failure.error.to_string().contains(last));
    assert!(
        !stage.join(NEXT).join(DESKTOP).exists(),
        "Desktop rename should have happened before the failure"
    );
    ensure_installed(root.path(), &old, Some(missing))
}

#[test]
fn startup_failure_restores_all_changed_files() -> Result<()> {
    let root = tempdir()?;
    let stage = root.path().join("stage");
    let old = Bundle::baseline();
    let new = old.candidate(2, &[(DESKTOP, b"desktop next"), (SERVICE, b"server next")]);
    let plan = new.plan_from(&old)?;
    let tx = transaction(root.path(), &stage, &old, &new, &plan)?;
    tx.apply(&plan.files).map_err(|failure| failure.error)?;
    let shell = PathBuf::from(std::env::var_os("SystemRoot").context("Missing SystemRoot")?)
        .join("System32")
        .join("cmd.exe");
    let child = Command::new(shell).args(["/D", "/C", "exit 42"]).spawn()?;
    assert!(
        matches!(wait_for_startup(&stage, child)?, Startup::Exited(exit) if exit.code() == Some(42))
    );
    rollback_startup(&tx, &plan.files)?;
    ensure_installed(root.path(), &old, None)
}

#[test]
#[ignore = "requires a real sibling e-server built with cargo build -p e-agent --bin e-server"]
fn crashed_probe_parent_releases_candidate_image_before_rollback() -> Result<()> {
    if let Some(install) = std::env::var_os("E_UPDATE_TEST_INSTALL") {
        return probe_parent_fixture(PathBuf::from(install));
    }
    let root = tempdir()?;
    let stage = root.path().join("stage");
    let this = std::env::current_exe()?;
    let alternate = std::env::var_os("E_UPDATE_TEST_CANDIDATE_SERVER");
    let server = if let Some(path) = &alternate {
        PathBuf::from(path)
    } else {
        this.parent()
            .and_then(Path::parent)
            .context("Expected a Cargo test executable")?
            .join(SERVICE)
    };
    let old = Bundle::baseline();
    let mut new = old.candidate(
        2,
        &[
            (DESKTOP, b"desktop next"),
            (
                SERVICE,
                &fs::read(&server).with_context(|| format!("Build {} first", server.display()))?,
            ),
        ],
    );
    if alternate.is_some() {
        new.bump_protocol();
    }
    let plan = new.plan_from(&old)?;
    let tx = transaction(root.path(), &stage, &old, &new, &plan)?;
    // The real test service must load its normal CRT, not the synthetic fixture file.
    fs::remove_file(root.path().join(CRT))?;
    let state = root.path().join("canonical-state");
    let maintenance = service::acquire_maintenance_and_stop(&state, root.path())?;
    tx.apply(&plan.files).map_err(|failure| failure.error)?;
    let probe = service::probe(root.path(), &stage);
    if alternate.is_some() {
        assert!(format!("{:#}", probe.unwrap_err()).contains("incompatible session protocol"));
    } else {
        probe?;
    }
    assert!(!stage.join("probe-state").exists());
    let child = Command::new(this)
        .args([
            "--exact",
            "update::worker::tests::crashed_probe_parent_releases_candidate_image_before_rollback",
            "--ignored",
            "--nocapture",
        ])
        .env("E_UPDATE_TEST_INSTALL", root.path())
        .spawn()?;
    assert!(
        matches!(wait_for_startup(&stage, child)?, Startup::Exited(exit) if exit.code() == Some(42))
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let canonical = Endpoint::new(&state)?;
    let _entered = runtime.enter();
    assert_eq!(
        canonical
            .listen()
            .err()
            .context("canonical endpoint should remain fenced")?
            .kind(),
        io::ErrorKind::WouldBlock
    );
    rollback_startup(&tx, &plan.files)?;
    ensure_installed(root.path(), &old, Some(CRT))?;
    drop(maintenance);
    let _listener = canonical.listen()?;
    Ok(())
}

fn probe_parent_fixture(install: PathBuf) -> Result<()> {
    let state = install.join("stage/probe-state");
    let mut child = Command::new(install.join(SERVICE))
        .arg("--state-dir")
        .arg(&state)
        .arg("--update-probe")
        .stdin(Stdio::piped())
        .spawn()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let endpoint = Endpoint::new(&state)?;
        let incompatible = std::env::var_os("E_UPDATE_TEST_CANDIDATE_SERVER").is_some();
        loop {
            match endpoint.connect().await {
                Ok(_) if !incompatible => std::process::exit(42),
                Err(error)
                    if incompatible
                        && error.to_string().contains("incompatible session protocol") =>
                {
                    // The process exits after the incompatible probe has bound, without sending shutdown.
                    std::process::exit(42);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound
                            | io::ErrorKind::ConnectionRefused
                            | io::ErrorKind::WouldBlock
                    ) => {}
                result => anyhow::bail!("Unexpected probe negotiation: {:?}", result.err()),
            }
            ensure!(child.try_wait()?.is_none(), "probe exited before binding");
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
}
