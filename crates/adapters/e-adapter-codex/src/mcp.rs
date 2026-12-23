use e_runtime::{
    mcp::{McpEvent, McpRequest, McpServer, McpSnapshot, McpTool},
    RuntimeError, RuntimeErrorKind,
};
use serde_json::{json, Value};

use super::wire::Exchange;

pub(super) async fn request(
    wire: &mut impl Exchange,
    thread: &str,
    request: McpRequest,
) -> Result<Vec<McpEvent>, RuntimeError> {
    let id = request.id().to_owned();
    let mut events = Vec::new();
    match request {
        McpRequest::Get { .. } => (),
        McpRequest::Reload { .. } => {
            if let Err(error) = wire.exchange("config/mcpServer/reload", json!({})).await {
                if error.kind == RuntimeErrorKind::Transport {
                    return Err(error);
                }
                return Ok(vec![McpEvent::Finished {
                    id,
                    error: Some(format!(
                        "{error}. Reload may be partial; refresh status before retrying."
                    )),
                }]);
            }
            events.push(McpEvent::Notice { id: id.clone(), message: "Codex acknowledged MCP configuration reload. Connection status is reported separately.".into() });
        }
        McpRequest::Cancel { .. } => return Ok(events),
        _ => {
            return Ok(vec![McpEvent::Finished {
                id,
                error: Some(
                    "Use the native Codex CLI to edit MCP servers or manage their credentials."
                        .into(),
                ),
            }])
        }
    }
    let error = match inspect(wire, thread).await {
        Ok(snapshot) => {
            events.push(McpEvent::Snapshot {
                id: id.clone(),
                snapshot,
            });
            None
        }
        Err(error) if error.kind == RuntimeErrorKind::Transport => return Err(error),
        Err(error) => Some(error.to_string()),
    };
    events.push(McpEvent::Finished { id, error });
    Ok(events)
}

async fn inspect(wire: &mut impl Exchange, thread: &str) -> Result<McpSnapshot, RuntimeError> {
    let mut snapshot = McpSnapshot::default();
    let mut cursor: Option<String> = None;
    for _ in 0..4 {
        let page = wire.exchange("mcpServerStatus/list", json!({"threadId": thread, "limit": 20, "cursor": cursor, "detail": "toolsAndAuthOnly"})).await?;
        let rows = page
            .get("data")
            .and_then(Value::as_array)
            .filter(|rows| rows.len() <= 20)
            .ok_or_else(|| invalid("Codex did not return a bounded MCP status page"))?;
        for row in rows {
            if row["name"] == "e-agent" {
                continue;
            }
            let server = project(row)?;
            if snapshot
                .servers
                .iter()
                .any(|existing| existing.name == server.name)
            {
                return Err(invalid("Codex returned ambiguous MCP server identities"));
            }
            snapshot.servers.push(server);
        }
        match page.get("nextCursor") {
            None | Some(Value::Null) => return Ok(snapshot),
            Some(Value::String(next))
                if !next.is_empty() && next.len() <= 1024 && cursor.as_ref() != Some(next) =>
            {
                cursor = Some(next.clone())
            }
            _ => return Err(invalid("Codex returned an invalid MCP status cursor")),
        }
    }
    snapshot
        .errors
        .push("Codex MCP inventory truncated; use the native CLI for the full list.".into());
    Ok(snapshot)
}

fn invalid(message: &'static str) -> RuntimeError {
    RuntimeError::new(RuntimeErrorKind::Rejected, message)
}

fn label(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|name| !name.is_empty() && name.len() <= 256 && !name.chars().any(char::is_control))
}

fn project(row: &Value) -> Result<McpServer, RuntimeError> {
    let name =
        label(&row["name"]).ok_or_else(|| invalid("Codex returned an invalid MCP server name"))?;
    let name = match label(&row["environmentId"]) {
        Some(environment) => format!("{name} [{environment}]"),
        None => name.to_owned(),
    };
    let status = match row["runtimeStatus"].as_str() {
        Some("notStarted") => "not started",
        Some("starting") => "starting",
        Some("connected") => "connected",
        Some("authenticationRequired") => "authentication required",
        Some("failed") => "failed",
        Some("cancelled") => "cancelled",
        Some("disabled") => "disabled",
        _ => "unknown",
    };
    let auth = match row["authStatus"].as_str() {
        Some("unsupported") => "not supported",
        Some("notLoggedIn") => "signed out",
        Some("bearerToken") => "bearer token",
        Some("oAuth" | "oauth") => "OAuth",
        _ => "unknown",
    };
    let tools = row["tools"]
        .as_object()
        .ok_or_else(|| invalid("Codex omitted the MCP tool directory"))?;
    let mut names: Vec<_> = tools
        .keys()
        .filter(|name| name.len() <= 256 && !name.chars().any(char::is_control))
        .collect();
    names.sort_unstable();
    if names.len() != tools.len() {
        return Err(invalid("Codex returned an invalid MCP tool identity"));
    }
    Ok(McpServer {
        name,
        enabled: status != "disabled",
        exposure: "native".into(),
        source: "Codex App Server".into(),
        writable: false,
        transport: if row["httpOrigin"].is_string() {
            "HTTP"
        } else {
            "not reported"
        }
        .into(),
        description: String::new(),
        overrides: 0,
        tool_count: tools.len(),
        tools: names
            .into_iter()
            .take(16)
            .map(|name| McpTool {
                name: name.clone(),
                description: String::new(),
                exposure: "native".into(),
                schema: String::new(),
                annotations: String::new(),
            })
            .collect(),
        runtime_status: Some(status.into()),
        auth_status: Some(auth.into()),
    })
}
