//! ACP fields only. Adapters choose what evidence is eligible for capture.
use e_agent_adapter::path;
use e_runtime::tool_observation::{Shell, Targets, ToolCall};
use serde_json::Value;
use sha2::{Digest, Sha256};

// Keep exact approval evidence separate from the lossy, redacted timeline projection.
#[derive(Default)]
pub struct Evidence {
    kind: Option<[u8; 32]>,
    command: Option<[u8; 32]>,
    cwd: Option<[u8; 32]>,
    path: Option<[u8; 32]>,
    body: Option<[u8; 32]>,
    destination: Option<[u8; 32]>,
    name: Option<[u8; 32]>,
    arguments: std::collections::BTreeMap<[u8; 32], [u8; 32]>,
    locations: Vec<([u8; 32], Option<u64>)>,
    diffs: Option<[u8; 32]>,
    conflict: bool,
    mcp: bool,
    pub consent: bool,
}

pub const CWD: &[&str] = &[
    "Cwd",
    "cwd",
    "WorkingDirectory",
    "workingDirectory",
    "working_directory",
];
pub const TARGET: &[&str] = &["Path", "path", "AbsolutePath", "file_path", "TargetFile"];
pub const DESTINATION: &[&str] = &["Destination", "destination", "NewPath", "newPath"];

fn path_value(value: &Value) -> std::borrow::Cow<'_, Value> {
    if let Some(raw) = value.as_str() {
        let key = path::key(raw);
        if key != raw {
            return std::borrow::Cow::Owned(Value::String(key.into_owned()));
        }
    }
    std::borrow::Cow::Borrowed(value)
}

impl Evidence {
    pub fn observe(&mut self, tool: &Value) -> bool {
        self.observe_with_operands(tool, None, None)
    }

    pub fn observe_with_operands(
        &mut self,
        tool: &Value,
        command: Option<&str>,
        path: Option<&str>,
    ) -> bool {
        let input = &tool["rawInput"];
        self.mcp |= is_mcp(tool, None);
        self.consent |= input.as_object().is_some_and(|fields| {
            fields.keys().any(|name| {
                matches!(
                    name.to_ascii_lowercase().as_str(),
                    "consent"
                        | "authenticate"
                        | "authentication"
                        | "trustworkspace"
                        | "workspace_trust"
                        | "workspacetrust"
                        | "trust"
                        | "login"
                        | "questions"
                        | "question"
                )
            })
        });
        if self.consent || self.conflict {
            return false;
        }
        let mut bind = |slot: &mut Option<[u8; 32]>, value: &str| {
            let digest = Sha256::digest(value.as_bytes()).into();
            self.conflict |= *slot.get_or_insert(digest) != digest;
        };
        if let Some(command) = command {
            bind(&mut self.command, command);
        }
        if let Some(path) = path {
            bind(&mut self.path, &path::key(path));
        }
        if let Some(content) = tool["content"].as_array() {
            let diffs: Vec<_> = content
                .iter()
                .filter(|item| item["type"] == "diff")
                .map(|item| {
                    let mut diff = std::borrow::Cow::Borrowed(item);
                    if let std::borrow::Cow::Owned(key) = path_value(&item["path"]) {
                        diff.to_mut()["path"] = key;
                    }
                    diff
                })
                .collect();
            if !diffs.is_empty() {
                bind(&mut self.diffs, &serde_json::to_string(&diffs).unwrap());
            }
        }
        if let Some(locations) = tool["locations"]
            .as_array()
            .filter(|items| !items.is_empty())
        {
            if locations.len() > 128
                || (!self.locations.is_empty() && self.locations.len() != locations.len())
            {
                self.conflict = true;
                return false;
            }
            for (index, location) in locations.iter().enumerate() {
                let path = Sha256::digest(path_value(&location["path"]).to_string()).into();
                let line = location["line"].as_u64();
                if let Some((prior_path, prior_line)) = self.locations.get_mut(index) {
                    self.conflict |= *prior_path != path;
                    if let Some(line) = line {
                        self.conflict |= *prior_line.get_or_insert(line) != line;
                    }
                } else {
                    self.locations.push((path, line));
                }
            }
        }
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
        bind(&mut self.name, &tool["name"]);
        for (keys, slot) in [
            (CWD, &mut self.cwd),
            (TARGET, &mut self.path),
            (DESTINATION, &mut self.destination),
        ] {
            for &key in keys {
                bind(slot, &path_value(&input[key]));
            }
        }
        for key in ["Content", "content", "newText", "FileContent"] {
            bind(&mut self.body, &input[key]);
        }
        if let Some([location]) = tool["locations"].as_array().map(Vec::as_slice) {
            if tool["kind"] == "read" || tool["kind"] == "edit" {
                bind(&mut self.path, &path_value(&location["path"]));
            }
        }
        if let Some([diff]) = tool["content"].as_array().map(Vec::as_slice) {
            if diff["type"] == "diff" {
                bind(&mut self.path, &path_value(&diff["path"]));
                bind(&mut self.body, &diff["newText"]);
            }
        }
        // ACP updates may add arguments incrementally. Compare only supplied keys.
        if let Some(args) = input.as_object() {
            for (key, value) in args {
                let value = if !self.mcp
                    && [CWD, TARGET, DESTINATION]
                        .iter()
                        .any(|keys| keys.contains(&key.as_str()))
                {
                    path_value(value)
                } else {
                    std::borrow::Cow::Borrowed(value)
                };
                let key = Sha256::digest(key.as_bytes()).into();
                if self.arguments.len() >= 128 && !self.arguments.contains_key(&key) {
                    self.conflict = true;
                    break;
                }
                let value = Sha256::digest(value.to_string()).into();
                self.conflict |= *self.arguments.entry(key).or_insert(value) != value;
            }
        } else if !input.is_null() {
            self.conflict = true;
        }
        !self.conflict
    }
}

pub fn command_line(input: &Value) -> Option<&str> {
    [
        "CommandLine",
        "commandLine",
        "command_line",
        "command",
        "cmd",
        "script",
    ]
    .into_iter()
    .find_map(|key| input[key].as_str())
}

pub fn exit_code(update: &Value, previous: Option<i64>) -> Option<i64> {
    let raw = &update["rawOutput"];
    raw["exitCode"]
        .as_i64()
        .or(raw["exit_code"].as_i64())
        .or(previous)
}

pub fn observe_result(
    result: &mut e_runtime::tool_observation::ToolResult,
    update: &Value,
    limit: usize,
) {
    let raw = &update["rawOutput"];
    result.exit_code = exit_code(update, result.exit_code);
    result.duration_ms = raw["durationMs"].as_u64().or(result.duration_ms);
    result.truncated |= raw["truncated"] == true;
    let combined = raw
        .as_str()
        .or_else(|| raw["combinedOutput"].as_str())
        .or_else(|| raw["combined_output"].as_str());
    let blocks = update["content"]
        .as_array()
        .filter(|_| combined.is_none())
        .into_iter()
        .flatten()
        .filter_map(|entry| crate::session::text(&entry["content"]));
    let mut output = String::new();
    for text in combined.into_iter().chain(blocks) {
        if !output.is_empty() {
            if output.len() == limit {
                result.truncated = true;
                break;
            }
            output.push('\n');
        }
        let remaining = limit - output.len();
        if text.len() > remaining {
            output.push_str(&text[..text.floor_char_boundary(remaining)]);
            output.push('…');
            result.truncated = true;
            break;
        }
        output.push_str(text);
    }
    if !output.is_empty() {
        result.output = Some(output);
    }
}

pub fn qualified_mcp(name: &str) -> Option<ToolCall> {
    let (server, tool) = name.strip_prefix("mcp__")?.split_once("__")?;
    if server.is_empty() || tool.is_empty() {
        return None;
    }
    Some(ToolCall::custom(
        Some("mcp"),
        Some(tool),
        Some(server),
        Some("mcp"),
    ))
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

pub fn is_mcp(update: &Value, previous: Option<&ToolCall>) -> bool {
    update.pointer("/_meta/is_mcp_tool_call") == Some(&Value::Bool(true))
        || update["name"]
            .as_str()
            .is_some_and(|n| n.starts_with("mcp_"))
        || matches!(previous, Some(ToolCall::Custom { namespace: Some(ns), .. }) if ns == "mcp")
}

pub fn classification(update: &Value, previous: Option<&ToolCall>) -> ToolCall {
    if is_mcp(update, previous) {
        return ToolCall::custom(Some("mcp"), None, None, Some("MCP tool call"));
    }
    match previous {
        Some(call) if !matches!(call, ToolCall::Custom { .. }) => call.clone(),
        _ => kind_only(update["kind"].as_str()),
    }
}

#[cfg(all(test, windows))]
#[test]
fn edit_evidence_accepts_windows_wire_aliases_but_not_a_different_target_or_body() {
    use serde_json::json;
    let edit = |path: &str, body: &str| {
        json!({
            "kind":"edit", "rawInput":{"Path":path, "Content":body},
            "locations":[{"path":path}], "content":[{"type":"diff","path":path,"newText":body}]
        })
    };
    for (path, body, expected) in [
        ("/D:/src/blocks.js", "a/b", true),
        ("d:/src/blocks.js", "a/b", true),
        ("C:/src/blocks.js", "a/b", false),
        ("D:/src/other.js", "a/b", false),
        ("D:/src/blocks.js", r"a\b", false),
    ] {
        let mut evidence = Evidence::default();
        assert!(evidence.observe(&edit(r"D:\src\blocks.js", "a/b")));
        assert_eq!(evidence.observe(&edit(path, body)), expected);
    }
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

pub fn call(update: &Value, input: &Value, previous: Option<&ToolCall>) -> ToolCall {
    let name = update["name"].as_str();
    let mcp = is_mcp(update, previous);
    let kind = update["kind"].as_str();
    let base = if let Some(call) = name
        .and_then(qualified_mcp)
        .filter(|_| update["server"].is_null())
    {
        call
    } else if mcp {
        ToolCall::custom(
            Some("mcp"),
            name,
            update["server"].as_str(),
            (!matches!(previous, Some(ToolCall::Custom { namespace: Some(ns), .. }) if ns == "mcp"))
                .then_some("MCP tool call"),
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
            command_line(input),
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
            .map(|path| path::key(path).into_owned())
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
                .filter(|p| seen.insert(path::key(p).into_owned()))
            {
                targets.add(path, None, 32);
            }
        }
        if let Some(path) = argument.filter(|p| !seen.contains(path::key(p).as_ref())) {
            targets.add(path, None, 32);
        }
    }
    call
}
