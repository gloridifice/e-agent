use e_runtime::{RuntimeError, RuntimeErrorKind};
use serde_json::{json, Value};

use crate::Transport;

pub const UPDATE: &str = "session/update";

/// Native dialects differ on whether malformed update envelopes retire a binding.
pub trait UpdateDialect {
    const STRICT_ENVELOPE: bool;
}

pub struct TolerantUpdates;

impl UpdateDialect for TolerantUpdates {
    const STRICT_ENVELOPE: bool = false;
}

/// Borrow the update only after checking the owning session. Turn attribution stays native.
pub fn owned_update<'a, D: UpdateDialect>(
    params: &'a Value,
    session: &str,
) -> Result<Option<&'a Value>, RuntimeError> {
    let envelope = params["sessionId"].as_str().zip(params.get("update"));
    match envelope {
        Some((owner, update)) => Ok((owner == session).then_some(update)),
        None if D::STRICT_ENVELOPE => Err(RuntimeError::new(
            RuntimeErrorKind::Transport,
            "Malformed ACP session update",
        )),
        None => Ok(None),
    }
}

pub fn text_block(text: impl Into<String>) -> Value {
    json!({"type":"text","text":text.into()})
}

pub fn is_text_block(value: &Value) -> bool {
    value["type"] == "text"
}

pub fn text(value: &Value) -> Option<&str> {
    value["text"].as_str().filter(|_| is_text_block(value))
}

impl Transport {
    pub async fn prompt(&mut self, session: &str, blocks: Vec<Value>) -> Result<u64, RuntimeError> {
        self.request(
            "session/prompt",
            json!({"sessionId":session,"prompt":blocks}),
        )
        .await
    }

    pub async fn cancel_prompt(&mut self, session: &str) -> Result<(), RuntimeError> {
        self.send(
            &json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session}}),
        )
        .await
    }
}
