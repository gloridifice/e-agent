use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use e_runtime::{RuntimeError, RuntimeErrorKind};
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, Command},
    sync::{mpsc, watch},
    task::JoinHandle,
    time::timeout,
};

use crate::native_process::{OwnedProcess, ProcessError};

use super::{error, invalid, CONTROL_LIMIT, VERSION};

pub(crate) const MAX_FRAME: usize = 2 * 1024 * 1024;
const WRITE_LIMIT: Duration = Duration::from_secs(5);

fn missing() -> RuntimeError {
    RuntimeError::new(RuntimeErrorKind::Rejected, format!(
        "Claude Code {VERSION} executable not found or could not start; install the native CLI or set EAGENT_CLAUDE_EXECUTABLE to its absolute path"
    ))
}

fn spawn(cmd: Command) -> Result<OwnedProcess, RuntimeError> {
    OwnedProcess::spawn(cmd).map_err(|error| match error {
        ProcessError::Spawn(_) => missing(),
        ProcessError::Own(_) => cleanup_error(),
    })
}

fn cleanup_error() -> RuntimeError {
    error(
        RuntimeErrorKind::CleanupUnconfirmed,
        "Could not verify Claude Code process cleanup",
    )
}

pub(super) fn locate(explicit: Option<PathBuf>) -> Result<PathBuf, RuntimeError> {
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    if let Some(path) = explicit {
        return path.is_file().then_some(path).ok_or_else(missing);
    }
    std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(name))
                .find(|path| path.is_file())
        })
        .ok_or_else(missing)
}

fn command(exe: &Path) -> Command {
    let mut command = Command::new(exe);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_remove("EAGENT_APP_BRIDGE_URL")
        .env_remove("EAGENT_APP_BRIDGE_TOKEN")
        .env_remove("PIE_APP_BRIDGE_URL")
        .env_remove("PIE_APP_BRIDGE_TOKEN")
        .env("DISABLE_AUTOUPDATER", "1")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
    super::super::detach_pane_context(&mut command);
    command
}

pub(super) async fn check_version(
    exe: &Path,
    shutdown: &mut watch::Receiver<bool>,
) -> Result<(), RuntimeError> {
    check_probe_version(exe, shutdown, false).await
}

pub(super) async fn check_probe_version(
    exe: &Path,
    shutdown: &mut watch::Receiver<bool>,
    usage_only: bool,
) -> Result<(), RuntimeError> {
    let mut cmd = command(exe);
    cmd.arg("--version");
    let mut process = spawn(cmd)?;
    let mut output = Vec::new();
    let mut pipe = process.child.stdout.take().expect("piped stdout").take(128);
    let result = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => None,
        result = timeout(CONTROL_LIMIT, pipe.read_to_end(&mut output)) => Some(result),
    };
    process.close().await.map_err(|_| cleanup_error())?;
    let Some(result) = result else {
        return Ok(());
    };
    if !matches!(result, Ok(Ok(_)))
        || output.len() == 128
        || std::str::from_utf8(&output)
            .ok()
            .and_then(|text| text.trim().strip_suffix(" (Claude Code)"))
            .is_none_or(|version| version != VERSION && !(usage_only && version == "2.1.330"))
    {
        return Err(RuntimeError::new(
            RuntimeErrorKind::Unsupported,
            format!("Unsupported Claude Code CLI; use the qualified native release {VERSION}"),
        ));
    }
    Ok(())
}

pub(super) struct Transport {
    process: OwnedProcess,
    input: ChildStdin,
    output: mpsc::Receiver<Result<Value, RuntimeError>>,
    reader: JoinHandle<()>,
}

impl Transport {
    pub(super) fn open(
        exe: &Path,
        cwd: &Path,
        session: &str,
        model: Option<&str>,
        tools: &str,
    ) -> Result<Self, RuntimeError> {
        let mut cmd = command(exe);
        cmd.current_dir(cwd).stdin(Stdio::piped()).args([
            "--print",
            "--verbose",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--replay-user-messages",
            "--permission-prompt-tool=stdio",
            "--safe-mode",
            "--setting-sources",
            "user",
            "--strict-mcp-config",
            "--disable-slash-commands",
            "--no-chrome",
            "--no-session-persistence",
            "--tools",
            tools,
            "--session-id",
            session,
        ]);
        if let Some(model) = model {
            cmd.arg(format!("--model={model}"));
        }
        let mut process = spawn(cmd)?;
        let input = process.child.stdin.take().expect("piped stdin");
        let stdout = process.child.stdout.take().expect("piped stdout");
        let (sender, output) = mpsc::channel(4);
        let reader = tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut bytes = Vec::new();
            loop {
                bytes.clear();
                let frame = read_json(&mut reader, &mut bytes).await;
                let failed = frame.is_err();
                if sender.send(frame).await.is_err() || failed {
                    break;
                }
            }
        });
        Ok(Self {
            process,
            input,
            output,
            reader,
        })
    }

    pub(super) async fn recv(&mut self) -> Result<Value, RuntimeError> {
        tokio::select! {
            biased;
            frame = self.output.recv() => frame.unwrap_or_else(|| Err(eof())),
            _ = self.process.child.wait() => Err(eof()),
        }
    }

    pub(super) async fn send(&mut self, frame: &Value) -> Result<(), RuntimeError> {
        let mut bytes = Bounded(Vec::new());
        serde_json::to_writer(&mut bytes, frame).map_err(|_| {
            error(
                RuntimeErrorKind::Transport,
                "Claude Code outbound streaming message exceeded its limit",
            )
        })?;
        bytes.0.push(b'\n');
        timeout(WRITE_LIMIT, self.input.write_all(&bytes.0))
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(eof)
    }

    pub(super) async fn close(mut self) -> Result<(), RuntimeError> {
        self.reader.abort();
        let _ = (&mut self.reader).await;
        self.process.close().await.map_err(|_| cleanup_error())
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

fn eof() -> RuntimeError {
    error(RuntimeErrorKind::Transport,
        "Claude Code closed or stopped responding on its streaming connection; native work was not retried")
}

async fn read_json(
    reader: &mut (impl AsyncBufReadExt + Unpin),
    bytes: &mut Vec<u8>,
) -> Result<Value, RuntimeError> {
    loop {
        let buf = reader.fill_buf().await.map_err(|_| eof())?;
        if buf.is_empty() {
            return Err(if bytes.is_empty() { eof() } else { invalid() });
        }
        let newline = buf.iter().position(|&b| b == b'\n');
        let n = newline.unwrap_or(buf.len());
        if bytes.len() + n > MAX_FRAME {
            return Err(invalid());
        }
        bytes.extend_from_slice(&buf[..n]);
        reader.consume(n + usize::from(newline.is_some()));
        if newline.is_some() {
            return serde_json::from_slice::<Value>(bytes)
                .ok()
                .filter(|frame| frame.get("type").and_then(Value::as_str).is_some())
                .ok_or_else(invalid);
        }
    }
}

struct Bounded(Vec<u8>);

impl io::Write for Bounded {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.0.len().saturating_add(buf.len()) > MAX_FRAME {
            return Err(io::Error::other("frame limit"));
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
