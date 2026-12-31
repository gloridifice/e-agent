mod serialized;
pub(super) use serialized::{ProofWriter, SerializedWriter};

use std::path::Path;
use std::time::Duration;

use e_agent_adapter::jsonl::{self, ReadError};
use e_runtime::{RuntimeError, RuntimeErrorKind::*};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    time,
};

use super::{process::Process, protocol::fault};

pub const MAX_OUTBOUND_FRAME: usize = 2 * 1024 * 1024;
const MAX_INBOUND_FRAME: usize = 64 * 1024 * 1024;
pub(crate) const RPC_TIMEOUT: Duration = e_agent_kernel::timing::CONTROL_TIMEOUT;

#[derive(Clone, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(untagged)]
pub(crate) enum Id {
    Number(i64),
    Text(String),
}

pub(crate) enum Frame {
    Gap,
    Response {
        id: Id,
        result: Result<Value, i64>,
    },
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: Id,
        method: String,
        params: Value,
    },
}

pub(crate) struct Wire {
    process: Process,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    record: Vec<u8>,
    next: i64,
    startup_gap: bool,
    refused: std::collections::HashSet<Id>,
    resume_guard: Option<(String, Option<String>)>,
    resume_activity: bool,
}

pub(super) struct Reader {
    output: BufReader<ChildStdout>,
    record: Vec<u8>,
    startup_gap: bool,
    refused: std::collections::HashSet<Id>,
}

impl Reader {
    pub(super) async fn read(&mut self) -> Result<Frame, RuntimeError> {
        if std::mem::take(&mut self.startup_gap) {
            return Ok(Frame::Gap);
        }
        match Wire::read_record(&mut self.output, &mut self.record).await? {
            Frame::Request { id, .. } if self.refused.contains(&id) => Ok(Frame::Gap),
            frame => Ok(frame),
        }
    }
}

pub(super) async fn cleanup(process: Process) -> Result<(), RuntimeError> {
    match time::timeout(Duration::from_secs(5), process.shutdown()).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(RuntimeError::new(
            CleanupUnconfirmed,
            "Could not confirm Codex process cleanup",
        )),
    }
}

impl Wire {
    pub(super) fn into_dispatch(self) -> (ChildStdin, Reader, Process, i64) {
        let reader = Reader {
            output: self.output,
            record: self.record,
            startup_gap: self.startup_gap,
            refused: self.refused,
        };
        (self.input, reader, self.process, self.next)
    }

    pub(crate) fn spawn(executable: &Path, cwd: &Path) -> Result<Self, RuntimeError> {
        let mut process = Process::spawn(executable, cwd).map_err(|e| {
            RuntimeError::new(
                Transport,
                format!("Could not launch native Codex app-server: {e}"),
            )
        })?;
        let input = process
            .child
            .stdin
            .take()
            .ok_or_else(|| fault("Missing Codex stdin"))?;
        let output = process
            .child
            .stdout
            .take()
            .ok_or_else(|| fault("Missing Codex stdout"))?;
        Ok(Self {
            process,
            input,
            output: BufReader::new(output),
            record: Vec::new(),
            next: 0,
            startup_gap: false,
            refused: Default::default(),
            resume_guard: None,
            resume_activity: false,
        })
    }

    pub(crate) async fn shutdown(self) -> Result<(), RuntimeError> {
        drop(self.input);
        drop(self.output);
        cleanup(self.process).await
    }

    pub(crate) async fn read(&mut self) -> Result<Frame, RuntimeError> {
        Self::read_record(&mut self.output, &mut self.record).await
    }

    async fn read_record(
        output: &mut (impl tokio::io::AsyncBufRead + Unpin),
        record: &mut Vec<u8>,
    ) -> Result<Frame, RuntimeError> {
        let frame = match jsonl::read_frame(output, record, MAX_INBOUND_FRAME).await {
            Ok(()) => decode(record).unwrap_or(Frame::Gap),
            Err(ReadError::Io(_)) => return Err(fault("Could not read Codex stdout")),
            Err(ReadError::Eof) => return Err(fault("Codex closed its protocol stream")),
            Err(ReadError::Unterminated | ReadError::Oversized { .. }) => Frame::Gap,
        };
        record.clear();
        if record.capacity() > 1024 * 1024 {
            *record = Vec::new();
        }
        Ok(frame)
    }

    pub(crate) async fn request(
        &mut self,
        method: &'static str,
        params: Value,
    ) -> Result<Id, RuntimeError> {
        let id = self.request_id()?;
        self.write(json!({"id":id,"method":method,"params":params}))
            .await?;
        Ok(id)
    }

    fn request_id(&mut self) -> Result<Id, RuntimeError> {
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| fault("Codex request ID space exhausted"))?;
        Ok(Id::Number(self.next))
    }

    pub(crate) fn guard_resume(&mut self, id: &str, bridge: Option<&str>) {
        self.resume_guard = Some((id.to_owned(), bridge.map(str::to_owned)));
    }

    pub(crate) fn guarded_startup_clean(&self) -> bool {
        !self.startup_gap && self.refused.is_empty() && !self.resume_activity
    }

    pub(crate) async fn initialize(&mut self, experimental: bool) -> Result<Value, RuntimeError> {
        let mut params = json!({
            "clientInfo":{"name":"eagent","title":"eagent","version":env!("CARGO_PKG_VERSION")}
        });
        if experimental {
            params["capabilities"] = json!({"experimentalApi":true});
        }
        let result = self.exchange("initialize", params).await?;
        if result
            .get("userAgent")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            return Err(fault("Codex did not return its app-server identity"));
        }
        self.write(json!({"method":"initialized"})).await?;
        Ok(result)
    }

    // Exclusive startup and detached probes only.
    pub(crate) async fn exchange(
        &mut self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RuntimeError> {
        time::timeout(RPC_TIMEOUT, async {
            let expected = self.request(method, params).await?;
            loop {
                match self.read().await? {
                    Frame::Response { id, result } if id == expected => {
                        return result.map_err(|code| rejection(method, code))
                    }
                    Frame::Gap | Frame::Response { .. } => self.startup_gap = true,
                    Frame::Notification { method, params } => {
                        if self.resume_guard.as_ref().is_some_and(|(id, bridge)| {
                            if params["threadId"] != *id && params["thread"]["id"] != *id {
                                return false;
                            }
                            // 0.178.0 also announces an absent goal and the newly
                            // registered MCP endpoint on a clean paginated resume.
                            match method.as_str() {
                                "thread/status/changed" => params["status"]["type"] != "idle",
                                "thread/goal/cleared" => params != json!({"threadId": id}),
                                "mcpServer/startupStatus/updated" => {
                                    !bridge.as_ref().is_some_and(|name| params["name"] == *name)
                                        || !matches!(
                                            params["status"].as_str(),
                                            Some("starting" | "ready")
                                        )
                                        || !params["error"].is_null()
                                        || !params["failureReason"].is_null()
                                }
                                _ => true,
                            }
                        }) {
                            self.resume_activity = true;
                        }
                    }
                    Frame::Request { id, method, .. } => {
                        if self.refused.len() < 4096 && self.refused.insert(id.clone()) {
                            self.write(refusal(&id, &method)).await?;
                        } else {
                            self.startup_gap = true;
                        }
                    }
                }
            }
        })
        .await
        .map_err(|_| fault("Codex request deadline elapsed"))?
    }

    async fn write(&mut self, message: Value) -> Result<(), RuntimeError> {
        let input = &mut self.input;
        let bytes = encode(&message)?;
        return time::timeout(RPC_TIMEOUT, async {
            input.write_all(&bytes).await?;
            input.flush().await
        })
        .await
        .map_err(|_| fault("Codex stdin deadline elapsed"))?
        .map_err(|_| fault("Could not complete Codex stdin frame"));
    }
}

pub(super) fn refusal(id: &Id, method: &str) -> Value {
    match super::interaction::refusal_result(method) {
        Some(result) => json!({"id":id,"result":result}),
        None => {
            json!({"id":id,"error":{"code":-32601,"message":"Unsupported Codex server request"}})
        }
    }
}

pub(super) fn encode(message: &Value) -> Result<Vec<u8>, RuntimeError> {
    jsonl::encode_frame(message, MAX_OUTBOUND_FRAME)
        .map_err(|_| RuntimeError::new(Rejected, "Codex request exceeds the protocol record limit"))
}

#[cfg(test)]
mod tests {
    use super::super::protocol;
    use super::*;
    use e_runtime::tool_observation::{Targets, ToolCall};

    #[tokio::test]
    async fn large_generated_image_keeps_path_and_next_notification() {
        let mut bytes = serde_json::to_vec(&json!({"method":"item/completed","params":{"item":{
        "type":"imageGeneration","id":"img","status":"completed","savedPath":"output.png","result":"A".repeat(2_954_688)
    }}})).unwrap();
        bytes.extend_from_slice(b"\n{\"method\":\"turn/completed\"}\n");
        let mut reader = BufReader::new(bytes.as_slice());
        let mut record = Vec::new();
        let Frame::Notification { mut params, .. } =
            Wire::read_record(&mut reader, &mut record).await.unwrap()
        else {
            panic!()
        };
        protocol::discard_image_result(&mut params["item"]);
        assert!(params["item"].get("result").is_none());
        let tool = protocol::tool_call(&params["item"], "img".into(), None).unwrap();
        assert_eq!(tool.call, ToolCall::Write(Targets::one(Some("output.png"))));
        assert!(
            matches!(protocol::tool_result(&params["item"], "img".into(), "", false), Some(e_runtime::agent::TimelineFact::ToolResult { state: e_runtime::agent::ActivityState::Success, output, .. }) if output.is_empty())
        );
        assert!(
            matches!(Wire::read_record(&mut reader, &mut record).await.unwrap(), Frame::Notification { method, .. } if method == "turn/completed")
        );
    }
}

fn decode(bytes: &[u8]) -> Result<Frame, RuntimeError> {
    let malformed = || fault("Invalid Codex protocol envelope");
    let mut object =
        serde_json::from_slice::<serde_json::Map<String, Value>>(bytes).map_err(|_| malformed())?;
    let id = object
        .remove("id")
        .map(serde_json::from_value::<Id>)
        .transpose()
        .map_err(|_| malformed())?;
    if matches!(&id, Some(Id::Text(s)) if !super::protocol::valid_id(s)) {
        return Err(malformed());
    }
    let result = object.remove("result");
    let error = object.remove("error");
    if let Some(method) = object.remove("method") {
        if result.is_some() || error.is_some() {
            return Err(malformed());
        }
        let method = serde_json::from_value::<String>(method).map_err(|_| malformed())?;
        if method.trim().is_empty() || method.len() > 1024 {
            return Err(malformed());
        }
        let params = object.remove("params").unwrap_or(Value::Null);
        if matches!(
            method.as_str(),
            "turn/started"
                | "turn/completed"
                | "item/started"
                | "item/completed"
                | "serverRequest/resolved"
                | "thread/settings/updated"
                | "thread/closed"
                | "thread/started"
                | "thread/status/changed"
                | "thread/tokenUsage/updated"
                | "turn/diff/updated"
                | "turn/plan/updated"
                | "account/rateLimits/updated"
                | "item/agentMessage/delta"
                | "item/reasoning/summaryTextDelta"
                | "item/reasoning/textDelta"
                | "item/plan/delta"
                | "item/commandExecution/outputDelta"
                | "item/fileChange/outputDelta"
                | "error"
                | "warning"
        ) {
            return Ok(Frame::Notification { method, params });
        }
        return Ok(match id {
            Some(id) => Frame::Request { id, method, params },
            None => Frame::Notification { method, params },
        });
    }
    let result = match (result, error) {
        (Some(value), None) => Ok(value),
        (None, Some(value)) => Err(value
            .get("code")
            .and_then(Value::as_i64)
            .ok_or_else(malformed)?),
        _ => return Err(malformed()),
    };
    Ok(Frame::Response {
        id: id.ok_or_else(malformed)?,
        result,
    })
}

/// Request/reply transport. Only an unattached Wire may read exclusively.
pub(super) trait Exchange {
    fn exchange(
        &mut self,
        method: &'static str,
        params: Value,
    ) -> impl std::future::Future<Output = Result<Value, RuntimeError>> + Send;
}

impl Exchange for Wire {
    fn exchange(
        &mut self,
        method: &'static str,
        params: Value,
    ) -> impl std::future::Future<Output = Result<Value, RuntimeError>> + Send {
        Wire::exchange(self, method, params)
    }
}

pub(crate) fn decode_value<T: serde::de::DeserializeOwned>(
    value: Value,
) -> Result<T, RuntimeError> {
    serde_json::from_value(value)
        .map_err(|_| fault("Codex response does not match the recorded protocol schema"))
}

pub(crate) fn rejection(method: &'static str, code: i64) -> RuntimeError {
    if method == "modelProvider/list" && code == -32601 {
        return RuntimeError::new(
            Unsupported,
            "Codex app-server does not expose standalone provider discovery",
        );
    }
    if method == "thread/fork" && code == -32601 {
        return RuntimeError::new(
            Unsupported,
            "Codex app-server does not expose native thread fork",
        );
    }
    // Server error messages and data can contain user input, paths or credentials.
    RuntimeError::new(Rejected, format!("Codex rejected {method} (code {code})"))
}
