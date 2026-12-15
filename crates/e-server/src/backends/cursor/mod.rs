//! Cursor Agent ACP; native credentials, trust and tool policy remain external.

mod catalog;
mod session;
mod tools;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use e_runtime::{
    spawn_runtime, BackendId, LaunchPolicy, LaunchRequest, RuntimeError, RuntimeErrorKind,
    RuntimeFactory, RuntimeHandle,
};
use tokio::process::Command;

pub(crate) const EXECUTABLE_ENV: &str = "EAGENT_CURSOR_EXECUTABLE";
const PROVIDER: &str = "cursor";
const MISSING: &str = "Cursor Agent CLI not found; install the official Cursor Agent CLI or set EAGENT_CURSOR_EXECUTABLE to its absolute launcher path (not the Cursor IDE or Grok CLI)";
const AUTH: &str = "Cursor Agent is not authenticated. Authenticate the native Cursor CLI outside e, then try a new send; e does not open a login flow";

pub(crate) struct Factory(pub Option<PathBuf>);

impl RuntimeFactory for Factory {
    fn backend(&self) -> BackendId {
        BackendId::Cursor
    }

    fn open(&self, launch: LaunchRequest) -> Result<RuntimeHandle, RuntimeError> {
        if !launch.cwd.is_absolute() || launch.cwd.to_str().is_none() {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "Cursor requires an absolute UTF-8 workspace path",
            ));
        }
        if launch.continuation.is_some()
            || !launch.host_tools.is_empty()
            || launch.host_mcp.is_some()
            || launch.policy != LaunchPolicy::NativeDefault
        {
            return Err(error(RuntimeErrorKind::Unsupported, "Cursor supports only fresh bindings with native policy and no application host tools"));
        }
        if launch.initial_route.as_ref().is_some_and(|route| {
            route.provider != PROVIDER
                || !identity(&route.model)
                || route.reasoning_effort.is_some()
        }) {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "Cursor requires an exact Cursor model ID without a separate effort",
            ));
        }
        let executable = self
            .0
            .clone()
            .or_else(|| std::env::var_os(EXECUTABLE_ENV).map(PathBuf::from));
        if executable
            .as_deref()
            .is_some_and(|path| !valid_launcher(path))
        {
            return Err(error(RuntimeErrorKind::Rejected, "Use an absolute native Cursor Agent launcher path (cursor-agent.cmd or a native executable on Windows)"));
        }
        Ok(spawn_runtime(launch.binding, |endpoint| {
            session::run(executable, launch, endpoint)
        }))
    }
}

fn error(kind: RuntimeErrorKind, msg: &'static str) -> RuntimeError {
    RuntimeError::new(kind, msg)
}

fn identity(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn valid_launcher(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    let name = path
        .file_stem()
        .and_then(|v| v.to_str())
        .unwrap_or_default();
    if ["cursor", "grok"]
        .iter()
        .any(|other| name.eq_ignore_ascii_case(other))
    {
        return false;
    }
    #[cfg(windows)]
    {
        let ext = path
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or_default();
        ext.eq_ignore_ascii_case("exe")
            || (ext.eq_ignore_ascii_case("cmd") && name.eq_ignore_ascii_case("cursor-agent"))
    }
    #[cfg(not(windows))]
    true
}

fn discover() -> Option<PathBuf> {
    #[cfg(windows)]
    let names = ["cursor-agent.exe", "cursor-agent.cmd"];
    #[cfg(not(windows))]
    let names = ["cursor-agent"];
    let search = std::env::var_os("PATH")?;
    std::env::split_paths(&search)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|path| path.is_file())
}

async fn command(executable: Option<PathBuf>, cwd: &Path) -> Result<Command, RuntimeError> {
    let mut cmd = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || {
            let path = executable.or_else(discover)?;
            #[cfg(windows)]
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"))
            {
                return windows_package(&path);
            }
            Some(Command::new(path))
        }),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .flatten()
    .ok_or_else(|| error(RuntimeErrorKind::Transport, MISSING))?;
    super::detach_pane_context(&mut cmd);
    // The distributed Cursor CLI also recognizes the Grok Build key alias.
    cmd.env_remove("GROK_BUILD_API_KEY")
        .env_remove("XAI_API_KEY")
        .arg("acp")
        .current_dir(cwd);
    Ok(cmd)
}

#[cfg(windows)]
fn windows_package(launcher: &Path) -> Option<Command> {
    // Use the entry point of the official Windows package, not the installer
    // shim (which may promote updates or redirect to a different CLI).
    if !launcher.is_file() {
        return None;
    }
    let parent = launcher.parent()?;
    let package = |dir: &Path| {
        if !dir.join("cursor-agent.cmd").is_file() {
            return None;
        }
        let node = dir.join("node.exe");
        let entry = dir.join("index.js");
        if !node.is_file() || !entry.is_file() {
            return None;
        }
        let mut cmd = Command::new(node);
        cmd.arg(entry).env("CURSOR_INVOKED_AS", "cursor-agent");
        Some(cmd)
    };
    if let Some(cmd) = package(parent) {
        return Some(cmd);
    }
    let mut selected = None;
    for (i, entry) in std::fs::read_dir(parent.join("versions")).ok()?.enumerate() {
        if i >= 128 {
            return None;
        }
        let entry = entry.ok()?;
        let name = entry.file_name();
        let Some(key) = name.to_str().and_then(version_key) else {
            continue;
        };
        if selected.as_ref().is_none_or(|(best, _)| key > *best) {
            selected = Some((key, entry.path()));
        }
    }
    package(&selected?.1)
}

#[cfg(windows)]
fn version_key(name: &str) -> Option<[u16; 6]> {
    let (date, suffix) = name.split_once('-')?;
    let (time, commit) = suffix.rsplit_once('-').unwrap_or(("", suffix));
    if commit.is_empty() || !commit.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let triple = |s: &str, sep| {
        let mut parts = s.split(sep);
        let a = parts.next()?.parse().ok()?;
        let b = parts.next()?.parse().ok()?;
        let c = parts.next()?.parse().ok()?;
        parts.next().is_none().then_some((a, b, c))
    };
    let (year, month, day) = triple(date, '.')?;
    let (hours, min, sec) = if time.is_empty() {
        (0, 0, 0)
    } else {
        triple(time, '-')?
    };
    Some([year, month, day, hours, min, sec])
}
