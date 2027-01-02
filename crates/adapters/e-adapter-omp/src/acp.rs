use std::{collections::HashMap, path::PathBuf, time::Duration};

use e_agent_kernel::timing::{startup_budget, startup_stage, Budget, StartupStage};
use e_runtime::{
    agent::{
        ActivityState, AgentStatus, AttachedSession, ContentBlock, InteractionEvent, MessageSource,
        ModelSelection, SessionEvent, TimelineEvent, TimelineFact, TimelineRecord, ToolCapability,
    },
    tool_observation::{Shell, ToolCall, ToolInvocation, ToolResult},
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
    omp_notice,
};

mod continuation;
mod dispatch;

pub use dispatch::{open_dispatch, open_shared_dispatch};

const BACKEND: BackendId = BackendId::Omp;
const CONFIG_LIMIT: Duration = e_agent_kernel::timing::CONTROL_TIMEOUT;
const MAX_TOOLS: usize = 128;
pub const MAX_TEXT: usize = 256 * 1024;

pub fn configured_executable() -> Option<PathBuf> {
    std::env::var_os("EAGENT_OMP_ACP_EXECUTABLE").map(PathBuf::from)
}

pub fn locate_executable(override_path: Option<PathBuf>) -> Option<PathBuf> {
    use e_runtime::platform::is_executable;
    if let Some(path) = override_path {
        return (path.is_absolute()
            && is_executable(&path)
            && (!cfg!(windows)
                || path.extension().is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("cmd")
                })))
        .then_some(path);
    }
    #[cfg(windows)]
    return std::env::split_paths(&e_runtime::platform::search_path())
        .flat_map(|dir| ["omp.exe", "omp.cmd"].map(|name| dir.join(name)))
        .find(|path| is_executable(path));
    #[cfg(unix)]
    e_runtime::platform::find_executable("omp")
}

pub(super) fn command(
    executable: &std::path::Path,
    cwd: &std::path::Path,
) -> tokio::process::Command {
    let mut cmd = e_runtime::background_process::async_command(executable);
    cmd.args(["acp", "--approval-mode", "always-ask"])
        .current_dir(cwd);
    cmd
}

fn launch_transport(
    cwd: &std::path::Path,
    executable: Option<PathBuf>,
    scope: Option<&continuation::Scope>,
) -> Result<(Transport, tempfile::TempPath), RuntimeError> {
    let hint = executable.as_ref().map(|path| format!(
        "OMP executable {} is not usable; configure an absolute launcher path in EAGENT_OMP_ACP_EXECUTABLE.",
        path.display()
    ));
    let executable = locate_executable(executable)
        .ok_or_else(|| install_hint(hint.as_deref().unwrap_or(omp_notice::MISSING)))?;
    // Grouped MCP namespaces trigger an auxiliary model request before route confirmation.
    let config = tempfile::Builder::new()
        .suffix(".yml")
        .tempfile()
        .map_err(|_| err("Cannot create isolated OMP configuration"))?
        .into_temp_path();
    // Bash backgrounds nested MCP commands as soon as a permission callback opens,
    // even if the broker immediately approves it. Keep these calls on ACP directly.
    std::fs::write(
        &config,
        "mcp:\n  namespaceThreshold: 0\n  evalNamespaces: false\ntools:\n  commands: false\n",
    )
    .map_err(|_| err("Cannot write isolated OMP configuration"))?;
    let mut cmd = command(&executable, cwd);
    cmd.arg("--config").arg(&config);
    if let Some(scope) = scope {
        scope.configure(&mut cmd);
    }

    Transport::spawn(cmd, "OMP", 8 * 1024 * 1024)
        .map(|io| (io, config))
        .map_err(|cause| {
            let (stage, cause) = match cause {
                ProcessError::Spawn(cause) => ("launch", cause),
                ProcessError::Own(cause) => ("contain", cause),
            };
            err(format!(
                "Cannot {stage} {} acp: {cause}",
                executable.display()
            ))
        })
}

struct Prompt {
    id: u64,
    operation: OperationId,
    text: Option<String>,
    next_message: u64,
    segment: String,
    thinking: bool,
    tools: HashMap<String, Tool>,
    settled: std::collections::HashSet<String>,
    approvals: std::collections::VecDeque<Pending>,
    decisions: u64,
}

impl Prompt {
    fn flush_segment(&mut self) -> Option<TimelineFact> {
        if self.segment.is_empty() {
            return None;
        }
        let step = self.next_message;
        self.next_message += 1;
        let body = std::mem::take(&mut self.segment);
        let (text, reasoning) = if self.thinking {
            (String::new(), body)
        } else {
            (body, String::new())
        };
        Some(TimelineFact::AssistantMessage {
            saved_sequence: None,
            text,
            reasoning,
            content: Vec::new(),
            turn: Some(self.operation.0),
            step: Some(step),
            usage: None,
        })
    }
}

struct Tool {
    invocation: ToolInvocation,
    result: ToolResult,
    label: String,
    input: Option<Value>,
    kind: Option<String>,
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
    let raw = &update["rawInput"];
    let mut call = e_agent_acp::tool::call(update, raw, previous);
    if update["name"] == "bash" {
        if let ToolCall::Command { shell, .. } = &mut call {
            *shell = Shell::Bash;
        }
    }
    call
}
struct Pending {
    side_request: bool,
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
    if initialized["agentInfo"]["name"] != "omp"
        || initialized["protocolVersion"] != 1
        || !initialized["agentCapabilities"].is_object()
    {
        return Err(install_hint(omp_notice::INCOMPATIBLE));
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
        .ok_or_else(|| err("OMP ACP did not return a valid session ID"))?
        .to_owned();
    let catalog =
        Catalog::parse(&created).ok_or_else(|| err("OMP returned malformed ACP model options"))?;
    Ok((session, catalog))
}

type Prepared = (
    String,
    Option<Catalog>,
    Option<std::sync::Arc<continuation::Live>>,
);
async fn prepare(
    io: &mut Transport,
    cwd: &std::path::Path,
    initial_route: Option<ModelSelection>,
    host_mcp: Option<HostMcpServer>,
    scope: Option<std::sync::Arc<continuation::Scope>>,
    resume: Option<(e_runtime::NativeContinuation, continuation::Journal)>,
    events: &e_runtime::RuntimeEventSender,
) -> Result<Option<Prepared>, RuntimeError> {
    let budget = startup_budget(BACKEND, Instant::now().into_std());
    let initialized = initialize(io, startup_limit(budget, StartupStage::Initialize)).await?;
    let mcp = match &host_mcp {
        Some(mcp) if initialized["agentCapabilities"]["mcpCapabilities"]["http"] == true => {
            vec![e_agent_acp::http_mcp(mcp)]
        }
        Some(_) => return Err(err("OMP ACP did not advertise HTTP MCP support")),
        None => Vec::new(),
    };
    let scope = scope.filter(|_| continuation::capable(&initialized));
    let session_limit = startup_limit(budget, StartupStage::Session);
    let resumed = resume.is_some();
    let (session, mut catalog, previous) = if let Some((candidate, journal)) = resume {
        if scope.is_none() {
            return Ok(None);
        }
        let session = candidate.source_id;
        let response = continuation::load(
            io,
            json!({"sessionId":session,"cwd":cwd,"mcpServers":mcp}),
            &session,
            &journal,
            session_limit,
        )
        .await?;
        let catalog = Catalog::parse(&response).ok_or_else(continuation::unverified)?;
        (session, catalog, Some(journal))
    } else {
        let (session, catalog) =
            new_session(io, json!({"cwd":cwd,"mcpServers":mcp}), session_limit).await?;
        (session, catalog, None)
    };
    if let Some(target) = initial_route {
        select_route(io, &session, &mut catalog, &target, budget).await?;
    }
    let live = if let Some(scope) = scope {
        let matching_route = catalog
            .as_ref()
            .is_some_and(|c| continuation::qualified_route(&c.current));
        if let Some(prior) = previous {
            if !matching_route {
                return Err(continuation::unverified());
            }
            let journal = scope
                .activated(session.clone(), prior)
                .await
                .map_err(|_| continuation::unverified())?;
            Some((
                scope.native(&session),
                continuation::Live::new(scope, journal),
            ))
        } else if matching_route {
            scope.baseline(session.clone()).await.map(|journal| {
                (
                    scope.native(&session),
                    continuation::Live::new(scope, journal),
                )
            })
        } else {
            None
        }
    } else {
        None
    };
    if resumed && live.is_none() {
        return Err(continuation::unverified());
    }
    let current = catalog.as_ref().map(|c| &c.current);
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
    let live = if let Some((reference, live)) = live {
        events
            .send(None, RuntimeEventKind::Continuation(reference))
            .await?;
        Some(live)
    } else {
        None
    };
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
    Ok(Some((session, catalog, live)))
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
) -> Result<(), RuntimeError> {
    let unavailable = || {
        error(
            RuntimeErrorKind::Rejected,
            "OMP did not advertise the requested model or reasoning effort",
        )
    };
    let current = catalog.as_mut().ok_or_else(unavailable)?;
    let value = current.value(target).ok_or_else(unavailable)?.to_owned();
    let changes_model =
        current.current.provider != target.provider || current.current.model != target.model;
    if changes_model {
        *current = set_option(io, session, MODEL, &value, budget).await?;
        if current.current.provider != target.provider || current.current.model != target.model {
            return Err(route_uncertain("OMP did not confirm the requested model"));
        }
    }
    if let Some(effort) = &target.reasoning_effort {
        if !current.supports_effort(effort) {
            return Err(if changes_model {
                route_uncertain(
                    "OMP changed model but did not advertise the requested reasoning effort",
                )
            } else {
                unavailable()
            });
        }
        if current.current.reasoning_effort.as_ref() != Some(effort) {
            *current = set_option(io, session, EFFORT, effort, budget).await?;
            if current.current != *target {
                return Err(route_uncertain(
                    "OMP did not confirm the requested model and reasoning effort",
                ));
            }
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
) -> Result<Catalog, RuntimeError> {
    let failed = || {
        route_uncertain(
            "OMP ACP did not confirm the requested configuration change; no input was sent",
        )
    };
    let response = setup(
        io,
        "session/set_config_option",
        json!({"sessionId":session,"configId":config,"value":value}),
        startup_limit(budget, StartupStage::Control),
    )
    .await
    .map_err(|_| failed())?;
    Catalog::parse(&response).flatten().ok_or_else(failed)
}

fn install_hint(message: &str) -> RuntimeError {
    err(format!("{message} {}", omp_notice::INSTALL))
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
                rpc_error(id, -32601, "Unsupported OMP ACP client method")
            }
        },
    )
    .await
    .map_err(|cause| match cause.kind {
        RuntimeErrorKind::Uncertain => err(omp_notice::TIMEOUT),
        RuntimeErrorKind::Transport if method == "initialize" => install_hint(omp_notice::STARTUP),
        _ => err(format!("OMP acp {method}: {cause}")),
    })?
    .map_err(|cause| match cause.code {
        -32000 => err(omp_notice::AUTH),
        -32601 => install_hint(omp_notice::INCOMPATIBLE),
        code => err(format!("OMP acp {method} failed (RPC {code})")),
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
                .ok_or_else(|| err("Invalid OMP ACP text update"))?;
            let thinking = update["sessionUpdate"] == "agent_thought_chunk";
            if thinking != p.thinking || p.segment.len() + text.len() > MAX_TEXT {
                facts.extend(p.flush_segment());
            }
            p.thinking = thinking;
            p.segment.push_str(text);
            let (text, reasoning) = if thinking {
                (String::new(), text.into())
            } else {
                (text.into(), String::new())
            };
            TimelineFact::AssistantChunk {
                text,
                reasoning,
                turn: Some(op.0),
                step: Some(p.next_message),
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
                return Err(err("Invalid OMP ACP tool identity"));
            };
            if p.settled.contains(id) {
                return Ok((state.is_some()
                    && p.approvals.iter().any(|r| r.side_request && r.tool == id))
                .then_some(id));
            }
            let initial = initial && !p.tools.contains_key(id);
            if state.is_some() && p.settled.len() >= 4096 {
                return Err(err("Excess OMP ACP tool identities"));
            }
            if initial {
                facts.extend(p.flush_segment());
                let label = identifier(&update["title"]).or_else(|| identifier(&update["name"]));
                if p.tools.len() >= MAX_TOOLS {
                    return Err(err("Excess OMP ACP tool calls"));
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
                tool.input = None;
            }
            e_agent_acp::tool::observe_result(&mut tool.result, update, MAX_TEXT);
            let changed = if initial {
                Some(tool.invocation.clone().fact())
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
    // OMP namespace approvals are reverse requests, not native tool announcements.
    let mut side;
    let side_request = tool_id.starts_with("omp-side:") && !p.tools.contains_key(tool_id);
    let tool = if side_request {
        if call["kind"] != "other"
            || call["status"] != "pending"
            || !call["rawInput"].is_object()
            || p.settled.len() >= 4096
            || !p.settled.insert(tool_id.to_owned())
        {
            return None;
        }
        let title = identifier(&call["title"])?;
        side = Tool {
            invocation: public_call(call, None).invoke(tool_id, ActivityState::Waiting),
            evidence: Default::default(),
            result: ToolResult::default(),
            label: title.into(),
            kind: Some("other".into()),
            input: None,
        };
        &mut side
    } else {
        p.tools.get_mut(tool_id)?
    };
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
        request_id: format!("omp-{}-{}", p.operation.0, p.decisions),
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
    // OMP reports namespace calls and some native tools as "other". The
    // correlated one-time callback is sufficient for Full, never the command allowlist.
    let mcp = side_request || e_agent_acp::tool::is_mcp(call, Some(&tool.invocation.call));
    let operation = Acp
        .operation(AcpCall {
            kind,
            mcp,
            command: raw.as_ref().and_then(e_agent_acp::tool::command_line),
            exact: false,
        })
        .unwrap_or(e_runtime::ToolOperation::Native);
    if review.fields.is_empty() {
        for (label, key) in [("Locations", "locations"), ("Content", "content")] {
            if call[key]
                .as_array()
                .is_some_and(|entries| !entries.is_empty())
            {
                review.fields.push(ApprovalField {
                    label: label.into(),
                    value: call[key].to_string(),
                });
            }
        }
    }
    if review.fields.is_empty() && mcp && raw.is_some() {
        review.fields.push(ApprovalField {
            label: "Native arguments".into(),
            value: "{}".into(),
        });
    }
    review.automation = Acp::correlate(Some(operation), conflict).ok()?;
    if !review.is_reviewable(&label) {
        label = "OMP native tool".into();
        review = e_agent_adapter::permission::full_only(key.clone(), ApprovalAction::Permission);
    }
    Some(Pending {
        side_request,
        id,
        tool: tool_id.into(),
        key: key.clone(),
        allow,
        deny,
        event: InteractionEvent::Approval {
            id: key.request_id,
            capability: ToolCapability::Generic,
            label,
            reason: "Native OMP one-time permission".into(),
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

pub async fn discover_models(
    _cwd: &std::path::Path,
    executable: Option<PathBuf>,
) -> Result<Vec<e_runtime::agent::ModelProvider>, RuntimeError> {
    let scratch = tempfile::tempdir().map_err(|_| err("Cannot isolate OMP discovery"))?;
    let executable =
        locate_executable(executable).ok_or_else(|| install_hint(omp_notice::MISSING))?;
    let mut cmd = command(&executable, scratch.path());
    cmd.args(["--no-session", "--no-tools"]);
    let mut io =
        Transport::spawn(cmd, "OMP", 8 * 1024 * 1024).map_err(|_| err("Cannot start OMP probe"))?;
    let limit = Duration::from_secs(20);
    let result = tokio::time::timeout(limit, async {
        initialize(&mut io, limit).await?;
        let (_, catalog) = new_session(
            &mut io,
            json!({"cwd":scratch.path(),"mcpServers":[]}),
            limit,
        )
        .await?;
        catalog
            .map(|c| c.providers)
            .ok_or_else(|| err("OMP did not advertise models"))
    })
    .await;
    io.close().await.map_err(|_| {
        error(
            RuntimeErrorKind::CleanupUnconfirmed,
            "OMP probe cleanup failed",
        )
    })?;
    result.map_err(|_| err(omp_notice::TIMEOUT))?
}
