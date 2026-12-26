use std::{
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

use e_agent_adapter::{
    jsonl::{self, ReadError},
    process::{OwnedProcess, ProcessError},
};

use super::{error, invalid, request_id, CONTROL_LIMIT, QUALIFIED_VERSIONS};

pub const MAX_FRAME: usize = 2 * 1024 * 1024;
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
    e_agent_adapter::process::detach_pane_context(&mut command);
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
    let mut pipe = process.take_stdout().expect("piped stdout").take(128);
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
    reader: Reader,
}

struct Reader(JoinHandle<()>);

impl Reader {
    async fn stop(mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(super) struct LiveTransport {
    pub input: ChildStdin,
    pub output: mpsc::Receiver<Result<Value, RuntimeError>>,
    pub cleanup: e_agent_adapter::dispatch::Cleanup,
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
            "--no-session-persistence",
            "--session-id",
            session,
        ]);
        if tools != "default" {
            cmd.args([
                "--safe-mode",
                "--setting-sources",
                "user",
                "--strict-mcp-config",
                "--disable-slash-commands",
                "--no-chrome",
                "--tools",
                tools,
            ]);
        }
        #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
        if let Some(url) = (tools == "default")
            .then(|| e_agent_adapter::acceptance::playwright_url(cwd))
            .flatten()
        {
            let name = e_agent_adapter::acceptance::PLAYWRIGHT_SERVER;
            cmd.arg("--mcp-config")
                .arg(json!({"mcpServers":{(name):{"type":"http","url":url}}}).to_string());
        }
        if let Some(model) = model {
            cmd.arg(format!("--model={model}"));
        }
        let mut process = spawn(cmd)?;
        let input = process.take_stdin().expect("piped stdin");
        let stdout = process.take_stdout().expect("piped stdout");
        let (sender, output) = mpsc::channel(4);
        let reader = tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut bytes = Vec::new();
            loop {
                bytes.clear();
                let frame = read_json(&mut reader, &mut bytes).await;
                if frame.as_ref().is_ok_and(|f| {
                    text(f, "type") == Some("system")
                        && matches!(
                            text(f, "subtype"),
                            Some("hook_started" | "hook_progress" | "hook_response")
                        )
                }) {
                    continue;
                }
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
            reader: Reader(reader),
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
        let bytes = jsonl::encode_frame(frame, MAX_FRAME).map_err(|_| {
            error(
                RuntimeErrorKind::Transport,
                "Claude Code outbound streaming message exceeded its limit",
            )
        })?;
        timeout(WRITE_LIMIT, self.input.write_all(&bytes))
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(eof)
    }

    pub(super) async fn close(mut self) -> Result<(), RuntimeError> {
        self.reader.stop().await;
        self.process.close().await.map_err(|_| cleanup_error())
    }

    pub(super) fn into_live(self) -> LiveTransport {
        let Self {
            mut process,
            input,
            output,
            reader,
        } = self;
        LiveTransport {
            input,
            output,
            cleanup: Box::pin(async move {
                reader.stop().await;
                process.close().await.map_err(|_| cleanup_error())
            }),
        }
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

pub(super) enum FrameKind {
    Response,
    Request,
    Cancel,
    Turn,
    Ignore,
}

pub(super) fn classify(frame: &Value, session: &str) -> Result<FrameKind, RuntimeError> {
    use FrameKind::*;

    let kind = text(frame, "type").ok_or_else(invalid)?;
    let notice = match kind {
        "control_response" => return Ok(Response),
        "control_request" => return Ok(Request),
        "control_cancel_request" => return Ok(Cancel),
        "command_lifecycle" | "tool_progress" | "tool_use_summary" | "rate_limit_event"
        | "user" | "stream_event" | "assistant" | "result" => return Ok(Turn),
        "system" => {
            if text(frame, "session_id") != Some(session) {
                return Err(invalid());
            }
            match text(frame, "subtype").ok_or_else(invalid)? {
                "init" | "api_retry" | "thinking_tokens" | "local_command_output" => {
                    return Ok(Turn)
                }
                subtype => subtype,
            }
        }
        other => other,
    };
    if notice.trim().is_empty()
        || notice.starts_with("control_")
        || frame.get("request_id").is_some()
        || frame.get("session_id").is_some_and(|id| id != session)
    {
        return Err(invalid());
    }
    Ok(Ignore)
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
            let kind = classify(&frame, session)?;
            if matches!(kind, FrameKind::Ignore) {
                continue;
            }
            if matches!(kind, FrameKind::Response) {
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
            // A setter's local command replay does not acknowledge the model or admit a prompt.
            if replay.is_some_and(|expected| model_notice(&frame) == Some(expected)) {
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

pub(super) fn model_notice(frame: &Value) -> Option<&str> {
    if text(frame, "type") != Some("user")
        || frame["isReplay"] != true
        || !frame["parent_tool_use_id"].is_null()
        || text(&frame["message"], "role") != Some("user")
    {
        return None;
    }
    let value = text(&frame["message"], "content")?
        .strip_prefix("<local-command-stdout>Set model to ")?
        .strip_suffix("</local-command-stdout>")?;
    Some(
        value
            .strip_prefix('`')
            .and_then(|v| v.strip_suffix('`'))
            .unwrap_or(value),
    )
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

#[test]
fn passive_notices_cannot_mask_control_or_session_errors() {
    for frame in [
        json!({"type":"control_future"}),
        json!({"type":"future","request_id":"pending"}),
        json!({"type":"future","session_id":"other"}),
        json!({"type":"system","subtype":"future","session_id":"other"}),
        json!({"type":"system","subtype":"future","session_id":"owned","request_id":"pending"}),
        json!({"type":"system","subtype":"future"}),
        json!({"type":"system","session_id":"owned"}),
        json!({"type":"system","session_id":"owned","subtype":" "}),
    ] {
        assert!(classify(&frame, "owned").is_err(), "{frame}");
    }
    for subtype in ["init", "thinking_tokens", "api_retry"] {
        let frame = json!({"type":"system","subtype":subtype,"session_id":"owned"});
        assert!(matches!(classify(&frame, "owned"), Ok(FrameKind::Turn)));
    }
}

async fn read_json(
    reader: &mut (impl AsyncBufReadExt + Unpin),
    bytes: &mut Vec<u8>,
) -> Result<Value, RuntimeError> {
    jsonl::read_frame(reader, bytes, MAX_FRAME)
        .await
        .map_err(|failure| match failure {
            ReadError::Io(_) | ReadError::Eof => eof(),
            ReadError::Oversized { .. } | ReadError::Unterminated => invalid(),
        })?;
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .filter(|frame| frame.get("type").and_then(Value::as_str).is_some())
        .ok_or_else(invalid)
}
