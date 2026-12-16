//! ACP fields only. Adapters choose what evidence is eligible for capture.
use e_runtime::tool_observation::{Shell, Targets, ToolCall};
use serde_json::Value;

pub(crate) fn kind_only(kind: Option<&str>) -> ToolCall {
    let targets = Targets::default();
    match kind {
        Some("execute") => ToolCall::command(Shell::Unknown, None, None),
        Some("read" | "fetch") => ToolCall::Read {
            targets,
            view: kind == Some("fetch"),
        },
        Some("edit" | "delete" | "move") => ToolCall::Edit {
            targets,
            mode: Default::default(),
            hunks: vec![],
        },
        Some("search") => ToolCall::search(None, None),
        _ => ToolCall::custom(None, None, None, None),
    }
}

pub(crate) fn call(update: &Value, input: &Value, previous: Option<&ToolCall>) -> ToolCall {
    let name = update["name"].as_str();
    let mcp = update.pointer("/_meta/is_mcp_tool_call") == Some(&Value::Bool(true))
        || name.is_some_and(|n| n.starts_with("mcp_"));
    if mcp {
        return ToolCall::custom(Some("mcp"), name, None, Some("MCP tool call"))
            .enriched(previous, 32);
    }
    if let Some(
        call @ ToolCall::Custom {
            namespace: Some(namespace),
            ..
        },
    ) = previous
    {
        if namespace == "mcp" {
            return call.clone();
        }
    }
    let kind = update["kind"].as_str();
    let base = if let Some(call) = previous.filter(|_| kind.is_none()) {
        call.clone()
    } else {
        kind_only(kind)
    };
    let field = |keys: &[&str]| keys.iter().find_map(|k| input[*k].as_str());
    let mut call = match base {
        ToolCall::Command { .. } => ToolCall::command(
            Shell::explicit(field(&["shell", "Shell"])),
            field(&[
                "CommandLine",
                "commandLine",
                "command_line",
                "command",
                "cmd",
                "script",
            ]),
            field(&["cwd", "Cwd"]),
        ),
        ToolCall::Search { .. } => ToolCall::search(
            field(&["Query", "query", "SearchQuery", "pattern"]),
            field(&["path", "SearchPath"]),
        ),
        ToolCall::Custom { .. } if name.is_some() || previous.is_none() => ToolCall::custom(
            None,
            name,
            None,
            if name.is_some() {
                Some("Tool call")
            } else {
                update["title"].as_str()
            },
        ),
        other => other,
    };
    if let ToolCall::Read { targets, .. } | ToolCall::Edit { targets, .. } = &mut call {
        let locations = update["locations"].as_array().into_iter().flatten();
        let diffs = update["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["type"] == "diff");
        for (i, entry) in locations.chain(diffs).take(33).enumerate() {
            if i == 32 {
                targets.omitted = true;
                break;
            }
            if let Some(path) = entry["path"].as_str() {
                targets.add(path, None, 32);
            }
        }
        if let Some(path) = field(&["path", "file_path", "AbsolutePath", "TargetFile"]) {
            targets.add(path, None, 32);
        }
    }
    call.enriched(previous, 32)
}
