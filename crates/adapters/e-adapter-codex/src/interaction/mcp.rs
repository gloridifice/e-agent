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
    if !valid_id(server.as_str()?) || !valid_id(tool.as_str()?) {
        return None;
    }
    // A parameterless MCP call can omit arguments or carry an empty object.
    let arguments = match arguments {
        Value::Null => None,
        Value::Object(fields) => (!fields.is_empty()).then_some(fields),
        _ => return None,
    };
    let bytes = serde_json::to_vec(&(server, environment, tool, arguments)).ok()?;
    Some(Sha256::digest(bytes).into())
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

    pub(crate) fn claim(&mut self, params: &Value) -> Result<String, &'static str> {
        let meta = &params["_meta"];
        let schema = &params["requestedSchema"];
        if params["mode"] != "form"
            || !params["message"].is_string()
            || schema["type"] != "object"
            || !schema["properties"]
                .as_object()
                .is_some_and(|p| p.is_empty())
            || schema
                .get("required")
                .is_some_and(|v| !v.is_null() && !v.as_array().is_some_and(Vec::is_empty))
            || schema
                .get("additionalProperties")
                .is_some_and(|v| v != false)
            || schema.as_object().is_none_or(|s| {
                s.keys().any(|k| {
                    !matches!(
                        k.as_str(),
                        "type"
                            | "properties"
                            | "required"
                            | "$schema"
                            | "additionalProperties"
                            | "title"
                            | "description"
                    )
                })
            })
            || meta["codex_approval_kind"] != "mcp_tool_call"
        {
            return Err("Codex did not supply an input-free MCP tool approval form");
        }
        if meta.as_object().is_none_or(|m| {
            m.keys().any(|k| {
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
        }) {
            return Err("Codex supplied unsupported MCP approval metadata");
        }
        let expected = identity(
            &params["serverName"],
            &params["environmentId"],
            &meta["tool_name"],
            &meta["tool_params"],
        )
        .ok_or("Codex supplied invalid MCP tool or argument identity")?;
        let mut matching = self
            .0
            .iter_mut()
            .filter(|(_, call)| call.identity == expected);
        let (id, call) = matching
            .next()
            .ok_or("no live Codex MCP call matched the approval")?;
        if matching.next().is_some()
            || call.claimed
            || (!params["itemId"].is_null() && params["itemId"].as_str() != Some(id.as_str()))
        {
            return Err("Codex MCP approval identity was repeated or ambiguous");
        }
        call.claimed = true;
        Ok(id.clone())
    }
}

pub(crate) fn response(allow: bool) -> Value {
    if allow {
        json!({"action":"accept","content":{},"_meta":null})
    } else {
        json!({"action":"decline","content":null,"_meta":null})
    }
}
