//! Pi RPC child-process lifecycle and bounded stdio channels.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

#[cfg(unix)]
use e_runtime::platform::process::{child_exit_success, confirm_group_stop, kill_process_group};
use e_runtime::{BackendId, ExecutionBoundary, RuntimeError, RuntimeErrorKind};
use tokio::{io::AsyncReadExt, process::Child, sync::mpsc};

use super::{
    framing::{JsonlDecoder, DEFAULT_MAX_RECORD_BYTES},
    protocol::{RpcCommand, RpcRecord},
};

const CHANNEL_CAPACITY: usize = 256;
const STDERR_TAIL_BYTES: usize = 32 * 1024;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectTrust {
    Native,
    Approve,
    Reject,
}

const APP_BRIDGE_URL: &str = "EAGENT_APP_BRIDGE_URL";
const APP_BRIDGE_TOKEN: &str = "EAGENT_APP_BRIDGE_TOKEN";
const APP_BRIDGE_SCOPE: &str = "EAGENT_APP_BRIDGE_SCOPE";
const APP_BRIDGE_TARGETS: &str = "EAGENT_APP_BRIDGE_TARGETS";
const MODEL_ALIASES_FILE: &str = "EAGENT_MODEL_ALIASES_FILE";

#[derive(Clone)]
pub struct PiAppBridge {
    url: String,
    token: String,
    shared_parent: bool,
    targets: Vec<&'static str>,
}

impl PiAppBridge {
    pub fn with_targets(
        url: String,
        token: String,
        shared_parent: bool,
        targets: Vec<&'static str>,
    ) -> Self {
        Self {
            url,
            token,
            shared_parent,
            targets,
        }
    }
}

impl std::fmt::Debug for PiAppBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PiAppBridge { .. }")
    }
}

#[derive(Debug, Clone)]
pub struct PiLaunchOptions {
    pub execution: ExecutionBoundary,
    pub cwd: PathBuf,
    pub session: Option<String>,
    pub session_dir: Option<PathBuf>,
    pub initial_route: Option<e_runtime::agent::ModelSelection>,
    pub trust: ProjectTrust,
    pub executable: String,
    /// Optional executable prefix arguments, primarily for wrappers.
    pub executable_args: Vec<String>,
    /// Explicit Pi extension assets owned by this host process.
    pub extension_paths: Vec<PathBuf>,
    pub model_aliases_file: Option<PathBuf>,
    pub app_bridge: Option<PiAppBridge>,
    pub system_guidance: Vec<String>,
    pub shared_extension_ui: bool,
    pub delegated_child: bool,
}

impl PiLaunchOptions {
    pub fn for_cwd(cwd: impl Into<PathBuf>) -> Self {
        Self {
            execution: ExecutionBoundary::Native,
            cwd: cwd.into(),
            session: None,
            session_dir: None,
            initial_route: None,
            trust: ProjectTrust::Native,
            executable: std::env::var("EAGENT_PI_EXECUTABLE").unwrap_or_else(|_| "pi".into()),
            executable_args: Vec::new(),
            extension_paths: Vec::new(),
            model_aliases_file: None,
            app_bridge: None,
            system_guidance: Vec::new(),
            shared_extension_ui: false,
            delegated_child: false,
        }
    }

    pub fn locate_executable(&self) -> Option<PathBuf> {
        #[cfg(windows)]
        return resolve_windows_executable(&self.executable, &e_runtime::platform::search_path());
        #[cfg(not(windows))]
        e_runtime::platform::find_executable(&self.executable)
    }

    pub(super) fn validate_execution(&self) -> Result<(), RuntimeError> {
        if self.execution.enforcement(BackendId::Pi).is_none() {
            return Err(RuntimeError::new(
                RuntimeErrorKind::Unsupported,
                "Pi cannot enforce workspace write",
            ));
        }
        if self.execution == ExecutionBoundary::ReadOnly
            && (self.session.is_some()
                || self.executable_args.iter().any(|arg| arg.starts_with('-'))
                || !self.extension_paths.is_empty()
                || self.app_bridge.is_some()
                || self.model_aliases_file.is_some()
                || !self.system_guidance.is_empty()
                || self.initial_route.as_ref().is_some_and(|route| {
                    [&route.provider, &route.model]
                        .into_iter()
                        .chain(route.reasoning_effort.iter())
                        .any(|arg| arg.starts_with('-'))
                }))
        {
            return Err(RuntimeError::new(
                RuntimeErrorKind::Rejected,
                "Read-only Pi requires a fresh session, a valid route and no host resources",
            ));
        }
        Ok(())
    }

    pub fn args(&self, system_prompt_file: Option<&Path>) -> Vec<String> {
        let mut args = vec!["--mode".into(), "rpc".into()];
        if self.execution != ExecutionBoundary::Native {
            args.extend(
                [
                    "--no-approve",
                    "--no-extensions",
                    "--no-mcp",
                    "--no-prompt-templates",
                    "--no-themes",
                    "--no-skills",
                    "--no-context-files",
                    "--offline",
                    "--tools",
                    "read,grep,find,ls",
                ]
                .map(String::from),
            );
        } else {
            match self.trust {
                ProjectTrust::Native => {}
                ProjectTrust::Approve => args.push("--approve".into()),
                ProjectTrust::Reject => args.push("--no-approve".into()),
            }
        }
        if self.delegated_child || self.execution != ExecutionBoundary::Native {
            args.push("--no-session".into());
        } else {
            if let Some(dir) = &self.session_dir {
                args.extend(["--session-dir".into(), dir.to_string_lossy().into_owned()]);
            }
            if let Some(session) = &self.session {
                args.extend(["--session".into(), session.clone()]);
            }
        }
        if let Some(route) = &self.initial_route {
            args.extend([
                "--provider".into(),
                route.provider.clone(),
                "--model".into(),
                route.model.clone(),
            ]);
            if let Some(effort) = &route.reasoning_effort {
                args.extend(["--thinking".into(), effort.clone()]);
            }
        }
        if self.execution != ExecutionBoundary::Native {
            return args;
        }
        for extension in &self.extension_paths {
            args.extend([
                "--extension".into(),
                extension.to_string_lossy().into_owned(),
            ]);
        }
        if let Some(path) = system_prompt_file {
            args.extend([
                "--append-system-prompt".into(),
                path.to_string_lossy().into_owned(),
            ]);
        }
        args
    }
}

#[derive(Debug)]
pub enum PiProcessEvent {
    Record(RpcRecord),
    Fatal(String),
    Eof,
}

pub(crate) type Outbound = (RpcCommand, Option<e_agent_adapter::writer::WriteTicket>);

pub struct PiProcess {
    child: Option<Child>,
    #[cfg(unix)]
    exit_signal: tokio::signal::unix::Signal,
    #[cfg(unix)]
    cleanup_failed: bool,
    outbound: mpsc::Sender<Outbound>,
    inbound: mpsc::Receiver<PiProcessEvent>,
    stderr_tail: Arc<Mutex<VecDeque<u8>>>,
    stderr_task: tokio::task::JoinHandle<()>,
    guidance_dir: Option<tempfile::TempDir>,
}

pub(crate) async fn launch_command(
    options: &PiLaunchOptions,
) -> anyhow::Result<(tokio::process::Command, Option<tempfile::TempDir>)> {
    options.validate_execution()?;
    let guidance = if options.system_guidance.is_empty() {
        None
    } else {
        let text = options.system_guidance.join("\n\n");
        Some(tokio::task::spawn_blocking(move || materialize_guidance(&text)).await??)
    };
    let args = options.args(guidance.as_ref().map(|(_, path)| path.as_path()));
    let guidance_dir = guidance.map(|(dir, _)| dir);
    let executable = options.locate_executable().ok_or_else(|| {
        anyhow::anyhow!(
            "Pi executable not found; install Pi or configure --pi or EAGENT_PI_EXECUTABLE"
        )
    })?;
    let mut command = e_runtime::background_process::async_command(&executable);
    e_agent_adapter::process::detach_pane_context(&mut command);
    command
        .args(&options.executable_args)
        .args(args)
        .current_dir(&options.cwd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    command
        .env_remove(APP_BRIDGE_URL)
        .env_remove(APP_BRIDGE_TOKEN)
        .env_remove(APP_BRIDGE_SCOPE)
        .env_remove(APP_BRIDGE_TARGETS)
        .env_remove(MODEL_ALIASES_FILE)
        // Stale parent environments must not pass retired bridge credentials to tools.
        .env_remove("PIE_APP_BRIDGE_URL")
        .env_remove("PIE_APP_BRIDGE_TOKEN")
        .env_remove("PIE_MODEL_ALIASES_FILE");
    if let Some(bridge) = &options.app_bridge {
        command
            .env(APP_BRIDGE_URL, &bridge.url)
            .env(APP_BRIDGE_TOKEN, &bridge.token)
            .env(APP_BRIDGE_TARGETS, serde_json::to_string(&bridge.targets)?);
        if bridge.shared_parent {
            command.env(APP_BRIDGE_SCOPE, "shared-parent");
        }
    }
    if let Some(path) = &options.model_aliases_file {
        command.env(MODEL_ALIASES_FILE, path);
    }
    Ok((command, guidance_dir))
}

impl PiProcess {
    pub async fn spawn(options: &PiLaunchOptions) -> anyhow::Result<Self> {
        let (mut command, guidance_dir) = launch_command(options).await?;
        #[cfg(unix)]
        let exit_signal = {
            use tokio::signal::unix::{signal, SignalKind};
            command.process_group(0);
            signal(SignalKind::child())?
        };
        let executable = command
            .as_std()
            .get_program()
            .to_string_lossy()
            .into_owned();
        let mut child = command.spawn().map_err(|error| {
            anyhow::anyhow!(
                "cannot start Pi RPC with `{}` (resolved as `{executable}`): {error}. Install @earendil-works/pi-coding-agent and ensure its bin directory is on PATH",
                options.executable
            )
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("Pi RPC stdin was not captured"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("Pi RPC stdout was not captured"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| anyhow::anyhow!("Pi RPC stderr was not captured"))?;

        let (outbound, outbound_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let (inbound_tx, inbound) = mpsc::channel(CHANNEL_CAPACITY);
        let stderr_tail = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_TAIL_BYTES)));

        tokio::spawn(write_loop(stdin, outbound_rx, inbound_tx.clone()));
        tokio::spawn(read_loop(stdout, inbound_tx));
        let stderr_task = tokio::spawn(stderr_loop(stderr, Arc::clone(&stderr_tail)));

        Ok(Self {
            child: Some(child),
            #[cfg(unix)]
            exit_signal,
            #[cfg(unix)]
            cleanup_failed: false,
            outbound,
            inbound,
            stderr_tail,
            stderr_task,
            guidance_dir,
        })
    }

    pub(crate) fn sender(&self) -> mpsc::Sender<Outbound> {
        self.outbound.clone()
    }

    pub async fn send(&self, command: RpcCommand) -> Result<(), String> {
        self.outbound
            .send((command, None))
            .await
            .map_err(|_| "Pi RPC stdin channel closed".into())
    }

    pub async fn recv(&mut self) -> Option<PiProcessEvent> {
        // Descendants can hold stdout open after the launcher exits. Stop them
        // on SIGCHLD, then drain the reader's buffered records through EOF.
        #[cfg(unix)]
        while self.child.as_ref().and_then(Child::id).is_some() {
            tokio::select! {
                event = self.inbound.recv() => return event,
                _ = self.exit_signal.recv() => {
                    if let Err(error) = self.try_exit() {
                        return Some(PiProcessEvent::Fatal(format!("Pi RPC cleanup: {error}")));
                    }
                }
            }
        }
        self.inbound.recv().await
    }

    pub fn stderr_tail(&self) -> String {
        let bytes = self
            .stderr_tail
            .lock()
            .unwrap()
            .iter()
            .copied()
            .collect::<Vec<u8>>();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    pub fn try_exit(&mut self) -> Result<Option<std::process::ExitStatus>, std::io::Error> {
        let Some(child) = &mut self.child else {
            return Ok(None);
        };
        #[cfg(unix)]
        if let Some(pid) = child.id() {
            if child_exit_success(pid)?.is_none() {
                return Ok(None);
            }
            // Keep the leader waitable until after signalling: reaping frees its PID.
            let stopped = kill_process_group(pid as i32);
            let status = child.try_wait()?;
            if let Err(error) = confirm_group_stop(pid as i32, stopped) {
                self.cleanup_failed = true;
                return Err(error);
            }
            return Ok(status);
        }
        child.try_wait()
    }

    pub(super) async fn exit_error(&mut self) -> String {
        // Stdout EOF can beat both launcher exit and the last stderr read.
        let _ = tokio::time::timeout(Duration::from_millis(250), async {
            #[cfg(unix)]
            while self.child.is_some() && matches!(self.try_exit(), Ok(None)) {
                self.exit_signal.recv().await;
            }
            #[cfg(not(unix))]
            if let Some(child) = &mut self.child {
                let _ = child.wait().await;
            }
            let _ = (&mut self.stderr_task).await;
        })
        .await;
        let summary = match self.try_exit() {
            Ok(Some(status)) => format!("Pi RPC exited ({status})"),
            _ => "Pi RPC stdout closed before exit was confirmed".to_owned(),
        };
        let stderr = self.stderr_tail();
        let diagnostics = stderr
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("Warning: "));
        if let Some(error) = diagnostics.clone().rev().find(|line| {
            line.split_once(':')
                .is_some_and(|(kind, _)| kind.ends_with("Error") || kind.contains("Error ["))
        }) {
            return format!("{summary}: {error}");
        }
        let detail = diagnostics.collect::<Vec<_>>().join("\n");
        if detail.is_empty() {
            summary
        } else {
            format!("{summary}: {detail}")
        }
    }

    pub async fn shutdown(&mut self) {
        self.shutdown_confirmed().await;
    }

    pub(crate) async fn shutdown_confirmed(&mut self) -> bool {
        let terminated = match self.child.take() {
            Some(child) => terminate(child).await,
            None => true,
        };
        self.guidance_dir.take();
        #[cfg(unix)]
        let terminated = terminated && !self.cleanup_failed;
        terminated
    }
}

fn materialize_guidance(text: &str) -> std::io::Result<(tempfile::TempDir, PathBuf)> {
    use std::io::Write;

    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder.prefix("e-agent-pi-").tempdir()?;
    let path = dir.path().join("e-agent-orchestration.md");
    let mut file = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        file.mode(0o600);
    }
    file.write(true)
        .create_new(true)
        .open(&path)?
        .write_all(text.as_bytes())?;
    Ok((dir, path))
}

impl Drop for PiProcess {
    fn drop(&mut self) {
        let Some(child) = self.child.take() else {
            return;
        };
        let cleanup = terminate(child);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let guidance_dir = self.guidance_dir.take();
            runtime.spawn(async move {
                cleanup.await;
                drop(guidance_dir);
            });
        }
    }
}

fn terminate(mut child: Child) -> impl std::future::Future<Output = bool> {
    // Signal synchronously even when Drop runs during runtime teardown.
    #[cfg(unix)]
    let stopped = child
        .id()
        .map(|pid| (pid as i32, kill_process_group(pid as i32)));
    async move {
        #[cfg(windows)]
        if child.try_wait().ok().flatten().is_none() {
            if let Some(pid) = child.id() {
                let mut kill = e_runtime::background_process::async_command("taskkill.exe");
                kill.args(["/PID", &pid.to_string(), "/T", "/F"])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .kill_on_drop(true);
                let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, kill.status()).await;
            }
        }
        let _ = child.start_kill();
        let reaped = matches!(
            tokio::time::timeout(SHUTDOWN_TIMEOUT, child.wait()).await,
            Ok(Ok(_))
        );
        #[cfg(unix)]
        let reaped =
            reaped && stopped.is_none_or(|(pid, result)| confirm_group_stop(pid, result).is_ok());
        reaped
    }
}

async fn write_loop(
    stdin: tokio::process::ChildStdin,
    mut commands: mpsc::Receiver<Outbound>,
    events: mpsc::Sender<PiProcessEvent>,
) {
    let mut writer = e_agent_adapter::writer::FrameWriter::new(stdin);
    while let Some((command, ticket)) = commands.recv().await {
        let mut wire = match serde_json::to_vec(&command) {
            Ok(wire) => wire,
            Err(error) => {
                let _ = events
                    .send(PiProcessEvent::Fatal(format!(
                        "cannot encode Pi RPC command: {error}"
                    )))
                    .await;
                return;
            }
        };
        wire.push(b'\n');
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let written = match writer.stage(wire, deadline, ticket) {
            Ok(()) => writer.finish().await,
            Err(error) => Err(error),
        };
        if let Err(error) = written {
            let _ = events
                .send(PiProcessEvent::Fatal(format!(
                    "cannot write Pi RPC stdin: {error}"
                )))
                .await;
            return;
        }
    }
}

async fn read_loop(mut stdout: tokio::process::ChildStdout, events: mpsc::Sender<PiProcessEvent>) {
    let mut decoder = JsonlDecoder::new(DEFAULT_MAX_RECORD_BYTES);
    let mut buffer = [0_u8; 8192];
    loop {
        match stdout.read(&mut buffer).await {
            Ok(0) => {
                if let Some(Err(error)) = decoder.finish() {
                    let _ = events.send(PiProcessEvent::Fatal(error.to_string())).await;
                } else {
                    let _ = events.send(PiProcessEvent::Eof).await;
                }
                return;
            }
            Ok(read) => {
                for record in decoder.push(&buffer[..read]) {
                    let record = match record
                        .map_err(|error| error.to_string())
                        .and_then(|value| RpcRecord::from_value(value).map_err(|e| e.to_string()))
                    {
                        Ok(record) => record,
                        Err(error) => {
                            let _ = events.send(PiProcessEvent::Fatal(error)).await;
                            return;
                        }
                    };
                    if events.send(PiProcessEvent::Record(record)).await.is_err() {
                        return;
                    }
                }
            }
            Err(error) => {
                let _ = events
                    .send(PiProcessEvent::Fatal(format!(
                        "cannot read Pi RPC stdout: {error}"
                    )))
                    .await;
                return;
            }
        }
    }
}

async fn stderr_loop(mut stderr: tokio::process::ChildStderr, tail: Arc<Mutex<VecDeque<u8>>>) {
    let mut buffer = [0_u8; 2048];
    loop {
        let Ok(read) = stderr.read(&mut buffer).await else {
            return;
        };
        if read == 0 {
            return;
        }
        let mut tail = tail.lock().unwrap();
        for byte in &buffer[..read] {
            if tail.len() == STDERR_TAIL_BYTES {
                tail.pop_front();
            }
            tail.push_back(*byte);
        }
    }
}

/// `std::process::Command` does not consistently apply Windows `PATHEXT` to
/// npm's `.cmd` shims. Resolve the native launcher explicitly before spawn.
#[cfg(windows)]
fn resolve_windows_executable(executable: &str, path_value: &std::ffi::OsStr) -> Option<PathBuf> {
    let requested = Path::new(executable);
    if requested.is_absolute() {
        return executable_candidates(requested)
            .into_iter()
            .find(|candidate| candidate.is_file());
    }

    if requested.file_name()? != requested.as_os_str() {
        return None;
    }
    std::env::split_paths(path_value)
        .filter(|dir| dir.is_absolute())
        .find_map(|directory| {
            executable_candidates(&directory.join(requested))
                .into_iter()
                .find(|candidate| candidate.is_file())
        })
}

#[cfg(windows)]
fn executable_candidates(path: &Path) -> Vec<PathBuf> {
    if path.extension().is_some() {
        return vec![path.to_path_buf()];
    }
    // Prefer native binaries and Windows launchers over npm's extensionless
    // POSIX shim, which CreateProcess cannot execute directly.
    ["exe", "com", "cmd", "bat"]
        .into_iter()
        .map(|extension| path.with_extension(extension))
        .chain(std::iter::once(path.to_path_buf()))
        .collect()
}

pub fn session_arg_is_path(value: &str) -> bool {
    Path::new(value)
        .extension()
        .is_some_and(|ext| ext == "jsonl")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_arguments_preserve_native_trust_default() {
        let mut options = PiLaunchOptions::for_cwd(".");
        assert_eq!(options.args(None), ["--mode", "rpc"]);
        options.trust = ProjectTrust::Approve;
        options.session = Some("s.jsonl".into());
        assert_eq!(
            options.args(None),
            ["--mode", "rpc", "--approve", "--session", "s.jsonl"]
        );
    }

    #[cfg(windows)]
    #[test]
    fn resolves_npm_cmd_shim_from_windows_path() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("pi"), "#!/bin/sh\n").unwrap();
        let shim = temp.path().join("pi.cmd");
        std::fs::write(&shim, "@echo off\r\n").unwrap();
        let path = std::env::join_paths([temp.path()]).unwrap();

        assert_eq!(resolve_windows_executable("pi", &path), Some(shim));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn launcher_exit_closes_descendant_held_stdout() {
        let mut options = PiLaunchOptions::for_cwd(".");
        options.executable = "/bin/sh".into();
        options.executable_args = vec!["-c".into(), "/bin/sleep 5 & exit 3".into()];
        let mut process = PiProcess::spawn(&options).await.unwrap();
        let event = tokio::time::timeout(Duration::from_secs(2), process.recv())
            .await
            .expect("descendant still holds the RPC pipe");
        assert!(matches!(event, Some(PiProcessEvent::Eof)));
        assert_eq!(process.try_exit().unwrap().unwrap().code(), Some(3));
        assert!(process.shutdown_confirmed().await);
    }

    #[tokio::test]
    async fn child_lifecycle_writes_and_reads_jsonl() {
        let temp = tempfile::tempdir().unwrap();
        let mut options = PiLaunchOptions::for_cwd(".");
        #[cfg(windows)]
        let script = {
            let path = temp.path().join("fake-pi.cmd");
            std::fs::write(
                &path,
                "@echo off\r\nset /p line=\r\necho {\"type\":\"response\",\"id\":\"p1\",\"command\":\"prompt\",\"success\":true}\r\necho Warning: Extension package conflict 1>&2\r\necho node:events:505 1>&2\r\necho Error: write EOF 1>&2\r\necho     at WriteWrap 1>&2\r\nexit /b 1\r\n",
            )
            .unwrap();
            path
        };
        #[cfg(not(windows))]
        let script = {
            use std::os::unix::fs::PermissionsExt;
            let path = temp.path().join("fake-pi.sh");
            std::fs::write(
                &path,
                "#!/bin/sh\nread line\nprintf '%s\\n' '{\"type\":\"response\",\"id\":\"p1\",\"command\":\"prompt\",\"success\":true}'\nprintf '%s\\n' 'Warning: Extension package conflict' 'node:events:505' 'Error: write EOF' '    at WriteWrap' >&2\nexit 1\n",
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        options.executable = script.to_string_lossy().into_owned();
        let mut process = PiProcess::spawn(&options).await.unwrap();
        process
            .send(RpcCommand::Prompt {
                id: Some("p1".into()),
                message: "hello".into(),
                streaming_behavior: None,
            })
            .await
            .unwrap();
        let event = tokio::time::timeout(Duration::from_secs(5), process.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                event,
                PiProcessEvent::Record(RpcRecord { ref kind, .. }) if kind == "response"
            ),
            "unexpected child event: {event:?}"
        );
        let eof = tokio::time::timeout(Duration::from_secs(5), process.recv())
            .await
            .unwrap();
        assert!(matches!(eof, Some(PiProcessEvent::Eof)));
        let error = process.exit_error().await;
        assert!(error.ends_with(": Error: write EOF"), "{error}");
        assert!(
            error.starts_with("Pi RPC exited (") && !error.contains("Warning:"),
            "{error}"
        );
        process.shutdown().await;
    }
}
