use std::path::Path;
use std::time::Duration;

use e_agent_adapter::{
    jsonl::{self, ReadError},
    writer::{FrameWriter, WriteTicket},
};
use e_runtime::{RuntimeError, RuntimeErrorKind::*};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    time,
};

use super::process::Process;

pub const MAX_OUTBOUND_FRAME: usize = 2 * 1024 * 1024;
const MAX_INBOUND_FRAME: usize = 64 * 1024 * 1024;
pub(crate) const RPC_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(untagged)]
pub(crate) enum Id {
    Number(i64),
    Text(String),
}

pub(crate) enum Frame {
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
    input: Input,
    output: BufReader<ChildStdout>,
    record: Vec<u8>,
    next: i64,
}

enum Input {
    Direct(ChildStdin),
    Staged(FrameWriter<ChildStdin>),
    Moving,
}

pub(super) struct Reader {
    output: BufReader<ChildStdout>,
    record: Vec<u8>,
}

impl Reader {
    pub(super) async fn read(&mut self) -> Result<Frame, RuntimeError> {
        Wire::read_record(&mut self.output, &mut self.record).await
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
        let Input::Direct(input) = self.input else {
            unreachable!("dispatch transfers directly from exclusive startup")
        };
        let reader = Reader {
            output: self.output,
            record: self.record,
        };
        (input, reader, self.process, self.next)
    }

    pub(super) fn enable_legacy_staging(&mut self) {
        let Input::Direct(input) = std::mem::replace(&mut self.input, Input::Moving) else {
            unreachable!("legacy staging starts after exclusive startup")
        };
        self.input = Input::Staged(FrameWriter::new(input));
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
            input: Input::Direct(input),
            output: BufReader::new(output),
            record: Vec::new(),
            next: 0,
        })
    }

    pub(crate) async fn shutdown(self) -> Result<(), RuntimeError> {
        drop(self.input);
        drop(self.output);
        cleanup(self.process).await
    }

    pub(crate) async fn read(&mut self) -> Result<Frame, RuntimeError> {
        if let Input::Staged(input) = &mut self.input {
            if input.pending() {
                tokio::select! {
                    biased;
                    written = input.finish() => written.map_err(|_| fault("Could not complete Codex stdin frame"))?,
                    frame = Self::read_record(&mut self.output, &mut self.record) => return frame,
                }
            }
        }
        Self::read_record(&mut self.output, &mut self.record).await
    }

    async fn read_record(
        output: &mut (impl tokio::io::AsyncBufRead + Unpin),
        record: &mut Vec<u8>,
    ) -> Result<Frame, RuntimeError> {
        jsonl::read_frame(output, record, MAX_INBOUND_FRAME)
            .await
            .map_err(|failure| match failure {
                ReadError::Io(_) => fault("Could not read Codex stdout"),
                ReadError::Eof => fault("Codex closed its protocol stream"),
                ReadError::Unterminated => fault("Unterminated Codex record"),
                ReadError::Oversized { observed } => RuntimeError::new(
                    Transport,
                    format!(
                "Codex inbound record: at least {observed} bytes (limit {MAX_INBOUND_FRAME} bytes)"
            ),
                ),
            })?;
        let frame = decode(record);
        record.clear();
        if record.capacity() > 1024 * 1024 {
            *record = Vec::new();
        }
        frame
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

    pub(crate) async fn stage_request(
        &mut self,
        method: &'static str,
        params: Value,
        ticket: Option<WriteTicket>,
    ) -> Result<Id, RuntimeError> {
        self.finish_write().await?;
        let id = self.request_id()?;
        self.stage(json!({"id":id,"method":method,"params":params}), ticket)?;
        Ok(id)
    }

    fn request_id(&mut self) -> Result<Id, RuntimeError> {
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| fault("Codex request ID space exhausted"))?;
        Ok(Id::Number(self.next))
    }

    pub(crate) async fn initialize(&mut self, experimental: bool) -> Result<(), RuntimeError> {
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
        self.write(json!({"method":"initialized"})).await
    }

    pub(crate) async fn reply(&mut self, id: Id, response: Value) -> Result<(), RuntimeError> {
        self.write(json!({"id":id,"result":response})).await
    }

    pub(crate) async fn refuse(&mut self, id: Id) -> Result<(), RuntimeError> {
        self.write(
            json!({"id":id,"error":{"code":-32601,"message":"Unsupported Codex server request"}}),
        )
        .await
    }

    // Exclusive startup, detached probes and the legacy worker only.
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
                    Frame::Response { .. } => {
                        return Err(fault("Unexpected Codex response during exclusive exchange"))
                    }
                    Frame::Notification { .. } => {}
                    Frame::Request { id, .. } => self.refuse(id).await?,
                }
            }
        })
        .await
        .map_err(|_| fault("Codex request deadline elapsed"))?
    }

    async fn write(&mut self, message: Value) -> Result<(), RuntimeError> {
        if let Input::Direct(input) = &mut self.input {
            let bytes = encode(&message)?;
            return time::timeout(RPC_TIMEOUT, async {
                input.write_all(&bytes).await?;
                input.flush().await
            })
            .await
            .map_err(|_| fault("Codex stdin deadline elapsed"))?
            .map_err(|_| fault("Could not complete Codex stdin frame"));
        }
        self.finish_write().await?;
        self.stage(message, None)?;
        self.finish_write().await
    }

    fn stage(&mut self, message: Value, ticket: Option<WriteTicket>) -> Result<(), RuntimeError> {
        let Input::Staged(input) = &mut self.input else {
            unreachable!("only the legacy writer accepts staging tickets")
        };
        input
            .stage(
                encode(&message)?,
                time::Instant::now() + RPC_TIMEOUT,
                ticket,
            )
            .map_err(|_| fault("Could not stage Codex stdin frame"))
    }

    pub(super) async fn finish_write(&mut self) -> Result<(), RuntimeError> {
        let Input::Staged(input) = &mut self.input else {
            unreachable!("only the legacy writer has a pending write to finish")
        };
        input
            .finish()
            .await
            .map_err(|_| fault("Could not complete Codex stdin frame"))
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
    let result = object.remove("result");
    let error = object.remove("error");
    if let Some(method) = object.remove("method") {
        if result.is_some() || error.is_some() {
            return Err(malformed());
        }
        let method = serde_json::from_value::<String>(method).map_err(|_| malformed())?;
        let params = object.remove("params").unwrap_or(Value::Null);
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

/// Single-reader request/reply transport. The live implementation waits on its
/// operation lease; only an unattached Wire may read exclusively here.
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

pub(crate) fn fault(message: &'static str) -> RuntimeError {
    RuntimeError::new(Transport, message)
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
