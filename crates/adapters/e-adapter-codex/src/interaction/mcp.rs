use std::collections::HashMap;

use e_runtime::{
    agent::{InteractionEvent, ToolCapability},
    ApprovalAction, ApprovalKey, ApprovalReview, ApprovalScope,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{field, Approval, Kind};
use crate::protocol::valid_id;

pub(crate) const METHOD: &str = "mcpServer/elicitation/request";

// Codex 0.178 does not include itemId in elicitations. Retain a bounded
// fingerprint, not a second copy of potentially sensitive tool arguments.
#[derive(Default)]
pub(crate) struct Calls(HashMap<String, Call>);
struct Call {
    identity: Option<[u8; 32]>,
    local_repl: bool,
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
    pub(crate) fn start(&mut self, id: &str, item: &Value, within_budget: bool) {
        if item["type"] != "mcpToolCall" || item["status"] != "inProgress" {
            return;
        }
        let local_repl = item["server"] == "cua_repl"
            && item["environmentId"] == "local"
            && item["tool"] == "js";
        let identity = if within_budget {
            identity(
                &item["server"],
                &item["environmentId"],
                &item["tool"],
                &item["arguments"],
            )
        } else {
            None
        };
        // An unreviewable REPL still makes another live REPL ambiguous.
        if local_repl || identity.is_some() {
            self.0.insert(
                id.into(),
                Call {
                    identity,
                    local_repl,
                    claimed: false,
                },
            );
        }
    }

    pub(crate) fn end(&mut self, id: &str) {
        self.0.remove(id);
    }

    pub(crate) fn claim(
        &mut self,
        params: &Value,
        key: ApprovalKey,
        full: bool,
        local_environment: bool,
    ) -> Result<(String, Kind, InteractionEvent), &'static str> {
        let meta = &params["_meta"];
        let schema = &params["requestedSchema"];
        let app_request = params["serverName"] == "cua_repl"
            && meta["connector_id"] == "computer-use"
            && meta["tool_params"].get("app").is_some();
        if !app_request && !full {
            return Err("Codex MCP approval requires Full access");
        }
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
        // Nested app consent identifies the target, not the enclosing JavaScript call.
        if app_request {
            let event = app_review(params, key, local_environment)
                .ok_or("Codex supplied an unsupported Computer Use application request")?;
            let id = self.claim_matching(params, |call| call.local_repl)?;
            return Ok((id, Kind::Approval(Approval::Mcp), event));
        }
        // Codex can extend _meta without changing the approval kind or call identity.
        let expected = identity(
            &params["serverName"],
            &params["environmentId"],
            &meta["tool_name"],
            &meta["tool_params"],
        )
        .ok_or("Codex supplied invalid MCP tool or argument identity")?;
        let id = self.claim_matching(params, |call| call.identity == Some(expected))?;
        let (kind, event) = super::one_time_callback(METHOD, params, key, local_environment)
            .ok_or("Codex MCP approval has an unsupported environment or request scope")?;
        Ok((id, kind, event))
    }

    fn claim_matching(
        &mut self,
        params: &Value,
        matches: impl Fn(&Call) -> bool,
    ) -> Result<String, &'static str> {
        let mut matching = self.0.iter_mut().filter(|(_, call)| matches(call));
        let (id, call) = matching
            .next()
            .ok_or("no live Codex MCP call matched the approval")?;
        if matching.next().is_some()
            || call.identity.is_none()
            || call.claimed
            || (!params["itemId"].is_null() && params["itemId"].as_str() != Some(id.as_str()))
        {
            return Err("Codex MCP approval identity was repeated or ambiguous");
        }
        call.claimed = true;
        Ok(id.clone())
    }
}

fn app_review(
    params: &Value,
    key: ApprovalKey,
    local_environment: bool,
) -> Option<InteractionEvent> {
    let meta = &params["_meta"];
    let target = &meta["tool_params"];
    if !local_environment
        || params["environmentId"] != "local"
        || target.as_object()?.len() != 1
        || meta["connector_name"] != "Computer Use"
        || meta.as_object()?.keys().any(|k| {
            !matches!(
                k.as_str(),
                "codex_approval_kind"
                    | "connector_id"
                    | "connector_name"
                    | "tool_params"
                    | "riskLevel"
            )
        })
        || params.as_object()?.keys().any(|k| {
            !matches!(
                k.as_str(),
                "threadId"
                    | "turnId"
                    | "itemId"
                    | "startedAtMs"
                    | "serverName"
                    | "environmentId"
                    | "mode"
                    | "message"
                    | "requestedSchema"
                    | "_meta"
            )
        })
    {
        return None;
    }
    let app = target["app"]
        .as_str()
        .filter(|app| valid_id(app) && app.trim() == *app)?;
    let label = "Computer Use application access";
    let review = ApprovalReview {
        // The REPL identifies the parent, not an operation eligible for automatic approval.
        automation: None,
        key,
        action: ApprovalAction::Permission,
        scope: ApprovalScope::Once,
        fields: vec![field("Application", app)],
        reason: Some(params["message"].as_str()?.into()),
        policy_reason: None,
        child_task: None,
    };
    review
        .is_reviewable(label)
        .then(|| InteractionEvent::Approval {
            id: review.key.request_id.clone(),
            capability: ToolCapability::Generic,
            label: label.into(),
            reason: String::new(),
            review: Some(review),
        })
}

pub(crate) fn response(allow: bool) -> Value {
    if allow {
        json!({"action":"accept","content":{},"_meta":null})
    } else {
        json!({"action":"decline","content":null,"_meta":null})
    }
}
