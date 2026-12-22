pub(crate) mod tool;

use std::{io, process::Stdio, time::Duration};

use e_runtime::{RuntimeError, RuntimeErrorKind};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};

pub(crate) use crate::native_process::{OwnedProcess, ProcessError};

pub(crate) const MAX_OUTBOUND_FRAME: usize = 8 * 1024 * 1024;
const INBOX: usize = 8;
const WRITE_LIMIT: Duration = Duration::from_secs(5);

fn error(kind: RuntimeErrorKind, message: impl Into<String>) -> RuntimeError {
    RuntimeError::new(kind, message)
}

pub(crate) enum Frame {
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
pub(crate) struct RpcError {
    pub code: i64,
    #[serde(default)]
    pub message: Value,
    #[serde(default)]
    pub data: Value,
}

impl Frame {
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, RuntimeError> {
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
            let params = value.remove("params").unwrap_or(Value::Null);
            return match id {
                Some(id)
                    if id.as_i64().is_some()
                        || id.as_u64().is_some()
                        || id.as_str().is_some_and(|s| s.len() <= 1024) =>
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

pub(crate) fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

pub(crate) struct Transport {
    process: OwnedProcess,
    stdin: Option<ChildStdin>,
    stdout: mpsc::Receiver<Result<Frame, RuntimeError>>,
    reader: JoinHandle<()>,
    stderr: JoinHandle<()>,
    next_id: u64,
}

impl Transport {
    pub(crate) fn spawn(
        mut cmd: Command,
        source: &'static str,
        inbound_limit: usize,
    ) -> Result<Self, ProcessError> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut process = OwnedProcess::spawn(cmd)?;
        let stdin = process.child.stdin.take().expect("piped stdin");
        let stdout = process.child.stdout.take().expect("piped stdout");
        let mut stderr = process.child.stderr.take().expect("piped stderr");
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
            reader,
            stderr,
            next_id: 1,
        })
    }

    pub(crate) async fn send(&mut self, msg: &Value) -> Result<(), RuntimeError> {
        let mut bytes = BoundedFrame(Vec::new());
        serde_json::to_writer(&mut bytes, msg)
            .map_err(|_| error(RuntimeErrorKind::Rejected, "ACP outbound frame too large"))?;
        bytes.0.push(b'\n');
        let stdin = self.stdin.as_mut().expect("open transport");
        timeout(WRITE_LIMIT, stdin.write_all(&bytes.0))
            .await
            .map_err(|_| error(RuntimeErrorKind::Transport, "ACP write deadline exceeded"))?
            .map_err(|_| error(RuntimeErrorKind::Transport, "ACP stdin closed"))
    }

    pub(crate) async fn request(
        &mut self,
        method: &str,
        params: Value,
    ) -> Result<u64, RuntimeError> {
        let id = self.next_id;
        self.next_id = id
            .checked_add(1)
            .ok_or_else(|| error(RuntimeErrorKind::Transport, "ACP request IDs exhausted"))?;
        self.send(&serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        Ok(id)
    }

    pub(crate) async fn exchange(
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
                    Frame::Reply { .. } => {
                        return Err(error(
                            RuntimeErrorKind::Transport,
                            "Unexpected ACP reply ID",
                        ));
                    }
                    Frame::Notification { method, params } => on_notification(&method, params)?,
                    Frame::Call { id, method, params } => {
                        self.send(&on_call(id, &method, params)).await?;
                    }
                }
            }
        })
        .await
        .map_err(|_| timed_out())?
    }

    pub(crate) async fn recv(&mut self) -> Result<Frame, RuntimeError> {
        self.stdout
            .recv()
            .await
            .ok_or_else(|| error(RuntimeErrorKind::Transport, "ACP stdout closed"))?
    }

    pub(crate) async fn close(mut self) -> io::Result<()> {
        // Keep ACP stdin open until the Windows job guard has captured its members.
        #[cfg(not(windows))]
        drop(self.stdin.take());
        self.reader.abort();
        self.stderr.abort();
        self.process.close().await
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        self.reader.abort();
        self.stderr.abort();
    }
}

struct BoundedFrame(Vec<u8>);

impl io::Write for BoundedFrame {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_OUTBOUND_FRAME - self.0.len() {
            return Err(io::Error::other("frame limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

async fn read_frame(
    reader: &mut BufReader<ChildStdout>,
    source: &str,
    limit: usize,
) -> Result<Frame, RuntimeError> {
    let mut bytes = Vec::new();
    loop {
        let buf = reader
            .fill_buf()
            .await
            .map_err(|_| error(RuntimeErrorKind::Transport, "Cannot read ACP stdout"))?;
        if buf.is_empty() {
            let reason = if bytes.is_empty() {
                "ACP stdout closed"
            } else {
                "Unterminated ACP frame"
            };
            return Err(error(RuntimeErrorKind::Transport, reason));
        }
        let newline = buf.iter().position(|b| *b == b'\n');
        let used = newline.unwrap_or(buf.len());
        let observed = bytes.len() + used;
        if observed > limit {
            return Err(error(
                RuntimeErrorKind::Transport,
                format!(
                    "{source} ACP inbound frame: at least {observed} bytes (limit {limit} bytes)"
                ),
            ));
        }
        bytes.extend_from_slice(&buf[..used]);
        reader.consume(used + usize::from(newline.is_some()));
        if newline.is_some() {
            return Frame::decode(&bytes);
        }
    }
}
