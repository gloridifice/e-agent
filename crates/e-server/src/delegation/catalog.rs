//! The registration, directory and argument reference for one kind of parent.
mod bot;
mod history;
mod memory;

use super::{Targets, LABEL_LIMIT, LIMITS, MAX_SUMMARY_BYTES};
use e_runtime::BackendId;
use serde_json::{json, Value};
use std::{fmt::Write, sync::LazyLock};

pub(crate) struct Catalog(Vec<Tool>);

pub(super) struct Tool {
    pub name: &'static str,
    pub summary: &'static str,
    fields: Vec<Field>,
    operations: Vec<Operation>,
}

struct Operation {
    name: &'static str,
    usage: &'static str,
    fields: Vec<Field>,
}

#[derive(Clone)]
struct Field {
    name: &'static str,
    schema: Value,
    required: bool,
    description: &'static str,
    nested: Vec<Field>,
}

fn field(name: &'static str, schema: Value, description: &'static str) -> Field {
    Field {
        name,
        schema,
        required: false,
        description,
        nested: vec![],
    }
}

fn text(name: &'static str, description: &'static str) -> Field {
    field(name, json!({"type":"string","minLength":1}), description)
}

fn id(name: &'static str, description: &'static str) -> Field {
    field(
        name,
        json!({"type":"string","pattern":"^[a-f0-9]{32}$"}),
        description,
    )
}

fn object(name: &'static str, nested: Vec<Field>, description: &'static str) -> Field {
    Field {
        nested,
        ..field(name, json!({"type":"object"}), description)
    }
}

impl Field {
    fn required(mut self) -> Self {
        self.required = true;
        self
    }

    fn properties(fields: &[Self], help: bool) -> Value {
        fields
            .iter()
            .map(|f| {
                let mut value = f.schema.clone();
                if help {
                    value["required"] = json!(f.required);
                    value["description"] = json!(f.description);
                }
                if !f.nested.is_empty() {
                    if help {
                        value["fields"] = Self::properties(&f.nested, true);
                    } else if value["type"] == "array" {
                        value["items"] = Self::input_schema(&f.nested);
                    } else {
                        value = Self::input_schema(&f.nested);
                    }
                }
                (f.name, value)
            })
            .collect()
    }

    fn input_schema(fields: &[Self]) -> Value {
        let required: Vec<_> = fields
            .iter()
            .filter(|f| f.required)
            .map(|f| f.name)
            .collect();
        json!({"type":"object", "additionalProperties":false, "required":required,
            "properties":Self::properties(fields, false)})
    }
}

fn tool(name: &'static str, summary: &'static str, fields: Vec<Field>) -> Tool {
    Tool {
        name,
        summary,
        fields,
        operations: vec![],
    }
}

fn operations(name: &'static str, summary: &'static str, operations: Vec<Operation>) -> Tool {
    let names: Vec<_> = operations.iter().map(|op| op.name).collect();
    let mut fields = vec![field(
        "operation",
        json!({"type":"string","enum":names}),
        "Supply only the selected operation's fields; never null.",
    )
    .required()];
    for param in operations.iter().flat_map(|op| &op.fields) {
        if let Some(existing) = fields.iter().find(|f| f.name == param.name) {
            debug_assert_eq!(existing.schema, param.schema);
        } else {
            fields.push(Field {
                required: false,
                ..param.clone()
            });
        }
    }
    Tool {
        name,
        summary,
        fields,
        operations,
    }
}

impl Tool {
    pub(super) fn input_schema(&self) -> Value {
        let mut schema = Field::input_schema(&self.fields);
        if self.name == "e_tool_help" {
            schema["if"] = json!({"required":["tools"]});
            schema["then"] = json!({"maxProperties":1});
            schema["else"] = json!({"required":["name"]});
        }
        schema
    }

    pub(super) fn action(&self) -> &'static str {
        self.name
            .strip_prefix("e_task_")
            .or_else(|| self.name.strip_prefix("e_"))
            .unwrap_or(self.name)
    }

    fn help(&self, operation: Option<&str>) -> anyhow::Result<Value> {
        let mut result = json!({"name":self.name, "description":self.summary});
        if self.operations.is_empty() {
            anyhow::ensure!(operation.is_none(), "This tool has no operation selector");
            result["fields"] = Field::properties(&self.fields, true);
        } else {
            let operations: Value = self
                .operations
                .iter()
                .filter(|op| operation.is_none_or(|name| name == op.name))
                .map(|op| {
                    (
                        op.name,
                        json!({"usage":op.usage, "fields":Field::properties(&op.fields, true)}),
                    )
                })
                .collect();
            anyhow::ensure!(
                operations.as_object().is_some_and(|ops| !ops.is_empty()),
                "Unknown operation for this tool"
            );
            result["fields"] = Field::properties(&self.fields[..1], true);
            result["operations"] = operations;
        }
        Ok(result)
    }
}

impl Catalog {
    pub(crate) fn parent(backend: BackendId, bot: bool, memory: bool) -> &'static Self {
        static PARENTS: LazyLock<[Catalog; 8]> = LazyLock::new(|| {
            std::array::from_fn(|key| {
                Catalog::build(key & 4 != 0, key & 2 != 0, true, key & 1 != 0)
            })
        });
        &PARENTS[(usize::from(backend == BackendId::Pi) << 2)
            | (usize::from(bot) << 1)
            | usize::from(memory)]
    }

    pub(super) fn runner(pi: bool) -> &'static Self {
        static PI: LazyLock<Catalog> = LazyLock::new(|| Catalog::build(true, false, false, false));
        static MCP: LazyLock<Catalog> =
            LazyLock::new(|| Catalog::build(false, false, false, false));
        if pi {
            &PI
        } else {
            &MCP
        }
    }

    pub(super) fn tools(&self) -> &[Tool] {
        &self.0
    }

    pub(super) fn find(&self, name: &str) -> Option<&Tool> {
        self.0.iter().find(|tool| tool.name == name)
    }

    pub(crate) fn directory(&self) -> String {
        let mut text = String::from("## E tools\nBefore first use, call `e_tool_help` with `name` and optional `operation`. For several lookups, make one call with `tools: [{name, operation?}, ...]`. Then call the registered tools directly.");
        for t in &self.0 {
            write!(text, "\n- {}: {}", t.name, t.summary).unwrap();
        }
        text
    }

    pub(crate) fn help(&self, name: &str, operation: Option<&str>) -> anyhow::Result<Value> {
        let mut help = self
            .find(name)
            .ok_or_else(|| anyhow::anyhow!("Tool not registered on this binding"))?
            .help(operation)?;
        if name == "e_bot" {
            help["observation"] = self
                .tools()
                .iter()
                .filter(|tool| tool.name.starts_with("e_session_"))
                .map(|tool| json!(tool.name))
                .collect();
        }
        if name.starts_with("e_session_") && self.find("e_bot").is_some() {
            help["scope"] = json!("current project only");
        }
        Ok(help)
    }

    fn build(pi: bool, bot: bool, shared: bool, memory: bool) -> Self {
        let mut tools = vec![];
        if shared {
            tools.push(tool(
                "e_svg",
                "Get the viewer's semantic colors and a guide to drawing static SVG diagrams in replies.",
                vec![],
            ));
            let name = text("name", "Exact unprefixed tool name from the E directory.");
            let operation = text(
                "operation",
                "One operation of a multi-operation tool. Omit for the whole tool.",
            );
            tools.push(tool(
                "e_tool_help",
                "Look up arguments, defaults and current limits. Provide name and optional operation, or tools only.",
                vec![
                    name.clone(),
                    operation.clone(),
                    Field {
                        nested: vec![name.required(), operation],
                        ..field(
                            "tools",
                            json!({"type":"array","minItems":1}),
                            "Instead of name and operation, request ordered results with help or error per entry.",
                        )
                    },
                ],
            ));
        }
        if bot {
            tools.push(bot::spec());
        } else {
            tools.extend(delegation());
            if shared {
                let fields = delegate_fields();
                tools.push(tool(
                    "e_delegate_batch",
                    "Use instead of separate e_delegate calls when parallel subagents should send one combined follow-up.",
                    vec![Field {
                        nested: fields,
                        ..field("tasks", json!({"type":"array","minItems":2,"maxItems":crate::storage::DELEGATION_BATCH_LIMIT}),
                            "Closed list of e_delegate arguments, in callback order. Every task must fit the available capacity; a member failure or cancellation does not end the wait.").required()
                    }],
                ));
            }
        }
        if shared {
            if memory {
                tools.push(memory::spec());
            }
            tools.push(tool(
                "e_workspace_config_help",
                "Look up .eagent/actions.toml for local Desktop command and process buttons.",
                vec![],
            ));
            tools.extend(history::tools(bot));
            if !bot {
                if pi {
                    tools.extend(commands());
                }
                tools.push(tool("e_spawn_session", "Start an independent main session on explicit user request.", vec![
                    text("workspace", "Existing directory, absolute or relative to the current directory.").required(),
                    field("agent", session_agents(), "Required with provider/model-id. Omit for a saved letter or match its agent."),
                    text("model", "Exact provider/model-id or one saved lowercase model letter.").required(),
                    text("reasoning_effort", "Native effort ID. Omit for the letter's saved effort or native default."),
                    text("title", "Display title. Omit for normal session naming."),
                    text("prompt", "Self-contained ordinary initial message, not a slash command. No completion callback.").required(),
                ]));
            }
        }
        if shared || pi {
            tools.push(tool("resolve_model_alias", "Look up a saved model letter and default effort.", vec![
                field("letter", json!({"type":"string","pattern":"^[a-z]$"}), if pi {
                    "One lowercase model letter. Returns agent, provider/model-id and thinking. Only Pi models are checked against the native registry."
                } else {
                    "One lowercase model letter. Returns agent, provider/model-id and thinking without checking model availability."
                }).required(),
            ]));
        }
        Self(tools)
    }
}

fn session_agents() -> Value {
    json!({"type":"string","enum":Targets::SESSIONS.map(BackendId::name)})
}

fn label(default: &'static str) -> Field {
    field(
        "label",
        json!({"type":"string","minLength":1,"maxLength":LABEL_LIMIT}),
        default,
    )
}

fn delegate_fields() -> Vec<Field> {
    vec![
            field("agent", json!({"type":"string","enum":Targets.names()}), "Choose an available agent from targets. Use only its listed optional_execution_limits for execution.").required(),
            field("prompt", json!({"type":"string","minLength":1,"maxLength":MAX_SUMMARY_BYTES}), "Self-contained task brief without secrets. The child has no parent history; the size limit is in UTF-8 bytes.").required(),
            field("execution", json!({"type":"string","enum":LIMITS.map(|(key, _)| key)}), e_runtime::delegation_guidance::EXECUTION_GUIDANCE),
            label("Status label, letters or digits only. Omit for an automatic task label."),
            text("worktree", "Exact directory name or absolute path of an existing project worktree. Never combine with cwd. Omit both to inherit the parent's directory."),
            text("cwd", "Existing project worktree root, absolute or relative to the parent. Alternative to worktree; omit when specifying worktree."),
            text("profile", "Local Codex only, outside Bot assignments. Use a user-requested name from CODEX_HOME/<name>.config.toml with model_provider. Replaces model and reasoning_effort; omit both. No automatic fallback."),
            text("model", "Exact provider/model-id. Without profile, omit to inherit a same-agent model when available, otherwise use native selection. Required on Bot assignments; omit for DSH."),
            text("reasoning_effort", "Native effort ID; requires an explicit or inherited model. Omit for native default or DSH. On Bot assignments follow the enabled route's effort policy."),
    ]
}

fn delegation() -> [Tool; 3] {
    let task = id(
        "task_id",
        "Task ID returned by e_delegate or e_delegate_batch.",
    )
    .required();
    [
        tool(
            "e_delegate",
            "Launch a subagent; completion arrives as a follow-up.",
            delegate_fields(),
        ),
        tool(
            "e_task_status",
            "Inspect a subtask without consuming its result.",
            vec![task.clone()],
        ),
        tool(
            "e_task_cancel",
            "Interrupt a subtask; the outcome arrives later.",
            vec![task],
        ),
    ]
}

fn commands() -> [Tool; 3] {
    let task = id("task_id", "Background command ID returned by e_command.").required();
    [
        tool("e_command", "Run native Bash in the background.", vec![
            text("command", "Bash command line to run.").required(),
            text("cwd", "Existing directory, absolute or relative to the current directory. Omit to stay there."),
            field("timeout", json!({"type":"integer","minimum":1,"maximum":86400}), "Timeout in seconds. Default 3600."),
            label("Status label, letters or digits only. Default Command."),
        ]),
        tool("e_command_status", "Read a background command log.", vec![task.clone(),
            field("offset", json!({"type":"integer","minimum":0}), "Start byte offset. Omit for the tail.")]),
        tool("e_command_cancel", "Cancel a background command.", vec![task]),
    ]
}
