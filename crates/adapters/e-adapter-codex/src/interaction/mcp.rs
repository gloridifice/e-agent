use std::collections::HashMap;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::protocol::valid_id;

pub(crate) const METHOD: &str = "mcpServer/elicitation/request";

// Codex 0.178 does not include itemId in elicitations. Retain a bounded
// fingerprint, not a second copy of potentially sensitive tool arguments.
#[derive(Default)]
pub(crate) struct Calls(HashMap<String, Call>);
struct Call {
    identity: [u8; 32],
    claimed: bool,
}

fn identity(
    server: &Value,
    environment: &Value,
    tool: &Value,
    arguments: &Value,
) -> Option<[u8; 32]> {
    if !valid_id(server.as_str()?) || !valid_id(tool.as_str()?) || !arguments.is_object() {
        return None;
    }
    let bytes = serde_json::to_vec(&(server, environment, tool, arguments)).ok()?;
    (bytes.len() <= 64 * 1024).then(|| Sha256::digest(bytes).into())
}

impl Calls {
    pub(crate) fn observe(&mut self, id: &str, item: &Value, completed: bool) {
        if completed {
            self.0.remove(id);
        } else if item["type"] == "mcpToolCall" && item["status"] == "inProgress" {
            if let Some(identity) = identity(
                &item["server"],
                &item["environmentId"],
                &item["tool"],
                &item["arguments"],
            ) {
                self.0.insert(
                    id.into(),
                    Call {
                        identity,
                        claimed: false,
                    },
                );
            }
        }
    }

    pub(crate) fn claim(&mut self, params: &Value) -> Option<String> {
        let meta = &params["_meta"];
        let schema = &params["requestedSchema"];
        if params["mode"] != "form"
            || params.get("itemId").is_some()
            || !params["message"].is_string()
            || schema["type"] != "object"
            || !schema["properties"].as_object()?.is_empty()
            || schema
                .get("required")
                .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
            || schema
                .as_object()?
                .keys()
                .any(|k| !matches!(k.as_str(), "type" | "properties" | "required" | "$schema"))
            || meta["codex_approval_kind"] != "mcp_tool_call"
            || meta.as_object()?.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "codex_approval_kind"
                        | "tool_name"
                        | "tool_annotations"
                        | "tool_description"
                        | "tool_params"
                        | "tool_params_display"
                )
            })
        {
            return None;
        }
        let expected = identity(
            &params["serverName"],
            &params["environmentId"],
            &meta["tool_name"],
            &meta["tool_params"],
        )?;
        let mut matching = self
            .0
            .iter_mut()
            .filter(|(_, call)| call.identity == expected);
        let (id, call) = matching.next()?;
        if matching.next().is_some() || call.claimed {
            return None;
        }
        call.claimed = true;
        Some(id.clone())
    }
}

pub(crate) fn response(allow: bool) -> Value {
    if allow {
        json!({"action":"accept","content":{},"_meta":null})
    } else {
        json!({"action":"decline","content":null,"_meta":null})
    }
}
