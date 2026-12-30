//! Only native agent hosts initialize the shell path. Synchronous lookups, UI
//! renders and the service launcher must never start a shell or wait for one.
use std::{env, ffi::OsString, io, process::Stdio, time::Duration};

use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{Child, Command},
    sync::OnceCell,
    time::{timeout_at, Instant},
};

#[cfg(windows)]
mod windows;

static READY: OnceCell<OsString> = OnceCell::const_new();
const BUDGET: Duration = Duration::from_secs(2);
const PROBING: &str = "EAGENT_SHELL_PATH_PROBE";

pub(super) fn cached() -> Option<OsString> {
    READY.get().cloned()
}

/// Share one best-effort profile read across concurrent scans and launches.
pub async fn prepare_search_path() {
    if READY.get().is_none() {
        // Cancelling one catalog request must not cancel another's probe.
        let _ = tokio::spawn(READY.get_or_init(discover)).await;
    }
}

async fn discover() -> OsString {
    if env::var_os(PROBING).is_some() {
        return super::compose_path([]);
    }
    let deadline = Instant::now() + BUDGET;
    let Ok(Ok((persisted, command))) =
        timeout_at(deadline, tokio::task::spawn_blocking(bootstrap)).await
    else {
        return super::compose_path([]);
    };
    let recovered = match command {
        Some(command) => probe(command, deadline).await.ok(),
        None => None,
    };
    super::compose_path(recovered.iter().flat_map(env::split_paths).chain(persisted))
}

#[cfg(unix)]
fn bootstrap() -> (Vec<std::path::PathBuf>, Option<Command>) {
    use nix::unistd::{Uid, User};
    use std::path::PathBuf;
    let shell = env::var_os("SHELL").map(PathBuf::from).or_else(|| {
        User::from_uid(Uid::current())
            .ok()
            .flatten()
            .map(|user| user.shell)
    });
    let command = shell
        .filter(|path| super::is_executable(path))
        .map(|shell| {
            let mut cmd = Command::new(shell);
            cmd.current_dir("/")
                .env("PATH", super::ordered_path([]))
                .args(["-ilc", r#"printf '\000%s\000' "$PATH""#]);
            super::process::new_session(&mut cmd);
            cmd
        });
    (Vec::new(), command)
}

#[cfg(windows)]
use windows::bootstrap;

async fn probe(mut command: Command, deadline: Instant) -> io::Result<OsString> {
    let mut child = command
        .env(PROBING, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    #[cfg(windows)]
    let job = windows::job(&child);
    let result = timeout_at(deadline, read_path(&mut child)).await;
    if !matches!(result, Ok(Ok(_))) {
        #[cfg(unix)]
        if let Some(pid) = child.id() {
            let _ = super::process::kill_process_group(pid as i32);
        }
        #[cfg(windows)]
        windows::stop(job);
        let _ = child.start_kill();
    }
    result?
}

async fn read_path(child: &mut Child) -> io::Result<OsString> {
    // Profiles can print banners, even without a trailing newline. Only accept
    // a complete NUL-delimited value, never lines from profile output.
    let stdout = child.stdout.take().expect("piped stdout");
    let mut reader = BufReader::new(stdout).take(128 * 1024);
    let mut bytes = Vec::new();
    reader.read_until(0, &mut bytes).await?;
    bytes.clear();
    reader.read_until(0, &mut bytes).await?;
    if bytes.pop() != Some(0) || !child.wait().await?.success() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(OsString::from_vec(bytes))
    }
    #[cfg(windows)]
    String::from_utf8(bytes)
        .map(OsString::from)
        .map_err(io::Error::other)
}
