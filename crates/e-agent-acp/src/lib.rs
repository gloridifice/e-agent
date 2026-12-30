//! Bounded ACP stdio transport and standard protocol decoding.

pub mod permission;
pub mod session;
pub mod tool;

use std::{collections::HashSet, io, process::Stdio, time::Duration};

use e_runtime::{RuntimeError, RuntimeErrorKind};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::{
    io::{AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};

pub use e_agent_adapter::process::ProcessError;
use e_agent_adapter::{
    jsonl::{self, ReadError},
    process::OwnedProcess,
};

pub const MAX_OUTBOUND_FRAME: usize = 8 * 1024 * 1024;
const INBOX: usize = 8;
const WRITE_LIMIT: Duration = Duration::from_secs(5);

fn error(kind: RuntimeErrorKind, message: impl Into<String>) -> RuntimeError {
    RuntimeError::new(kind, message)
}

pub enum Frame {
    Gap,
    Reply {
        id: u64,
        result: Result<Value, RpcError>,
    },
    Call {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
}

#[derive(Deserialize)]
pub struct RpcError {
    pub code: i64,
    #[serde(default)]
    pub message: Value,
    #[serde(default)]
    pub data: Value,
}

impl Frame {
    pub fn decode(bytes: &[u8]) -> Result<Self, RuntimeError> {
        let malformed = || error(RuntimeErrorKind::Transport, "Malformed ACP JSON-RPC frame");
        let text = std::str::from_utf8(bytes).map_err(|_| malformed())?;
        let Value::Object(mut value) = serde_json::from_str(text).map_err(|_| malformed())? else {
            return Err(malformed());
        };
        if value.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Err(malformed());
        }
        let id = value.remove("id");
        let result = value.remove("result");
        let rpc_error = value.remove("error");
        if let Some(method) = value.remove("method") {
            if result.is_some() || rpc_error.is_some() {
                return Err(malformed());
            }
            let Value::String(method) = method else {
                return Err(malformed());
            };
            if method.trim().is_empty() || method.len() > 1024 {
                return Err(malformed());
            }
            let params = value.remove("params").unwrap_or(Value::Null);
            if method == session::UPDATE
                && (params["sessionId"].as_str().is_none()
                    || params["update"]["sessionUpdate"].as_str().is_none())
            {
                return Err(malformed());
            }
            // These are one-way ACP methods, even when a vendor adds a trace ID.
            if matches!(method.as_str(), session::UPDATE | "$/cancelRequest") {
                return Ok(Self::Notification { method, params });
            }
            return match id {
                Some(id)
                    if id.as_i64().is_some()
                        || id.as_u64().is_some()
                        || id.as_str().is_some_and(|s| {
                            !s.trim().is_empty()
                                && s.len() <= 1024
                                && !s.chars().any(char::is_control)
                        }) =>
                {
                    Ok(Self::Call { id, method, params })
                }
                None => Ok(Self::Notification { method, params }),
                _ => Err(malformed()),
            };
        }
        let id = id.and_then(|id| id.as_u64()).ok_or_else(malformed)?;
        let result = match (result, rpc_error) {
            (Some(result), None) => Ok(result),
            (None, Some(err)) => Err(serde_json::from_value(err).map_err(|_| malformed())?),
            _ => return Err(malformed()),
        };
        Ok(Self::Reply { id, result })
    }
}

pub fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

pub struct Transport {
    process: OwnedProcess,
    stdin: Option<ChildStdin>,
    stdout: mpsc::Receiver<Result<Frame, RuntimeError>>,
    pumps: Pumps,
    next_id: u64,
    startup_gap: bool,
    refused: HashSet<Value>,
}

struct Pumps {
    reader: JoinHandle<()>,
    stderr: JoinHandle<()>,
}

/// Consuming handoff after the last startup exchange. No second decoder or writer.
pub struct LiveTransport {
    pub stdin: ChildStdin,
    pub stdout: LiveFrames,
    pub next_id: u64,
    pub exit: e_agent_adapter::process::ExitSignal,
    pub cleanup: e_agent_adapter::dispatch::Cleanup,
}

pub struct LiveFrames {
    rx: mpsc::Receiver<Result<Frame, RuntimeError>>,
    startup_gap: bool,
    first_live_id: u64,
    refused: HashSet<Value>,
}

impl LiveFrames {
    pub async fn recv(&mut self) -> Option<Result<Frame, RuntimeError>> {
        if std::mem::take(&mut self.startup_gap) {
            return Some(Ok(Frame::Gap));
        }
        loop {
            match self.rx.recv().await? {
                Ok(Frame::Reply { id, .. }) if id < self.first_live_id => continue,
                Ok(Frame::Call { id, .. }) if self.refused.contains(&id) => {
                    return Some(Ok(Frame::Gap))
                }
                item => return Some(item),
            }
        }
    }

    pub async fn recv_for(&mut self, session: &str) -> Option<Result<Frame, RuntimeError>> {
        let frame = self.recv().await?;
        let scoped = match &frame {
            Ok(Frame::Reply {
                result: Ok(result), ..
            }) => Some(result),
            Ok(Frame::Notification { params, .. }) => Some(params),
            _ => None,
        };
        if scoped.is_some_and(|p| p.get("sessionId").is_some_and(|s| s != session)) {
            return Some(Ok(Frame::Gap));
        }
        Some(frame)
    }
}

impl Pumps {
    async fn stop(mut self) {
        self.reader.abort();
        self.stderr.abort();
        let _ = (&mut self.reader).await;
        let _ = (&mut self.stderr).await;
    }
}

impl Transport {
    pub fn spawn(
        mut cmd: Command,
        source: &'static str,
        inbound_limit: usize,
    ) -> Result<Self, ProcessError> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut process = OwnedProcess::spawn(cmd)?;
        let stdin = process.take_stdin().expect("piped stdin");
        let stdout = process.take_stdout().expect("piped stdout");
        let mut stderr = process.take_stderr().expect("piped stderr");
        let (sender, stdout_rx) = mpsc::channel(INBOX);
        let reader = tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            loop {
                let item = read_frame(&mut reader, source, inbound_limit).await;
                let stop = item.is_err();
                if sender.send(item).await.is_err() || stop {
                    break;
                }
            }
        });
        let stderr = tokio::spawn(async move {
            // Native stderr can carry OAuth URLs and other private data.
            let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        });
        Ok(Self {
            process,
            stdin: Some(stdin),
            stdout: stdout_rx,
            pumps: Pumps { reader, stderr },
            next_id: 1,
            startup_gap: false,
            refused: HashSet::new(),
        })
    }

    pub async fn send(&mut self, msg: &Value) -> Result<(), RuntimeError> {
        let bytes = jsonl::encode_frame(msg, MAX_OUTBOUND_FRAME)
            .map_err(|_| error(RuntimeErrorKind::Rejected, "ACP outbound frame too large"))?;
        let stdin = self.stdin.as_mut().expect("open transport");
        timeout(WRITE_LIMIT, stdin.write_all(&bytes))
            .await
            .map_err(|_| error(RuntimeErrorKind::Transport, "ACP write deadline exceeded"))?
            .map_err(|_| error(RuntimeErrorKind::Transport, "ACP stdin closed"))
    }

    pub async fn request(&mut self, method: &str, params: Value) -> Result<u64, RuntimeError> {
        let id = self.next_id;
        self.next_id = id
            .checked_add(1)
            .ok_or_else(|| error(RuntimeErrorKind::Transport, "ACP request IDs exhausted"))?;
        self.send(&serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        Ok(id)
    }

    pub async fn exchange(
        &mut self,
        method: &str,
        params: Value,
        limit: Duration,
        mut on_notification: impl FnMut(&str, Value) -> Result<(), RuntimeError>,
        mut on_call: impl FnMut(Value, &str, Value) -> Value,
    ) -> Result<Result<Value, RpcError>, RuntimeError> {
        let timed_out = || {
            error(
                RuntimeErrorKind::Uncertain,
                format!("ACP {method} deadline exceeded"),
            )
        };
        if limit.is_zero() {
            return Err(timed_out());
        }
        timeout(limit, async {
            let expected = self.request(method, params).await?;
            loop {
                match self.recv().await? {
                    Frame::Reply { id, result } if id == expected => return Ok(result),
                    Frame::Reply { .. } | Frame::Gap => self.startup_gap = true,
                    Frame::Notification { method, params } => on_notification(&method, params)?,
                    Frame::Call { id, method, params } => {
                        if self.refused.len() >= 4096 || !self.refused.insert(id.clone()) {
                            self.startup_gap = true;
                            continue;
                        }
                        self.send(&on_call(id, &method, params)).await?;
                    }
                }
            }
        })
        .await
        .map_err(|_| timed_out())?
    }

    pub async fn recv(&mut self) -> Result<Frame, RuntimeError> {
        self.stdout
            .recv()
            .await
            .ok_or_else(|| error(RuntimeErrorKind::Transport, "ACP stdout closed"))?
    }

    pub fn into_live(self) -> LiveTransport {
        let Self {
            mut process,
            stdin,
            stdout,
            pumps,
            next_id,
            startup_gap,
            refused,
        } = self;
        LiveTransport {
            stdin: stdin.expect("open transport"),
            stdout: LiveFrames {
                rx: stdout,
                startup_gap,
                first_live_id: next_id,
                refused,
            },
            next_id,
            exit: process.exit_signal(),
            cleanup: Box::pin(async move {
                pumps.stop().await;
                process.close().await.map_err(|_| {
                    error(
                        RuntimeErrorKind::CleanupUnconfirmed,
                        "ACP process-tree teardown unverified",
                    )
                })
            }),
        }
    }

    pub async fn close(mut self) -> io::Result<()> {
        // Keep ACP stdin open until the Windows job guard has captured its members.
        #[cfg(not(windows))]
        drop(self.stdin.take());
        self.pumps.stop().await;
        self.process.close().await
    }
}

impl Drop for Pumps {
    fn drop(&mut self) {
        self.reader.abort();
        self.stderr.abort();
    }
}

async fn read_frame(
    reader: &mut BufReader<ChildStdout>,
    source: &str,
    limit: usize,
) -> Result<Frame, RuntimeError> {
    let mut bytes = Vec::new();
    match jsonl::read_frame(reader, &mut bytes, limit).await {
        Ok(()) => Ok(Frame::decode(&bytes).unwrap_or(Frame::Gap)),
        Err(ReadError::Unterminated | ReadError::Oversized { .. }) => Ok(Frame::Gap),
        Err(ReadError::Io(_)) => Err(error(
            RuntimeErrorKind::Transport,
            format!("Cannot read {source} ACP stdout"),
        )),
        Err(ReadError::Eof) => Err(error(RuntimeErrorKind::Transport, "ACP stdout closed")),
    }
}

pub fn stdio_mcp(name: &str, helper: e_agent_adapter::mcp::StdioHelper) -> Value {
    let env: Vec<_> = helper
        .env
        .into_iter()
        .map(|(name, value)| json!({"name":name,"value":value}))
        .collect();
    json!({"name":name,"command":helper.command,"args":helper.args,"env":env})
}

pub fn http_mcp(mcp: &e_runtime::HostMcpServer) -> Value {
    serde_json::json!({
        "type":"http", "name":mcp.name, "url":mcp.url,
        "headers":[{"name":"Authorization","value":format!("Bearer {}", mcp.bearer_token)}]
    })
}
