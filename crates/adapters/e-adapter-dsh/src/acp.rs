use std::{collections::HashMap, path::PathBuf, time::Duration};

use e_agent_kernel::timing::{startup_budget, startup_stage, Budget, StartupStage};
use e_runtime::{
    agent::{
        dsh_notice, ActivityState, AgentStatus, AttachedSession, ContentBlock, InteractionEvent,
        MessageSource, ModelSelection, SessionEvent, TimelineEvent, TimelineFact, TimelineRecord,
        ToolCapability,
    },
    tool_observation::{Operand, Shell, ToolCall, ToolInvocation, ToolResult},
    AgentEvent, ApprovalAction, ApprovalDecision, ApprovalField, ApprovalKey, ApprovalReview,
    ApprovalScope, BackendId, Binding, Capabilities, HostMcpServer, OperationId, RuntimeError,
    RuntimeErrorKind, RuntimeEventKind, RuntimeHandle, Support,
};
use serde_json::{json, Value};
use tokio::time::Instant;

use e_agent_acp::permission::Acp;
use e_agent_acp::{rpc_error, session as acp, Frame, ProcessError, Transport};

use super::{
    catalog::{Catalog, EFFORT, MODEL},
    continuation,
};

mod dispatch;
mod display;
pub use dispatch::{open_dispatch, open_shared_dispatch};

const BACKEND: BackendId = BackendId::Dsh;
const CONFIG_LIMIT: Duration = e_agent_kernel::timing::CONTROL_TIMEOUT;
const MAX_TOOLS: usize = 128;
pub const MAX_TEXT: usize = 256 * 1024;

pub fn configured_executable() -> Option<PathBuf> {
    std::env::var_os("EAGENT_DSH_ACP_EXECUTABLE").map(PathBuf::from)
}

pub fn locate_executable(override_path: Option<PathBuf>) -> Option<PathBuf> {
    use e_runtime::platform::is_executable;
    if let Some(path) = override_path {
        return (is_executable(&path)
            && (!cfg!(windows)
                || path.extension().is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("cmd")
                })))
        .then_some(path);
    }
    #[cfg(windows)]
    return std::env::split_paths(&e_runtime::platform::search_path())
        .flat_map(|dir| ["dsh.exe", "dsh.cmd"].map(|name| dir.join(name)))
        .find(|path| is_executable(path));
    #[cfg(unix)]
    e_runtime::platform::find_executable("dsh")
}

pub(super) fn command(
    executable: &std::path::Path,
    cwd: &std::path::Path,
) -> tokio::process::Command {
    let mut cmd = e_runtime::background_process::async_command(executable);
    cmd.args(["--profile", "acp"]).current_dir(cwd);
    cmd
}

fn launch_transport(
    cwd: &std::path::Path,
    executable: Option<PathBuf>,
) -> Result<Transport, RuntimeError> {
    let hint = executable.as_ref().map(|path| format!(
        "DSH executable {} is not usable; configure an absolute launcher path in EAGENT_DSH_ACP_EXECUTABLE.",
        path.display()
    ));
    let executable = locate_executable(executable)
        .ok_or_else(|| install_hint(hint.as_deref().unwrap_or(dsh_notice::MISSING)))?;
    let cmd = command(&executable, cwd);
    Transport::spawn(cmd, "DSH", 8 * 1024 * 1024).map_err(|cause| {
        let (stage, cause) = match cause {
            ProcessError::Spawn(cause) => ("launch", cause),
            ProcessError::Own(cause) => ("contain", cause),
        };
        err(format!(
            "Cannot {stage} {} --profile acp: {cause}",
            executable.display()
        ))
    })
}

struct Prompt {
    id: u64,
    operation: OperationId,
    text: Option<String>,
    next_message: u64,
    tools: HashMap<String, Tool>,
    settled: std::collections::HashSet<String>,
    approvals: std::collections::VecDeque<Pending>,
    decisions: u64,
}

struct Tool {
    invocation: ToolInvocation,
    result: ToolResult,
    label: String,
    input: Option<Value>,
    kind: Option<String>,
    native_command: bool,
    evidence: e_agent_acp::tool::Evidence,
}

fn merged_input(previous: Option<&Value>, raw: &Value) -> Option<Value> {
    if raw.is_null() {
        return previous.cloned();
    }
    let mut input = previous.cloned().unwrap_or_else(|| json!({}));
    input.as_object_mut()?.extend(raw.as_object()?.clone());
    (input.to_string().len() <= 64 * 1024).then_some(input)
}

fn public_call(update: &Value, previous: Option<&ToolCall>) -> ToolCall {
    use e_agent_acp::tool;
    let raw = &update["rawInput"];
    if previous.is_none() {
        if let Some(call) = display::generic(update) {
            return call;
        }
    }
    // Raw arguments belong to the permission review, not to the transcript or Preview.
    let mut call = tool::call(update, &Value::Null, previous);
    if let ToolCall::Command { shell, command, .. } = &mut call {
        let identity = Shell::explicit(raw["shell"].as_str().or_else(|| raw["Shell"].as_str()));
        if *shell == Shell::Unknown && !matches!(identity, Shell::Custom(_) | Shell::Unknown) {
            *shell = identity;
        }
        if let Some(line) = tool::command_line(raw) {
            if *shell == Shell::Pwsh {
                return ToolCall::command(Shell::Pwsh, Some(line), None);
            }
            *command = Operand::Withheld;
        }
    }
    call
}

struct Pending {
    event: InteractionEvent,
    tool: String,
    id: Value,
    key: ApprovalKey,
    allow: String,
    deny: Option<String>,
}

pub(super) async fn initialize(io: &mut Transport, limit: Duration) -> Result<Value, RuntimeError> {
    let initialized = setup(
        io,
        "initialize",
        json!({"protocolVersion":1,"clientCapabilities":{}}),
        limit,
    )
    .await?;
    if initialized["protocolVersion"] != 1 || !initialized["agentCapabilities"].is_object() {
        return Err(install_hint(dsh_notice::INCOMPATIBLE));
    }
    Ok(initialized)
}

pub(super) async fn new_session(
    io: &mut Transport,
    params: Value,
    limit: Duration,
) -> Result<(String, Option<Catalog>), RuntimeError> {
    let created = setup(io, "session/new", params, limit).await?;
    let session = identifier(&created["sessionId"])
        .ok_or_else(|| err("DSH ACP did not return a valid session ID"))?
        .to_owned();
    let catalog =
        Catalog::parse(&created).ok_or_else(|| err("DSH returned malformed ACP model options"))?;
    Ok((session, catalog))
}

type Prepared = (
    String,
    Option<Catalog>,
    Vec<String>,
    Option<continuation::Head>,
);

async fn prepare(
    io: &mut Transport,
    cwd: &std::path::Path,
    initial_route: Option<ModelSelection>,
    host_mcp: Option<HostMcpServer>,
    guidance: Option<e_agent_adapter::mcp::Guidance>,
    events: &e_runtime::RuntimeEventSender,
    continuity: &dispatch::Continuity,
) -> Result<Option<Prepared>, RuntimeError> {
    let budget = startup_budget(BACKEND, Instant::now().into_std());
    let initialized = initialize(io, startup_limit(budget, StartupStage::Initialize)).await?;
    let mcp = match &host_mcp {
        Some(mcp) if initialized["agentCapabilities"]["mcpCapabilities"]["http"] == true => {
            vec![e_agent_acp::http_mcp(mcp)]
        }
        Some(_) => return Err(err("DSH ACP did not advertise HTTP MCP support")),
        None => Vec::new(),
    };
    #[allow(unused_mut)]
    let mut params = json!({"cwd":cwd,"mcpServers":mcp});
    #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
    if let Some(server) = (initialized["agentCapabilities"]["mcpCapabilities"]["http"] == true)
        .then(|| e_agent_adapter::acceptance::playwright_acp(cwd))
        .flatten()
    {
        params["mcpServers"]
            .as_array_mut()
            .expect("ACP MCP list")
            .push(server);
    }
    let qualified = params["mcpServers"]
        .as_array()
        .is_some_and(|servers| servers.len() == 1)
        && initialized["agentInfo"]["name"] == "deepseek-harness-acp"
        && initialized["agentInfo"]["version"] == "0.0.1"
        && initialized["agentCapabilities"]["loadSession"].as_bool() != Some(true)
        && ["list", "resume", "close"]
            .into_iter()
            .all(|name| initialized["agentCapabilities"]["sessionCapabilities"][name].is_object());
    let reuse = continuity.candidate.as_ref();
    let (session, mut catalog) = if let Some(candidate) = reuse {
        let Some(scope) = continuity.scope.as_ref().filter(|_| qualified) else {
            return Ok(None);
        };
        let listed = list_target(io, cwd, candidate, budget).await?;
        let prefix = match scope.preflight(candidate).await {
            Ok(prefix) => prefix,
            Err(continuation::Refusal::Stale) => return Ok(None),
            Err(continuation::Refusal::Unverified) => return Err(unverified_restore()),
        };
        if !listed {
            // A still-present artifact may be absent from the list because it is active.
            return Err(unverified_restore());
        }
        params["sessionId"] = json!(candidate.session);
        let response = continuation_request(io, "session/resume", params, budget).await?;
        if response
            .as_object()
            .is_none_or(|r| r.len() != 1 || !r.contains_key("configOptions"))
        {
            return Err(unverified_restore());
        }
        let catalog = Catalog::parse(&response)
            .flatten()
            .ok_or_else(unverified_restore)?;
        scope
            .resumed(candidate, prefix)
            .await
            .ok_or_else(unverified_restore)?;
        (candidate.session.clone(), Some(catalog))
    } else {
        new_session(io, params, startup_limit(budget, StartupStage::Session)).await?
    };
    let instructions = guidance
        .map(|compose| compose(host_mcp.is_some()))
        .transpose()
        .map_err(err)?
        .unwrap_or_default();
    if let Some(target) = initial_route {
        select_route(io, &session, &mut catalog, &target, budget, reuse.is_some()).await?;
    }
    let current = catalog.as_ref().map(|c| &c.current);
    let profile = continuity
        .scope
        .as_ref()
        .filter(|_| qualified && current.is_some_and(continuation::qualified_route));
    let head = if let Some(candidate) = reuse {
        let Some(scope) = profile else {
            return Ok(None);
        };
        match scope.restore(candidate).await {
            Ok(head) => Some(head),
            Err(continuation::Refusal::Stale) => return Ok(None),
            Err(continuation::Refusal::Unverified) => return Err(unverified_restore()),
        }
    } else if let Some(scope) = profile {
        scope.empty(&session).await
    } else {
        None
    };
    events
        .send(
            None,
            RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Attached(
                AttachedSession {
                    protocol_version: Some(1),
                    max_frame_bytes: None,
                    id: session.clone(),
                    status: AgentStatus::Idle,
                    provider: current.map(|m| m.provider.clone()),
                    model: current.map(|m| m.model.clone()),
                    mode: None,
                    title: None,
                    workspace: cwd.to_str().map(str::to_owned),
                },
            ))),
        )
        .await?;
    if let Some(catalog) = &catalog {
        events
            .send(
                None,
                RuntimeEventKind::Agent(AgentEvent::Catalog(catalog.event())),
            )
            .await?;
    }
    let available = || Support::Available {
        constraints: Vec::new(),
    };
    events
        .send(
            None,
            RuntimeEventKind::Ready(Capabilities {
                approvals: available(),
                prompt_admission: available(),
                prompt_settlement: available(),
                ..Capabilities::default()
            }),
        )
        .await?;
    Ok(Some((session, catalog, instructions, head)))
}

fn unverified_restore() -> RuntimeError {
    route_uncertain("DSH could not verify exclusive native continuation; no input was sent")
}

async fn list_target(
    io: &mut Transport,
    cwd: &std::path::Path,
    candidate: &continuation::Candidate,
    budget: Budget,
) -> Result<bool, RuntimeError> {
    let mut cursor: Option<String> = None;
    let mut seen = std::collections::HashSet::new();
    let mut reported = None;
    for _ in 0..8 {
        // Do not scope the query by cwd: compare the reported cwd on the exact ID.
        let params = cursor
            .as_ref()
            .map_or_else(|| json!({}), |cursor| json!({"cursor":cursor}));
        let page = continuation_request(io, "session/list", params, budget).await?;
        let entries = page["sessions"]
            .as_array()
            .filter(|rows| rows.len() <= 200)
            .ok_or_else(unverified_restore)?;
        for row in entries {
            let id = identifier(&row["sessionId"]).ok_or_else(unverified_restore)?;
            if id == candidate.session {
                let workspace = row["cwd"].as_str().ok_or_else(unverified_restore)?;
                if reported.replace(workspace.to_owned()).is_some() {
                    return Err(unverified_restore());
                }
            }
        }
        let Some(next) = page.get("nextCursor").filter(|value| !value.is_null()) else {
            let Some(reported) = reported else {
                return Ok(false);
            };
            return match continuation::same_cwd(cwd, &reported).await {
                Some(true) => Ok(true),
                _ => Err(unverified_restore()),
            };
        };
        let next = next
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .ok_or_else(unverified_restore)?;
        if !seen.insert(next.to_owned()) {
            return Err(unverified_restore());
        }
        cursor = Some(next.into());
    }
    Err(unverified_restore())
}

async fn continuation_request(
    io: &mut Transport,
    method: &str,
    params: Value,
    budget: Budget,
) -> Result<Value, RuntimeError> {
    // This profile's resume is config-only, not ACP load. No replay calls,
    // asynchronous work or unexpected responses may enter the live dispatcher.
    tokio::time::timeout(startup_limit(budget, StartupStage::Session), async {
        let expected = io.request(method, params).await?;
        match io.recv().await? {
            Frame::Reply {
                id,
                result: Ok(result),
            } if id == expected => Ok(result),
            Frame::Reply {
                id,
                result: Err(cause),
            } if id == expected && cause.code == -32000 => Err(err(dsh_notice::AUTH)),
            _ => Err(unverified_restore()),
        }
    })
    .await
    .map_err(|_| unverified_restore())?
}

fn route_uncertain(message: &str) -> RuntimeError {
    error(RuntimeErrorKind::Uncertain, message)
}

async fn select_route(
    io: &mut Transport,
    session: &str,
    catalog: &mut Option<Catalog>,
    target: &ModelSelection,
    budget: Budget,
    resumed: bool,
) -> Result<(), RuntimeError> {
    let unavailable = || {
        error(
            RuntimeErrorKind::Rejected,
            "DSH did not advertise the requested model or reasoning effort",
        )
    };
    let current = catalog.as_mut().ok_or_else(unavailable)?;
    let value = current.value(target).ok_or_else(unavailable)?.to_owned();
    let changes_model =
        current.current.provider != target.provider || current.current.model != target.model;
    if changes_model {
        *current = set_option(io, session, MODEL, &value, budget, resumed).await?;
        if current.current.provider != target.provider || current.current.model != target.model {
            return Err(route_uncertain("DSH did not confirm the requested model"));
        }
    }
    if let Some(effort) = &target.reasoning_effort {
        if !current.supports_effort(effort) {
            return Err(if changes_model {
                route_uncertain(
                    "DSH changed model but did not advertise the requested reasoning effort",
                )
            } else {
                unavailable()
            });
        }
        if current.current.reasoning_effort.as_ref() != Some(effort) {
            *current = set_option(io, session, EFFORT, effort, budget, resumed).await?;
            if current.current != *target {
                return Err(route_uncertain(
                    "DSH did not confirm the requested model and reasoning effort",
                ));
            }
        }
    } else if resumed && !changes_model && current.current.reasoning_effort.is_some() {
        let has_provider_default = current.supports_effort("");
        *current = if has_provider_default {
            set_option(io, session, EFFORT, "", budget, resumed).await?
        } else {
            // Resume retains the last explicit effort; selecting the model resolves its default.
            set_option(io, session, MODEL, &value, budget, resumed).await?
        };
        if current.current.provider != target.provider
            || current.current.model != target.model
            || (has_provider_default && current.current.reasoning_effort.is_some())
        {
            return Err(route_uncertain(
                "DSH did not confirm the model's default reasoning effort",
            ));
        }
    }
    Ok(())
}

async fn set_option(
    io: &mut Transport,
    session: &str,
    config: &str,
    value: &str,
    budget: Budget,
    resumed: bool,
) -> Result<Catalog, RuntimeError> {
    let failed = || {
        route_uncertain(
            "DSH ACP did not confirm the requested configuration change; no input was sent",
        )
    };
    let method = "session/set_config_option";
    let params = json!({"sessionId":session,"configId":config,"value":value});
    let response = if resumed {
        continuation_request(io, method, params, budget).await
    } else {
        setup(
            io,
            method,
            params,
            startup_limit(budget, StartupStage::Control),
        )
        .await
    }
    .map_err(|_| failed())?;
    Catalog::parse(&response).flatten().ok_or_else(failed)
}

fn install_hint(message: &str) -> RuntimeError {
    err(format!("{message} {}", dsh_notice::INSTALL))
}

fn startup_limit(budget: Budget, stage: StartupStage) -> Duration {
    startup_stage(BACKEND, stage, budget, Instant::now().into_std())
}

async fn setup(
    io: &mut Transport,
    method: &str,
    params: Value,
    limit: Duration,
) -> Result<Value, RuntimeError> {
    io.exchange(
        method,
        params,
        limit,
        |_, _| Ok(()),
        |id, method, _| {
            if method == "session/request_permission" {
                permission(id, None)
            } else {
                rpc_error(id, -32601, "Unsupported DSH ACP client method")
            }
        },
    )
    .await
    .map_err(|cause| match cause.kind {
        RuntimeErrorKind::Uncertain => err(dsh_notice::TIMEOUT),
        RuntimeErrorKind::Transport if method == "initialize" => install_hint(dsh_notice::STARTUP),
        _ => err(format!("DSH --profile acp {method}: {cause}")),
    })?
    .map_err(|cause| match cause.code {
        -32000 => err(dsh_notice::AUTH),
        -32601 => install_hint(dsh_notice::INCOMPATIBLE),
        code => err(format!("DSH --profile acp {method} failed (RPC {code})")),
    })
}

fn project_update<'a>(
    p: &mut Prompt,
    update: &'a Value,
    facts: &mut Vec<TimelineFact>,
) -> Result<Option<&'a str>, RuntimeError> {
    let op = p.operation;
    let mut retire = None;
    let projection = match update["sessionUpdate"].as_str() {
        Some("agent_message_chunk" | "agent_thought_chunk")
            if acp::is_text_block(&update["content"]) =>
        {
            let text = acp::text(&update["content"])
                .filter(|s| s.len() <= MAX_TEXT)
                .ok_or_else(|| err("Invalid DSH ACP text update"))?;
            let (text, reasoning, content) = if update["sessionUpdate"] == "agent_message_chunk" {
                (
                    text.to_owned(),
                    String::new(),
                    ContentBlock::Text(text.into()),
                )
            } else {
                (
                    String::new(),
                    text.to_owned(),
                    ContentBlock::Reasoning(text.into()),
                )
            };
            // These DSH blocks are already displayable. Give each its own display identity.
            let step = p.next_message;
            p.next_message += 1;
            TimelineFact::AssistantMessage {
                saved_sequence: None,
                text,
                reasoning,
                content: vec![content],
                turn: Some(op.0),
                step: Some(step),
                usage: None,
            }
        }
        Some("tool_call" | "tool_call_update") => {
            let initial = update["sessionUpdate"] == "tool_call";
            let state = match update["status"].as_str() {
                Some("completed") => Some(ActivityState::Success),
                Some("failed") => Some(ActivityState::Failure),
                Some("cancelled") => Some(ActivityState::Cancelled),
                _ => None,
            };
            let Some(id) = identifier(&update["toolCallId"]) else {
                if !initial && state.is_none() {
                    return Ok(None);
                }
                return Err(err("Invalid DSH ACP tool identity"));
            };
            if p.settled.contains(id) {
                return Ok(None);
            }
            let initial = initial && !p.tools.contains_key(id);
            if state.is_some() && p.settled.len() >= 4096 {
                return Err(err("Excess DSH ACP tool identities"));
            }
            if initial {
                let label = identifier(&update["title"]);
                if p.tools.len() >= MAX_TOOLS {
                    return Err(err("Excess DSH ACP tool calls"));
                }
                p.tools.insert(
                    id.into(),
                    Tool {
                        invocation: public_call(update, None).invoke(
                            id,
                            if update["status"] == "in_progress" {
                                ActivityState::Running
                            } else {
                                ActivityState::Waiting
                            },
                        ),
                        evidence: Default::default(),
                        result: ToolResult::default(),
                        label: label.unwrap_or("ACP tool").into(),
                        kind: identifier(&update["kind"]).map(str::to_owned),
                        native_command: label.is_some()
                            && update["kind"] == "execute"
                            && update["_meta"].is_null()
                            && update["name"].is_null(),
                        input: None,
                    },
                );
            }
            let Some(tool) = p.tools.get_mut(id) else {
                if state.is_some() {
                    // A late announcement cannot reopen this ID for consent.
                    p.settled.insert(id.to_owned());
                }
                return Ok(None);
            };
            let conflict = !tool.evidence.observe(update);
            if !update["rawInput"].is_null() {
                tool.input = merged_input(tool.input.as_ref(), &update["rawInput"]);
            }
            if !initial
                && ((!update["kind"].is_null() && update["kind"].as_str() != tool.kind.as_deref())
                    || !update["_meta"].is_null()
                    || !update["name"].is_null())
            {
                tool.native_command = false;
                tool.input = None;
            }
            e_agent_acp::tool::observe_result(&mut tool.result, update, display::PREVIEW_BYTES);
            let changed = if initial {
                Some(display::initial(&tool.invocation, update))
            } else if conflict {
                None
            } else {
                let next = public_call(update, Some(&tool.invocation.call));
                let next_state = match update["status"].as_str() {
                    Some("pending") => ActivityState::Waiting,
                    Some("in_progress") => ActivityState::Running,
                    _ => tool.invocation.state,
                };
                (next != tool.invocation.call || next_state != tool.invocation.state).then(|| {
                    tool.invocation.state = next_state;
                    tool.invocation.call = next;
                    tool.invocation.clone().fact()
                })
            };
            if conflict || state.is_some() {
                retire = Some(id);
            }
            facts.extend(changed);
            let Some(state) = state else {
                return Ok(retire);
            };
            p.settled.insert(id.to_owned());
            let tool = p.tools.remove(id).expect("owned tool");
            tool.result.project(id.into(), state, false)
        }
        _ => return Ok(None),
    };
    facts.push(projection);
    Ok(retire)
}

fn review(binding: Binding, p: &mut Prompt, id: Value, params: &Value) -> Option<Pending> {
    let call = &params["toolCall"];
    let tool_id = identifier(&call["toolCallId"])?;
    let tool = p.tools.get_mut(tool_id)?;
    if tool_id.starts_with("interaction_")
        || (!call["status"].is_null()
            && !matches!(call["status"].as_str(), Some("pending" | "in_progress")))
        || (!call["kind"].is_null() && !call["kind"].is_string())
        || (!call["title"].is_null() && !call["title"].is_string())
    {
        return None;
    }
    let (allow, deny) = Acp::choices(&params["options"])?;
    use e_agent_acp::permission::{AcpCall, Handler};
    let kind = call["kind"].as_str().or(tool.kind.as_deref());
    let conflict = !tool.evidence.observe(call);
    if tool.evidence.consent
        || (!call["rawInput"].is_null() && !call["rawInput"].is_object())
        || (conflict
            && matches!(kind, Some("execute" | "read" | "edit" | "move" | "delete"))
            && !e_agent_acp::tool::Evidence::default()
                .observe(&json!({"rawInput":call["rawInput"]})))
    {
        return None;
    }
    let mut label = call["title"].as_str().unwrap_or(&tool.label).to_owned();
    let conflict = conflict
        || call["kind"]
            .as_str()
            .is_some_and(|kind| Some(kind) != tool.kind.as_deref())
        || label != tool.label;
    // Prior arguments may fill omissions only when the callback agrees with the announcement.
    let prior = tool.input.as_ref().filter(|_| !conflict);
    let raw = merged_input(prior, &call["rawInput"]);
    let empty = serde_json::Map::new();
    let input = raw.as_ref().and_then(Value::as_object).unwrap_or(&empty);
    p.decisions += 1;
    let key = ApprovalKey {
        binding,
        request_id: format!("dsh-{}-{}", p.operation.0, p.decisions),
    };
    let mut review = ApprovalReview {
        automation: None,
        key: key.clone(),
        action: ApprovalAction::Permission,
        scope: ApprovalScope::Once,
        policy_reason: None,
        child_task: None,
        fields: input
            .iter()
            .map(|(name, value)| ApprovalField {
                label: name.clone(),
                value: value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string()),
            })
            .collect(),
        reason: input
            .get("justification")
            .and_then(Value::as_str)
            .map(str::to_owned),
    };
    let command = tool.native_command
        && call.as_object().is_some_and(|c| c.len() == 1)
        && params["_meta"].is_null()
        && input
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        && input
            .get("cwd")
            .and_then(Value::as_str)
            .is_some_and(e_agent_adapter::path::is_absolute)
        && input
            .keys()
            .all(|k| matches!(k.as_str(), "command" | "cwd" | "shell" | "justification"));
    let operation = Acp.operation(AcpCall {
        kind,
        mcp: Acp::mcp(call),
        command: input.get("command").and_then(Value::as_str),
        exact: command && !input.contains_key("shell"),
    });
    // The live one-time DSH callback is sufficient for Full, not for inspection auto-approval.
    review.automation = Acp::correlate(
        operation.or(Some(e_runtime::ToolOperation::Native)),
        conflict,
    )
    .ok()?;
    if !review.is_reviewable(&label) {
        label = "DSH native tool".into();
        review = e_agent_adapter::permission::full_only(key.clone(), ApprovalAction::Permission);
    }
    Some(Pending {
        id,
        tool: tool_id.into(),
        key: key.clone(),
        allow,
        deny,
        event: InteractionEvent::Approval {
            id: key.request_id,
            capability: ToolCapability::Generic,
            label,
            reason: "Native DSH one-time permission".into(),
            review: Some(review),
        },
    })
}

fn identifier(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| {
        !text.trim().is_empty() && text.len() <= 256 && !text.chars().any(char::is_control)
    })
}

fn permission(id: Value, selected: Option<&str>) -> Value {
    e_agent_acp::permission::Acp::response(&id, selected)
}

fn err(text: impl Into<String>) -> RuntimeError {
    error(RuntimeErrorKind::Transport, text)
}

fn error(kind: RuntimeErrorKind, text: impl Into<String>) -> RuntimeError {
    RuntimeError::new(kind, text)
}
