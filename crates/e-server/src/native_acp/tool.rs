//! ACP fields only. Adapters choose what evidence is eligible for capture.
use e_runtime::tool_observation::{Shell, Targets, ToolCall};
use serde_json::Value;
use sha2::{Digest, Sha256};

// Keep exact approval evidence separate from the lossy, redacted timeline projection.
#[derive(Default)]
pub(crate) struct Evidence {
    kind: Option<[u8; 32]>,
    command: Option<[u8; 32]>,
    cwd: Option<[u8; 32]>,
    path: Option<[u8; 32]>,
    body: Option<[u8; 32]>,
    destination: Option<[u8; 32]>,
    name: Option<[u8; 32]>,
    conflict: bool,
}

impl Evidence {
    pub(crate) fn observe(&mut self, tool: &Value) -> bool {
        let mut bind = |slot: &mut Option<[u8; 32]>, field: &Value| {
            if let Some(value) = field.as_str() {
                let digest = Sha256::digest(value.as_bytes()).into();
                self.conflict |= *slot.get_or_insert(digest) != digest;
            } else if !field.is_null() {
                self.conflict = true;
            }
        };
        if tool["kind"] != "other" {
            bind(&mut self.kind, &tool["kind"]);
        }
        let input = &tool["rawInput"];
        for key in [
            "CommandLine",
            "commandLine",
            "command_line",
            "command",
            "cmd",
            "script",
        ] {
            bind(&mut self.command, &input[key]);
        }
        for key in [
            "Cwd",
            "cwd",
            "WorkingDirectory",
            "workingDirectory",
            "working_directory",
        ] {
            bind(&mut self.cwd, &input[key]);
        }
        bind(&mut self.name, &tool["name"]);
        for key in ["Path", "path", "AbsolutePath", "file_path", "TargetFile"] {
            bind(&mut self.path, &input[key]);
        }
        for key in ["Content", "content", "newText", "FileContent"] {
            bind(&mut self.body, &input[key]);
        }
        for key in ["Destination", "destination", "NewPath", "newPath"] {
            bind(&mut self.destination, &input[key]);
        }
        if let Some([location]) = tool["locations"].as_array().map(Vec::as_slice) {
            if tool["kind"] == "read" || tool["kind"] == "edit" {
                bind(&mut self.path, &location["path"]);
            }
        }
        if let Some([diff]) = tool["content"].as_array().map(Vec::as_slice) {
            if diff["type"] == "diff" {
                bind(&mut self.path, &diff["path"]);
                bind(&mut self.body, &diff["newText"]);
            }
        }
        !self.conflict
    }
}

pub(crate) fn exit_code(update: &Value, previous: Option<i64>) -> Option<i64> {
    let raw = &update["rawOutput"];
    raw["exitCode"]
        .as_i64()
        .or(raw["exit_code"].as_i64())
        .or(previous)
}

fn kind_only(kind: Option<&str>) -> ToolCall {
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

fn is_mcp(update: &Value, previous: Option<&ToolCall>) -> bool {
    update.pointer("/_meta/is_mcp_tool_call") == Some(&Value::Bool(true))
        || update["name"]
            .as_str()
            .is_some_and(|n| n.starts_with("mcp_"))
        || matches!(previous, Some(ToolCall::Custom { namespace: Some(ns), .. }) if ns == "mcp")
}

pub(crate) fn classification(update: &Value, previous: Option<&ToolCall>) -> ToolCall {
    if is_mcp(update, previous) {
        return ToolCall::custom(Some("mcp"), None, None, Some("MCP tool call"));
    }
    match previous {
        Some(call) if !matches!(call, ToolCall::Custom { .. }) => call.clone(),
        _ => kind_only(update["kind"].as_str()),
    }
}

fn display_key(path: &str) -> std::borrow::Cow<'_, str> {
    if cfg!(windows) {
        let drive = path.strip_prefix('/').unwrap_or(path);
        if matches!(drive.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
        {
            return drive.replace('/', "\\").into();
        }
    }
    path.into()
}

#[test]
fn tool_contract_sparse_acp_locations_keep_distinct_targets() {
    use e_runtime::agent::ActivityState;
    use serde_json::json;
    let first = call(
        &json!({"kind":"edit"}),
        &json!({"Path":"C:/src/a.rs"}),
        None,
    );
    let update = json!({
        "locations":[{"path":r"C:\src\a.rs"},{"path":"D:/src/a.rs"}],
        "content":[{"type":"diff","path":"/C:/src/a.rs"}]
    });
    let projected = call(&update, &Value::Null, Some(&first))
        .invoke("edit", ActivityState::Running)
        .project();
    assert_eq!(projected.items[0].label, "C:/src/a.rs");
    assert_eq!(projected.items.len(), if cfg!(windows) { 2 } else { 4 });
}

pub(crate) fn call(update: &Value, input: &Value, previous: Option<&ToolCall>) -> ToolCall {
    let name = update["name"].as_str();
    let mcp = is_mcp(update, previous);
    let kind = update["kind"].as_str();
    let base = if mcp {
        ToolCall::custom(
            Some("mcp"),
            name,
            update["server"].as_str(),
            Some("MCP tool call"),
        )
    } else if let Some(call) = previous.filter(|_| matches!(kind, None | Some("other"))) {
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
        ToolCall::Custom { .. } if !mcp && (name.is_some() || previous.is_none()) => {
            ToolCall::custom(
                None,
                name,
                None,
                if name.is_some() {
                    Some("Tool call")
                } else {
                    update["title"].as_str()
                },
            )
        }
        other => other,
    };
    if let ToolCall::Read { targets, .. } = &mut call {
        if let Some(start) = input["StartLine"].as_u64().filter(|n| *n > 0) {
            targets.lines = Some(e_runtime::tool_data::LineSelection {
                start: start as usize,
                end: input["EndLine"]
                    .as_u64()
                    .filter(|n| *n >= start)
                    .map(|n| n as usize),
            });
        }
    }
    call = call.enriched(previous, 32);
    if let ToolCall::Read { targets, .. } | ToolCall::Edit { targets, .. } = &mut call {
        let mut seen: std::collections::HashSet<String> = targets
            .paths()
            .map(|path| display_key(path).into_owned())
            .collect();
        let locations = update["locations"].as_array().into_iter().flatten();
        let diffs = update["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["type"] == "diff");
        let argument = field(&["path", "Path", "file_path", "AbsolutePath", "TargetFile"]);
        for (index, entry) in locations.chain(diffs).take(33).enumerate() {
            if index == 32 {
                targets.omitted = true;
                break;
            }
            if let Some(path) = entry["path"]
                .as_str()
                .filter(|p| seen.insert(display_key(p).into_owned()))
            {
                targets.add(path, None, 32);
            }
        }
        if let Some(path) = argument.filter(|p| !seen.contains(display_key(p).as_ref())) {
            targets.add(path, None, 32);
        }
    }
    call
}
