use crate::storage::{TaskId, MAX_SUMMARY_BYTES};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::{net::TcpStream, sync::mpsc};

use super::{dispatch, Action, Caller, Request, Response, Scope, Targets};

pub(super) async fn request(
    socket: &mut TcpStream,
    send: &mpsc::Sender<Request>,
    body: &[u8],
    targets: Targets,
    scope: Scope,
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
            let version = packet["params"]["protocolVersion"]
                .as_str()
                .filter(|version| matches!(*version, "2025-11-25" | "2025-06-18" | "2025-03-26"))
                .unwrap_or("2025-03-26");
            json!({"protocolVersion": version, "capabilities": {"tools": {}},
                "serverInfo": {"name": "e-agent", "version": env!("CARGO_PKG_VERSION")}})
        }
        "tools/list" => json!({"tools": tools(targets,scope)}),
        "tools/call" => match tool_call(&packet["params"], id, scope) {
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DelegateArgs {
    agent: String,
    prompt: String,
    label: Option<String>,
    cwd: Option<String>,
    worktree: Option<String>,
    model: Option<String>,
    reasoning_effort: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskArgs {
    task_id: String,
}

fn tool_call(params: &Value, id: &Value, scope: Scope) -> Result<Action, &'static str> {
    let name = params["name"].as_str().ok_or("Provide a tool name")?;
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err("Tool arguments must be an object");
    }
    if offers_history(scope) {
        match name {
            "e_history_search" => {
                return serde_json::from_value(args)
                    .map(Action::HistorySearch)
                    .map_err(|_| "Invalid history search arguments")
            }
            "e_history_read" => {
                return serde_json::from_value(args)
                    .map(Action::HistoryRead)
                    .map_err(|_| "Invalid history read arguments")
            }
            _ => {}
        }
    }
    if scope == Scope::SharedCodex
        && matches!(
            name,
            "e_command" | "e_command_status" | "e_command_cancel" | "e_spawn_session"
        )
    {
        let mut args = args;
        if args.get("action").is_some() || args.get("call_id").is_some() {
            return Err("Invalid tool arguments");
        }
        args["action"] = json!(&name[2..]);
        if matches!(name, "e_command" | "e_spawn_session") {
            if id.is_null() || id.to_string().len() > 512 {
                return Err("Invalid tool identity");
            }
            args["call_id"] = json!(id.to_string());
        }
        return serde_json::from_value(args).map_err(|_| "Invalid command or session arguments");
    }
    match name {
        "e_capabilities" => {
            serde_json::from_value::<EmptyArgs>(args)
                .map_err(|_| "e_capabilities takes no arguments")?;
            Ok(Action::Capabilities)
        }
        "e_delegate" => {
            let DelegateArgs { agent, prompt, label, cwd, worktree, model, reasoning_effort } = serde_json::from_value(args)
                .map_err(|_| "e_delegate requires agent and prompt strings; label, worktree, cwd, model and reasoning_effort are optional strings")?;
            // The coordinator owns target qualification and its actionable rejection reasons.
            let call_id = id.to_string();
            if call_id.len() > 512 {
                return Err("Invalid application tool call identity");
            }
            Ok(Action::Delegate {
                agent,
                prompt,
                label,
                cwd,
                worktree,
                model,
                reasoning_effort,
                call_id,
            })
        }
        "e_task_status" | "e_task_cancel" => {
            let TaskArgs { task_id } =
                serde_json::from_value(args).map_err(|_| "Provide a task_id string")?;
            TaskId::parse(&task_id).map_err(|_| "Invalid task_id")?;
            Ok(if name == "e_task_status" {
                Action::Status { task_id }
            } else {
                Action::Cancel { task_id }
            })
        }
        _ => Err("Unknown application tool"),
    }
}

fn offers_history(scope: Scope) -> bool {
    matches!(scope, Scope::SharedCodex | Scope::SharedAntigravity)
}

fn tools(targets: Targets, scope: Scope) -> Vec<Value> {
    let tool = |name, description, properties: Value, required: &[&str]| {
        json!({"name": name, "description": description, "inputSchema": {
            "type": "object", "additionalProperties": false, "properties": properties, "required": required
        }})
    };
    let mut history = Vec::new();
    if offers_history(scope) {
        history.push(tool("e_history_search", "Find record IDs in this conversation, including older records. Returns metadata, never message bodies. Reuse next bounds with the same filters and order.", json!({
            "keyword":{"type":"string"}, "kind":{"type":"string","enum":["user","assistant","tool_summary"]},
            "tool":{"type":"string"}, "status":{"type":"string"}, "agent":{"type":"string"},
            "operation":{"type":"string","enum":["read","write","edit","command","search","list","custom"]},
            "shell":{"type":"string","description":"Lowercase shell name, e.g. bash, pwsh, powershell, or unknown"},
            "order":{"type":"string","enum":["asc","desc"]}, "limit":{"type":"integer","minimum":1,"maximum":32},
            "before":{"type":"integer","minimum":0}, "after":{"type":"integer","minimum":0}, "through":{"type":"integer","minimum":0}
        }), &[]));
        history.push(tool("e_history_read", "Page a historical record by ID. To request a one-time controller review, select exactly one raw field (arguments or result) at offset zero. On approval use the returned grant and next_offset for the same field until the page has no next_offset.", json!({
            "id":{"type":"string","pattern":"^[a-f0-9]{32}$"}, "field":{"type":"string","enum":["message","arguments","result","all"]},
            "offset":{"type":"integer","minimum":0}, "bytes":{"type":"integer","minimum":4,"maximum":8192},
            "grant":{"type":"string","pattern":"^[a-f0-9]{32}$"}
        }), &["id"]));
    }
    let task = json!({"task_id": {"type": "string", "pattern": "^[a-f0-9]{32}$"}});
    let delegate_properties = json!({
            "agent": {"type": "string", "enum": targets.names()},
            "prompt": {"type": "string", "minLength": 1, "maxLength": MAX_SUMMARY_BYTES},
            "label": {"type": "string", "minLength": 1, "maxLength": 20, "description": "Choose a short task name for the status strip (letters or digits only)."},
            "worktree": {"type": "string", "description": "Existing worktree of the parent's Git project, by exact directory name or absolute path. Omit to inherit the parent's execution directory. Does not create a worktree."},
            "cwd": {"type": "string", "description": "Compatibility option: path to an existing worktree root of the parent's Git project, absolute or relative to the parent cwd. Do not combine with worktree."},
            "model": {"type": "string", "description": "Exact provider/model-id for the target agent. If omitted, inherits the current parent model for the same agent when available; otherwise uses the target's native selection."},
            "reasoning_effort": {"type": "string", "description": "Native reasoning effort for the specified model, where supported."}
    });
    let mut tools=vec![
        tool("e_capabilities", "Report available application delegation targets, their limits, and active task capacity.", json!({}), &[]),
        tool("e_delegate", "Start a fresh native agent session with a self-contained brief. Returns immediately; completion arrives as a follow-up.", delegate_properties, &["agent", "prompt"]),
        tool("e_task_status", "Inspect an application task by ID without consuming its result. Do not poll.", task.clone(), &["task_id"]),
        tool("e_task_cancel", "Request interruption of an application task by ID. The settled outcome arrives as a follow-up.", task.clone(), &["task_id"]),
    ];
    tools.extend(history);
    if scope == Scope::SharedCodex {
        let mut status = task.clone();
        status["offset"] = json!({"type":"integer","minimum":0});
        tools.extend([
            tool("e_command",if cfg!(windows){"Run a background PowerShell command. Continue work; do not poll. Completion wakes you unless paused by the user."}else{"Run a background /bin/sh command. Continue work; do not poll. Completion wakes you unless paused by the user."},json!({"command":{"type":"string"},"cwd":{"type":"string"},"timeout":{"type":"integer","minimum":1,"maximum":86400,"description":"Seconds"},"label":{"type":"string"}}),&["command"]),
            tool("e_command_status","Read a command log by byte offset (default tail); do not poll.",status,&["task_id"]),
            tool("e_command_cancel","Cancel an owned background command.",task,&["task_id"]),
            tool("e_spawn_session","Only when the user explicitly requests a separate main session. Starts an independent conversation, no completion callback. Use agent and provider/model-id, or a saved model letter.",json!({"workspace":{"type":"string"},"agent":{"type":"string","enum":["pi","codex"]},"model":{"type":"string"},"reasoning_effort":{"type":"string"},"title":{"type":"string"},"prompt":{"type":"string"}}),&["workspace","model","prompt"]),
        ]);
    }
    tools
}
