use std::{
    backtrace::Backtrace,
    fs::File,
    io::{self, Read, Write},
    panic::{self, PanicHookInfo},
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::SystemTime,
};

use sha2::{Digest, Sha256};

pub fn install(state: Option<PathBuf>) {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        // Capture before GPUI catches and resumes the unwind around a subtree.
        let trace = Backtrace::force_capture();
        let result = e_agent_store::offline::resolve_state_root(state.clone())
            .map_err(io::Error::other)
            .and_then(|root| record(&root, info, &trace));
        if let Err(error) = result {
            let _ = writeln!(io::stderr(), "Could not save desktop panic: {error}");
        }
        previous(info);
    }));
}

fn record(root: &Path, info: &PanicHookInfo<'_>, trace: &Backtrace) -> io::Result<()> {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let logs = root.join("logs");
    e_agent_store::offline::ensure_private_directory(&logs).map_err(io::Error::other)?;
    let time = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let pid = process::id();
    let seq = SERIAL.fetch_add(1, Ordering::Relaxed);
    let mut log = File::create_new(logs.join(format!("desktop-panic-{time}-{pid}-{seq}.log")))?;
    let current = thread::current();
    writeln!(
        log,
        "e-desktop {} {}-{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    )?;
    writeln!(
        log,
        "unix_ms={time} pid={pid} thread={:?} name={:?}",
        current.id(),
        current.name()
    )?;
    #[cfg(windows)]
    {
        // SAFETY: null requests the current executable's borrowed module handle.
        let base = unsafe {
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null())
        };
        writeln!(log, "image_base={base:p}")?;
    }
    writeln!(log, "{info}")?;
    log.sync_data()?;
    writeln!(log, "\nFull stack backtrace:\n{trace:#}")?;
    if let Ok(hash) = executable_hash() {
        writeln!(log, "image_sha256={hash}")?;
    }
    log.sync_all()
}

fn executable_hash() -> io::Result<String> {
    let mut exe = File::open(std::env::current_exe()?)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let n = exe.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for byte in hash.finalize() {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

#[cfg(test)]
#[test]
fn captures_original_panic_without_backtrace_env() {
    // Hooks are process-wide; exercise the installed hook in a separate test process.
    const CHILD: &str = "EAGENT_TEST_PANIC_ROOT";
    if let Some(root) = std::env::var_os(CHILD) {
        install(Some(root.into()));
        let _ = panic::catch_unwind(|| panic!("synthetic prepaint failure"));
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let output = process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "crash::captures_original_panic_without_backtrace_env",
            "--nocapture",
        ])
        .env(CHILD, &root)
        .env_remove("RUST_BACKTRACE")
        .env_remove("RUST_LIB_BACKTRACE")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let path = root
        .join("logs")
        .read_dir()
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let log = std::fs::read_to_string(path).unwrap();
    assert!(log.contains("crash.rs:") && log.contains("synthetic prepaint failure"));
    assert!(log.contains("image_sha256="));
    assert!(
        log.lines()
            .filter(|line| line.contains("0x") && line.contains(" - "))
            .count()
            > 3,
        "{log}"
    );
}
