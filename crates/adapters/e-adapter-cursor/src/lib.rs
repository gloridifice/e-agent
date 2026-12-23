//! Cursor Agent ACP; native credentials, trust and tool policy remain external.

mod catalog;
mod discovery;
mod profile;
mod session;
pub use discovery::discover_models;
mod tools;
mod trust;
mod wire;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use e_runtime::{
    spawn_dispatch_runtime, spawn_runtime, LaunchPolicy, LaunchRequest, RuntimeError,
    RuntimeErrorKind, RuntimeHandle,
};
use tokio::{process::Command, sync::oneshot};

use e_agent_acp::{ProcessError, Transport};
use profile::Profile;
pub use session::MAX_PROMPT_TEXT;
pub use trust::{Retry, SelectedWorkspace, TrustProof};

pub(crate) const EXECUTABLE_ENV: &str = "EAGENT_CURSOR_EXECUTABLE";
const PROVIDER: &str = "cursor";
const MISSING: &str = "Cursor Agent CLI not found; install the official Cursor Agent CLI or set EAGENT_CURSOR_EXECUTABLE to its absolute launcher path (not the Cursor IDE or Grok CLI)";
const AUTH: &str = "Cursor Agent is not authenticated. Authenticate the native Cursor CLI outside e, then try a new send; e does not open a login flow";

pub fn open(
    executable: Option<PathBuf>,
    launch: LaunchRequest,
) -> Result<(RuntimeHandle, oneshot::Receiver<Retry>), RuntimeError> {
    open_with_parent::<()>(executable, launch, None)
}

pub fn open_with_parent<T: Send + Sync + 'static>(
    executable: Option<PathBuf>,
    launch: LaunchRequest,
    parent: Option<e_agent_adapter::mcp::ParentMcp<T>>,
) -> Result<(RuntimeHandle, oneshot::Receiver<Retry>), RuntimeError> {
    open_binding(executable, launch, parent, false)
}

/// Stage 3 entry point. The receiver must reduce complete operation batches.
pub fn open_dispatch(
    executable: Option<PathBuf>,
    launch: LaunchRequest,
) -> Result<(RuntimeHandle, oneshot::Receiver<Retry>), RuntimeError> {
    open_dispatch_with_parent::<()>(executable, launch, None)
}

pub fn open_dispatch_with_parent<T: Send + Sync + 'static>(
    executable: Option<PathBuf>,
    launch: LaunchRequest,
    parent: Option<e_agent_adapter::mcp::ParentMcp<T>>,
) -> Result<(RuntimeHandle, oneshot::Receiver<Retry>), RuntimeError> {
    open_binding(executable, launch, parent, true)
}

fn open_binding<T: Send + Sync + 'static>(
    executable: Option<PathBuf>,
    launch: LaunchRequest,
    parent: Option<e_agent_adapter::mcp::ParentMcp<T>>,
    dispatch: bool,
) -> Result<(RuntimeHandle, oneshot::Receiver<Retry>), RuntimeError> {
    if !launch.cwd.is_absolute() || launch.cwd.to_str().is_none() {
        return Err(error(
            RuntimeErrorKind::Rejected,
            "Cursor requires an absolute UTF-8 workspace path",
        ));
    }
    if launch.continuation.is_some()
        || !launch.host_tools.is_empty()
        || launch.host_mcp.is_some()
        || launch
            .execution
            .enforcement(e_runtime::BackendId::Cursor)
            .is_none()
        || !matches!(launch.policy, LaunchPolicy::NativeDefault)
    {
        return Err(error(
            RuntimeErrorKind::Unsupported,
            "Cursor supports only fresh bindings with native policy and no application host tools",
        ));
    }
    if launch.initial_route.as_ref().is_some_and(|route| {
        route.provider != PROVIDER
            || !identity(&route.model)
            || route
                .reasoning_effort
                .as_deref()
                .is_some_and(|value| !identity(value))
    }) {
        return Err(error(
            RuntimeErrorKind::Rejected,
            "Cursor requires an exact Cursor model ID and, if specified, a native reasoning value",
        ));
    }
    let executable = configured_launcher(executable)?;
    let (review, retry) = oneshot::channel();
    let worker = if dispatch {
        let manifest = session::live::manifest()?;
        spawn_dispatch_runtime(launch.binding, |endpoint| {
            session::run(
                executable,
                launch,
                review,
                session::Endpoint::Dispatch(endpoint, manifest),
                parent,
            )
        })
    } else {
        spawn_runtime(launch.binding, |endpoint| {
            session::run(
                executable,
                launch,
                review,
                session::Endpoint::Legacy(endpoint),
                parent,
            )
        })
    };
    Ok((worker, retry))
}

pub fn cli_available() -> bool {
    configured_launcher(None)
        .ok()
        .and_then(Launcher::resolve)
        .is_some_and(|launcher| launcher.files().all(Path::is_file))
}

fn configured_launcher(executable: Option<PathBuf>) -> Result<Option<PathBuf>, RuntimeError> {
    let executable = executable.or_else(|| std::env::var_os(EXECUTABLE_ENV).map(PathBuf::from));
    if executable
        .as_deref()
        .is_some_and(|path| !valid_launcher(path))
    {
        return Err(error(RuntimeErrorKind::Rejected, "Use an absolute native Cursor Agent launcher path (cursor-agent.cmd or a native executable on Windows)"));
    }
    Ok(executable)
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
    return std::env::split_paths(&e_runtime::platform::search_path())
        .flat_map(|dir| ["cursor-agent.exe", "cursor-agent.cmd"].map(|name| dir.join(name)))
        .find(|path| path.is_file());
    #[cfg(not(windows))]
    e_runtime::platform::find_executable("cursor-agent")
}

#[derive(Clone, PartialEq, Eq)]
struct Launcher {
    locator: PathBuf,
    program: PathBuf,
    package: Option<Package>,
}

#[derive(Clone, PartialEq, Eq)]
struct Package {
    launcher: PathBuf,
    entry: PathBuf,
}

impl Launcher {
    fn resolve(executable: Option<PathBuf>) -> Option<Self> {
        let path = match executable {
            Some(path) => e_runtime::platform::is_executable(&path).then_some(path)?,
            None => discover()?,
        };
        #[cfg(windows)]
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"))
        {
            return windows_package(&path);
        }
        Some(Self {
            locator: path.clone(),
            program: path,
            package: None,
        })
    }

    fn files(&self) -> impl Iterator<Item = &Path> {
        std::iter::once(self.locator.as_path())
            .chain(std::iter::once(self.program.as_path()).filter(|p| *p != self.locator))
            .chain(
                self.package
                    .iter()
                    .flat_map(|package| [package.launcher.as_path(), package.entry.as_path()]),
            )
    }

    fn base_command(&self, cwd: &Path) -> Command {
        let mut cmd = e_runtime::background_process::async_command(&self.program);
        if let Some(package) = &self.package {
            cmd.arg(&package.entry)
                .env("CURSOR_INVOKED_AS", "cursor-agent");
        }
        e_agent_adapter::process::detach_pane_context(&mut cmd);
        cmd.env_remove("GROK_BUILD_API_KEY")
            .env_remove("XAI_API_KEY")
            .current_dir(cwd);
        cmd
    }

    fn command(&self, cwd: &Path, trust: bool, profile: &Profile) -> Command {
        let mut cmd = self.base_command(cwd);
        profile.configure(&mut cmd);
        if trust {
            cmd.arg("--trust");
        }
        cmd.arg("acp");
        cmd
    }
}

async fn setup(
    executable: Option<PathBuf>,
    cwd: PathBuf,
) -> Result<(Launcher, Option<trust::Target>), RuntimeError> {
    tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || {
            let launcher = Launcher::resolve(executable)?;
            let target = trust::Target::capture(&cwd, &launcher);
            Some((launcher, target))
        }),
    )
    .await
    .map_err(|_| {
        error(
            RuntimeErrorKind::Transport,
            "Timed out checking the Cursor Agent launcher",
        )
    })?
    .map_err(|_| {
        error(
            RuntimeErrorKind::Transport,
            "Could not check the Cursor Agent launcher",
        )
    })?
    .ok_or_else(|| error(RuntimeErrorKind::Transport, MISSING))
}

fn spawn(cmd: Command) -> Result<Transport, RuntimeError> {
    Transport::spawn(cmd, "Cursor", 8 * 1024 * 1024).map_err(|failure| match failure {
        ProcessError::Spawn(io) if io.kind() == std::io::ErrorKind::NotFound => {
            error(RuntimeErrorKind::Transport, MISSING)
        }
        ProcessError::Spawn(_) => error(
            RuntimeErrorKind::Transport,
            "Cannot start Cursor Agent; verify the installed launcher and local execution policy",
        ),
        ProcessError::Own(_) => error(
            RuntimeErrorKind::CleanupUnconfirmed,
            "Could not establish ownership of the Cursor Agent process tree",
        ),
    })
}

async fn close(transport: Transport) -> Result<(), RuntimeError> {
    transport.close().await.map_err(|_| {
        error(
            RuntimeErrorKind::CleanupUnconfirmed,
            "Cursor Agent process cleanup could not be verified",
        )
    })
}

#[cfg(windows)]
fn windows_package(launcher: &Path) -> Option<Launcher> {
    // Use the entry point of the official Windows package, not the installer
    // shim (which may promote updates or redirect to a different CLI).
    if !launcher.is_file() {
        return None;
    }
    let parent = launcher.parent()?;
    let package = |dir: &Path| {
        let package_launcher = dir.join("cursor-agent.cmd");
        let node = dir.join("node.exe");
        let entry = dir.join("index.js");
        if !package_launcher.is_file() || !node.is_file() || !entry.is_file() {
            return None;
        }
        Some(Launcher {
            locator: launcher.to_owned(),
            program: node,
            package: Some(Package {
                launcher: package_launcher,
                entry,
            }),
        })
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

pub const PERMISSION_HANDLER: &dyn e_agent_adapter::permission::Handler =
    &e_agent_acp::permission::Acp;
