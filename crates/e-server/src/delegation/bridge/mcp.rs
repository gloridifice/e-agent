use crate::storage::TaskId;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::{net::TcpStream, sync::mpsc};

use super::{dispatch, Action, Caller, Catalog, Request, Response};

#[derive(Default)]
pub(super) struct Inventory {
    initialized: std::sync::atomic::AtomicBool,
    listed: std::sync::atomic::AtomicBool,
}

impl Inventory {
    pub(super) fn confirmed(&self) -> bool {
        self.listed.load(std::sync::atomic::Ordering::Relaxed)
    }
}

pub(super) async fn request(
    socket: &mut TcpStream,
    send: &mpsc::Sender<Request>,
    body: &[u8],
    catalog: &Catalog,
    inventory: &Inventory,
) -> Option<Response> {
    let Ok(packet) = serde_json::from_slice::<Value>(body) else {
        return Some(rpc_error(Value::Null, -32700, "Parse error"));
    };
    let id = packet.get("id");
    let Some(method) = packet["method"].as_str() else {
        return Some(rpc_error(Value::Null, -32600, "Invalid Request"));
    };
    if packet["jsonrpc"] != "2.0"
        || id.is_some_and(|id| !(id.is_string() || id.is_number() || id.is_null()))
    {
        return Some(rpc_error(Value::Null, -32600, "Invalid Request"));
    }
    // Notifications must never start work or produce a JSON-RPC response.
    let Some(id) = id else {
        return Some(Response(202, Value::Null));
    };
    let result = match method {
        "initialize" => {
            if !id.is_null() && packet["params"]["protocolVersion"].is_string() {
                inventory
                    .initialized
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            let version = packet["params"]["protocolVersion"]
                .as_str()
                .filter(|version| matches!(*version, "2025-11-25" | "2025-06-18" | "2025-03-26"))
                .unwrap_or("2025-03-26");
            json!({"protocolVersion": version, "capabilities": {"tools": {}},
                "serverInfo": {"name": "e-agent", "version": env!("CARGO_PKG_VERSION")}})
        }
        "tools/list" => {
            if !id.is_null()
                && inventory
                    .initialized
                    .load(std::sync::atomic::Ordering::Relaxed)
            {
                inventory
                    .listed
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            json!({"tools": declarations(catalog)})
        }
        "tools/call" => match tool_call(&packet["params"], id, catalog) {
            Ok(action) => {
                let response = dispatch(socket, send, Caller::Mcp, action).await?;
                if response.0 == 200 {
                    tool_result(response.1.to_string(), false)
                } else {
                    tool_result(
                        response.1["error"]
                            .as_str()
                            .unwrap_or("Application bridge rejected the request"),
                        true,
                    )
                }
            }
            Err(error) => tool_result(error, true),
        },
        _ => return Some(rpc_error(id.clone(), -32601, "Method not found")),
    };
    Some(Response::ok(
        json!({"jsonrpc": "2.0", "id": id, "result": result}),
    ))
}

fn rpc_error(id: Value, code: i32, message: &str) -> Response {
    Response::ok(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}))
}

fn tool_result(text: impl AsRef<str>, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text.as_ref()}], "isError": is_error})
}

fn declarations(catalog: &Catalog) -> Vec<Value> {
    catalog.tools().iter().map(|tool| {
        let mut value = json!({"name":tool.name, "description":tool.summary, "inputSchema":tool.input_schema()});
        if tool.name.starts_with("e_session_") || matches!(tool.name, "e_tool_help" | "e_workspace_config_help" | "e_svg") {
            let query = !matches!(tool.name, "e_session_watch" | "e_session_unwatch");
            value["annotations"] = json!({"readOnlyHint":query,"destructiveHint":false,"idempotentHint":query,"openWorldHint":false});
        }
        value
    }).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyArgs {}

fn tool_call(params: &Value, id: &Value, catalog: &Catalog) -> Result<Action, &'static str> {
    let name = params["name"].as_str().ok_or("Provide a tool name")?;
    let tool = catalog.find(name).ok_or("Unknown application tool")?;
    let mut args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err("Tool arguments must be an object");
    }
    if args.get("action").is_some() || args.get("call_id").is_some() {
        return Err("Invalid tool arguments");
    }
    let action = tool.action();
    let invalid = match action {
        "capabilities" => {
            serde_json::from_value::<EmptyArgs>(args).map_err(|_| "e_capabilities takes no arguments")?;
            return Ok(Action::Capabilities);
        }
        "bot" => {
            let invalid = super::bot_argument_error(&args);
            args = json!({"request":args});
            invalid
        }
        "memory" => {
            args = json!({"request":args});
            "Invalid e_memory arguments; see e_tool_help"
        }
        "delegate" => "e_delegate requires agent and prompt strings; optional execution must be read_only or workspace_write",
        "delegate_batch" => "e_delegate_batch requires a tasks array of e_delegate arguments",
        "spawn_session" => "Invalid session arguments",
        "resolve_model_alias" => "Provide one lowercase model letter",
        "status" | "cancel" => "Provide a task_id string",
        "history_search" => "Invalid history search arguments",
        "history_read" => "Invalid history read arguments",
        "svg" => "e_svg takes no arguments",
        "tool_help" => "Provide a tool name and optionally an operation",
        "workspace_config_help" => "e_workspace_config_help takes no arguments",
        _ => "Invalid session observation arguments",
    };
    if matches!(
        action,
        "bot" | "memory" | "delegate" | "delegate_batch" | "spawn_session"
    ) {
        let call_id = id.to_string();
        if id.is_null() || call_id.len() > 512 {
            return Err("Invalid tool identity");
        }
        args["call_id"] = json!(call_id);
    }
    args["action"] = json!(action);
    let request = serde_json::from_value(args).map_err(|_| invalid)?;
    match &request {
        Action::Status { task_id } | Action::Cancel { task_id } => {
            TaskId::parse(task_id).map_err(|_| "Invalid task_id")?;
        }
        Action::ResolveModelAlias { letter } if !letter.is_ascii_lowercase() => {
            return Err(invalid)
        }
        _ => {}
    }
    Ok(request)
}
