use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use e_runtime::{RuntimeError, RuntimeErrorKind};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, Command},
    sync::{mpsc, watch},
    task::JoinHandle,
    time::timeout,
};

use crate::native_process::{OwnedProcess, ProcessError};

use super::{error, invalid, request_id, CONTROL_LIMIT, QUALIFIED_VERSIONS};

pub(crate) const MAX_FRAME: usize = 2 * 1024 * 1024;
const WRITE_LIMIT: Duration = Duration::from_secs(5);

fn missing() -> RuntimeError {
    error(
        RuntimeErrorKind::Rejected,
        "Claude Code executable not found or could not start; install a qualified native CLI or set EAGENT_CLAUDE_EXECUTABLE to its absolute path",
    )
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
    match explicit {
        Some(path) => e_runtime::platform::is_executable(&path).then_some(path),
        None => e_runtime::platform::find_executable("claude"),
    }
    .ok_or_else(missing)
}

fn command(exe: &Path) -> Command {
    let mut command = e_runtime::background_process::async_command(exe);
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
) -> Result<Option<&'static str>, RuntimeError> {
    let mut cmd = command(exe);
    cmd.arg("--version");
    let mut process = spawn(cmd)?;
    let mut output = Vec::new();
    let mut pipe = process.child.stdout.take().expect("piped stdout").take(128);
    let result = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => None,
        result = timeout(CONTROL_LIMIT, async {
            pipe.read_to_end(&mut output).await?;
            if output.len() == 128 {
                return Ok(false);
            }
            process.wait_success().await
        }) => Some(result),
    };
    process.close().await.map_err(|_| cleanup_error())?;
    let Some(result) = result else {
        return Ok(None);
    };
    if matches!(result, Ok(Ok(true))) {
        if let Some(version) = std::str::from_utf8(&output)
            .ok()
            .and_then(|text| text.trim().strip_suffix(" (Claude Code)"))
        {
            if let Some(&qualified) = QUALIFIED_VERSIONS
                .iter()
                .find(|&&allowed| version == allowed)
            {
                return Ok(Some(qualified));
            }
        }
    }
    Err(RuntimeError::new(
        RuntimeErrorKind::Unsupported,
        format!(
            "Unsupported Claude Code CLI; use a qualified native release ({})",
            QUALIFIED_VERSIONS.join(", ")
        ),
    ))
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
            _ = self.process.wait_success() => Err(eof()),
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

pub(super) async fn control(
    pipe: &mut Transport,
    session: &str,
    request: Value,
) -> Result<Value, RuntimeError> {
    exchange(pipe, session, request, None).await
}

pub(super) async fn set_model(
    pipe: &mut Transport,
    session: &str,
    selector: &str,
    model: &str,
) -> Result<Value, RuntimeError> {
    let alias_notice = (selector != model).then(|| format!("{selector} ({model})"));
    exchange(
        pipe,
        session,
        json!({"subtype":"set_model", "model":selector}),
        Some(alias_notice.as_deref().unwrap_or(model)),
    )
    .await
}

async fn exchange(
    pipe: &mut Transport,
    session: &str,
    request: Value,
    replay: Option<&str>,
) -> Result<Value, RuntimeError> {
    let id = request_id()?;
    pipe.send(&json!({"type":"control_request", "request_id":id, "request":request}))
        .await?;
    timeout(CONTROL_LIMIT, async {
        let mut replay = replay;
        loop {
            let frame = pipe.recv().await?;
            let kind = text(&frame, "type");
            if kind == Some("control_response") {
                let response = frame.get("response").ok_or_else(invalid)?;
                if text(response, "request_id") != Some(&id) {
                    return Err(invalid());
                }
                return if text(response, "subtype") == Some("success") {
                    Ok(response.get("response").cloned().unwrap_or(Value::Null))
                } else {
                    Err(error(
                        RuntimeErrorKind::Rejected,
                        "Claude Code rejected a native initialization or model control",
                    ))
                };
            }
            if text(&frame, "session_id") != Some(session) {
                return Err(invalid());
            }
            if kind == Some("system")
                && matches!(text(&frame, "subtype"), Some("status" | "ui_invalidate"))
            {
                continue;
            }
            // A setter's local command replay does not acknowledge the model or admit a prompt.
            if kind == Some("user")
                && frame["isReplay"].as_bool() == Some(true)
                && frame["parent_tool_use_id"].is_null()
                && text(&frame["message"], "role") == Some("user")
                && replay.is_some_and(|model| {
                    text(&frame["message"], "content")
                        .and_then(|content| {
                            content.strip_prefix("<local-command-stdout>Set model to ")
                        })
                        .and_then(|content| content.strip_suffix("</local-command-stdout>"))
                        .is_some_and(|value| {
                            value == model
                                || value.strip_prefix('`').and_then(|v| v.strip_suffix('`'))
                                    == Some(model)
                        })
                })
            {
                replay = None;
                continue;
            }
            return Err(invalid());
        }
    })
    .await
    .map_err(|_| {
        error(
            RuntimeErrorKind::Transport,
            "Claude Code control reply timed out",
        )
    })?
}

pub(super) fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn eof() -> RuntimeError {
    error(
        RuntimeErrorKind::Transport,
        "Claude Code closed or stopped responding on its streaming connection; native work was not retried",
    )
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
