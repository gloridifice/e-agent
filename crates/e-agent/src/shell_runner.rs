//! Frontend-owned noninteractive shell execution and process lifetime.

use e_tui::{
    display::DisplayId,
    shell::{bound_output, ShellRequest, ShellResult, OUTPUT_CACHE_BYTES},
    EffectResult,
};
use std::{
    ffi::OsString,
    io::{Read, Seek, SeekFrom},
    path::Path,
    process::Stdio,
    time::Instant,
};
use tokio::{
    process::{Child, Command},
    sync::oneshot,
    task::JoinHandle,
};

struct Running {
    id: DisplayId,
    cancel: Option<oneshot::Sender<()>>,
    task: JoinHandle<ShellResult>,
}

pub struct ShellRunner {
    program: OsString,
    running: Option<Running>,
}

impl Default for ShellRunner {
    fn default() -> Self {
        Self {
            program: e_runtime::platform::default_shell(),
            running: None,
        }
    }
}

impl ShellRunner {
    pub fn name(&self) -> String {
        let name = Path::new(&self.program)
            .file_stem()
            .unwrap_or(&self.program)
            .to_string_lossy();
        match name.as_ref() {
            "pwsh" | "powershell" => "powershell".into(),
            _ => name.into_owned(),
        }
    }

    pub fn start(&mut self, request: ShellRequest) -> Result<(), String> {
        if self.running.is_some() {
            return Err("A local shell command is still stopping".into());
        }
        let (cancel, receiver) = oneshot::channel();
        let id = request.id.clone();
        let program = self.program.clone();
        let task = tokio::spawn(async move {
            let started = Instant::now();
            let mut result = match run(program, request, receiver).await {
                Ok(result) => result,
                Err(error) => ShellResult {
                    error: Some(error),
                    ..Default::default()
                },
            };
            result.duration_ms = started.elapsed().as_millis() as u64;
            result
        });
        self.running = Some(Running {
            id,
            cancel: Some(cancel),
            task,
        });
        Ok(())
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    pub fn cancel(&mut self, id: &DisplayId) {
        if self
            .running
            .as_ref()
            .is_some_and(|running| &running.id == id)
        {
            self.cancel_active();
        }
    }

    pub fn cancel_active(&mut self) {
        if let Some(cancel) = self
            .running
            .as_mut()
            .and_then(|running| running.cancel.take())
        {
            let _ = cancel.send(());
        }
    }

    pub async fn next(&mut self) -> EffectResult {
        let Some(running) = self.running.as_mut() else {
            return std::future::pending().await;
        };
        let result = (&mut running.task)
            .await
            .unwrap_or_else(|error| ShellResult {
                error: Some(format!("shell worker failed: {error}")),
                ..Default::default()
            });
        let running = self.running.take().expect("awaited shell worker");
        EffectResult::ShellFinished {
            id: running.id,
            result,
        }
    }

    pub async fn shutdown(&mut self) {
        if let Some(running) = self.running.take() {
            if let Some(cancel) = running.cancel {
                let _ = cancel.send(());
            }
            let _ = running.task.await;
        }
    }
}

impl Drop for ShellRunner {
    fn drop(&mut self) {
        self.cancel_active();
    }
}

async fn run(
    program: OsString,
    request: ShellRequest,
    mut cancel: oneshot::Receiver<()>,
) -> Result<ShellResult, String> {
    if !matches!(cancel.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
        return Ok(ShellResult {
            cancelled: true,
            ..Default::default()
        });
    }
    let mut file =
        tempfile::tempfile().map_err(|error| format!("capture shell output: {error}"))?;
    let mut command = shell_command(program, &request.command);
    if let Some(cwd) = request.cwd {
        command.current_dir(cwd);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(
            file.try_clone().map_err(|error| error.to_string())?,
        ))
        .stderr(Stdio::from(
            file.try_clone().map_err(|error| error.to_string())?,
        ))
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .spawn()
        .map_err(|error| format!("start shell: {error}"))?;
    let (status, cancelled) = wait_for_shell(&mut child, &mut cancel)
        .await
        .map_err(|error| format!("wait for shell: {error}"))?;
    let (output, output_truncated) = tokio::task::spawn_blocking(move || {
        let offset = file
            .metadata()?
            .len()
            .saturating_sub(OUTPUT_CACHE_BYTES as u64);
        file.seek(SeekFrom::Start(offset.saturating_sub(1)))?;
        let mut bytes = Vec::new();
        file.take(OUTPUT_CACHE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if offset > 0 {
            let start = bytes
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(bytes.len(), |i| i + 1);
            bytes.drain(..start);
        }
        let mut output = String::from_utf8_lossy(&bytes).into_owned();
        let truncated = bound_output(&mut output) || offset > 0;
        Ok::<_, std::io::Error>((output, truncated))
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| format!("read shell output: {error}"))?;
    Ok(ShellResult {
        output,
        output_truncated,
        exit_code: status.code(),
        cancelled,
        ..Default::default()
    })
}

fn shell_command(program: OsString, source: &str) -> Command {
    let mut command = e_runtime::background_process::async_command(program);
    #[cfg(windows)]
    {
        command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]);
        command.arg(format!(
            "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new(); $OutputEncoding = [Console]::OutputEncoding; & {{ {source}\n}}; $ok = $?; if ($null -ne $LASTEXITCODE) {{ exit $LASTEXITCODE }}; if (-not $ok) {{ exit 1 }}"
        ));
    }
    #[cfg(not(windows))]
    command.arg("-c").arg(source);
    command
}

async fn wait_for_shell(
    child: &mut Child,
    cancel: &mut oneshot::Receiver<()>,
) -> std::io::Result<(std::process::ExitStatus, bool)> {
    #[cfg(unix)]
    {
        use e_runtime::platform::process::{
            child_exit_success, confirm_group_stop, kill_process_group,
        };
        use tokio::signal::unix::{signal, SignalKind};

        let pid = child
            .id()
            .ok_or_else(|| std::io::Error::other("missing shell pid"))?;
        // Subscribe before checking the unreaped leader, including fast exits.
        let mut exits = signal(SignalKind::child())?;
        let cancelled = loop {
            if child_exit_success(pid)?.is_some() {
                break false;
            }
            tokio::select! {
                _ = exits.recv() => (),
                _ = &mut *cancel => break true,
            }
        };
        let stopped = kill_process_group(pid as i32);
        if stopped.is_err() {
            let _ = child.start_kill();
        }
        let status = child.wait().await?;
        confirm_group_stop(pid as i32, stopped)?;
        Ok((status, cancelled))
    }
    #[cfg(not(unix))]
    {
        tokio::select! {
            result = child.wait() => return result.map(|status| (status, false)),
            _ = cancel => (),
        }
        #[cfg(windows)]
        if let Some(pid) = child.id() {
            let mut kill = e_runtime::background_process::async_command("taskkill.exe");
            kill.args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let _ = tokio::time::timeout(std::time::Duration::from_secs(3), kill.status()).await;
        }
        let _ = child.kill().await;
        child.wait().await.map(|status| (status, true))
    }
}
