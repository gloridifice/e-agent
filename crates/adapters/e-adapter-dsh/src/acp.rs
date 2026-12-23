use std::{collections::HashMap, path::PathBuf, time::Duration};

use e_agent_kernel::timing::{startup_budget, startup_stage, Budget, PromptClock, StartupStage};
use e_runtime::{
    agent::{
        dsh_notice, ActivityState, AgentStatus, AttachedSession, ContentBlock, InteractionEvent,
        MessageSource, ModelSelection, SessionEvent, TimelineEvent, TimelineFact, TimelineRecord,
        ToolCapability,
    },
    spawn_runtime,
    tool_observation::{Operand, Shell, ToolCall, ToolInvocation, ToolResult},
    AgentEvent, AgentRequest, ApprovalAction, ApprovalDecision, ApprovalField, ApprovalKey,
    ApprovalReview, ApprovalScope, BackendId, Binding, Capabilities, HostMcpServer, OperationId,
    RuntimeCommand, RuntimeEndpoint, RuntimeError, RuntimeErrorKind, RuntimeEventKind,
    RuntimeHandle, Support,
};
use serde_json::{json, Value};
use tokio::time::Instant;

use e_agent_acp::permission::Acp;
use e_agent_acp::{rpc_error, session as acp, Frame, ProcessError, Transport};

use super::catalog::{Catalog, EFFORT, MODEL};

mod dispatch;
pub use dispatch::open_dispatch;

const BACKEND: BackendId = BackendId::Dsh;
const CONFIG_LIMIT: Duration = Duration::from_secs(20);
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

pub fn open(
    binding: Binding,
    cwd: PathBuf,
    executable: Option<PathBuf>,
    initial_route: Option<ModelSelection>,
    host_mcp: Option<HostMcpServer>,
    guidance: Option<e_agent_adapter::mcp::Guidance>,
) -> RuntimeHandle {
    spawn_runtime(binding, |endpoint| {
        run(cwd, executable, initial_route, host_mcp, guidance, endpoint)
    })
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

async fn run(
    cwd: PathBuf,
    executable: Option<PathBuf>,
    initial_route: Option<ModelSelection>,
    host_mcp: Option<HostMcpServer>,
    guidance: Option<e_agent_adapter::mcp::Guidance>,
    mut endpoint: RuntimeEndpoint,
) -> Result<(), RuntimeError> {
    let mut io = launch_transport(&cwd, executable)?;
    let mut stop = endpoint.shutdown.clone();
    let mut unsettled = false;
    let outcome = tokio::select! {
        biased;
        _ = stop.wait_for(|stop| *stop) => Ok(None),
        result = drive(&mut io, &cwd, initial_route, host_mcp, guidance, &mut unsettled, &mut endpoint) => result,
    };
    io.close().await.map_err(|cause| {
        error(
            RuntimeErrorKind::CleanupUnconfirmed,
            format!("DSH ACP process-tree teardown could not be verified: {cause}"),
        )
    })?;
    // A Unix tool can start in a new session or scope outside our process group.
    // Group disappearance alone cannot certify cancellation of an unsettled turn.
    if cfg!(unix) && unsettled {
        return Err(error(
            RuntimeErrorKind::CleanupUnconfirmed,
            "DSH ACP stopped its process group, but could not verify termination of work outside the group; this conversation remains held",
        ));
    }
    if let Some((session, prompt)) = outcome? {
        // Only this settlement releases the actor's cancellation fence.
        settle(&endpoint, &session, prompt, "cancelled", false).await?;
    }
    Ok(())
}

struct Prompt {
    id: u64,
    operation: OperationId,
    text: Option<String>,
    next_message: u64,
    clock: PromptClock,
    tools: HashMap<String, Tool>,
    settled: std::collections::HashSet<String>,
    approvals: std::collections::VecDeque<Pending>,
    decisions: u64,
}

struct Tool {
    invocation: ToolInvocation,
    exit_code: Option<i64>,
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
    // DSH 0.2.2-rc.5 emits generic calls. Display recognition is not approval evidence.
    let generic = previous.is_none()
        && update["kind"] == "other"
        && update["name"].is_null()
        && update["_meta"].is_null();
    if generic && update["title"] == "read" {
        if let Some(path) = raw["file_path"].as_str().filter(|s| !s.trim().is_empty()) {
            return ToolCall::Read {
                targets: e_runtime::tool_observation::Targets::one(Some(path)),
                view: false,
            };
        }
    }
    if generic && update["title"] == "pwsh" {
        if let Some(line) = raw["command"].as_str().filter(|s| !s.trim().is_empty()) {
            return ToolCall::command(Shell::Pwsh, Some(line), None);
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

async fn prepare(
    io: &mut Transport,
    cwd: &std::path::Path,
    initial_route: Option<ModelSelection>,
    host_mcp: Option<HostMcpServer>,
    guidance: Option<e_agent_adapter::mcp::Guidance>,
    events: &e_runtime::RuntimeEventSender,
) -> Result<(String, Option<Catalog>, Vec<String>), RuntimeError> {
    let budget = startup_budget(BACKEND, Instant::now().into_std());
    let initialized = setup(
        io,
        "initialize",
        json!({"protocolVersion":1,"clientCapabilities":{}}),
        startup_limit(budget, StartupStage::Initialize),
    )
    .await?;
    if initialized["protocolVersion"] != 1 || !initialized["agentCapabilities"].is_object() {
        return Err(install_hint(dsh_notice::INCOMPATIBLE));
    }
    let mcp = match &host_mcp {
        Some(mcp) if initialized["agentCapabilities"]["mcpCapabilities"]["http"] == true => {
            vec![e_agent_acp::http_mcp(mcp)]
        }
        Some(_) => return Err(err("DSH ACP did not advertise HTTP MCP support")),
        None => Vec::new(),
    };
    let created = setup(
        io,
        "session/new",
        json!({"cwd":cwd,"mcpServers":mcp}),
        startup_limit(budget, StartupStage::Session),
    )
    .await?;
    let instructions = guidance
        .map(|compose| compose(host_mcp.is_some()))
        .transpose()
        .map_err(err)?
        .unwrap_or_default();
    let session = identifier(&created["sessionId"])
        .ok_or_else(|| err("DSH ACP did not return a valid session ID"))?
        .to_owned();
    let mut catalog =
        Catalog::parse(&created).ok_or_else(|| err("DSH returned malformed ACP model options"))?;
    if let Some(target) = initial_route {
        select_route(io, &session, &mut catalog, &target, Some(budget)).await?;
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
    Ok((session, catalog, instructions))
}

async fn drive(
    io: &mut Transport,
    cwd: &std::path::Path,
    initial_route: Option<ModelSelection>,
    host_mcp: Option<HostMcpServer>,
    guidance: Option<e_agent_adapter::mcp::Guidance>,
    unsettled: &mut bool,
    ep: &mut RuntimeEndpoint,
) -> Result<Option<(String, Prompt)>, RuntimeError> {
    let (session, mut catalog, instructions) =
        prepare(io, cwd, initial_route, host_mcp, guidance, &ep.events).await?;
    let mut instructed = false;
    let mut active: Option<Prompt> = None;
    let mut requests = std::collections::HashSet::new();
    loop {
        let cancel_at = active.as_ref().and_then(|prompt| prompt.clock.deadline());
        tokio::select! {
            _ = e_runtime::wait_for_deadline(cancel_at) => {
                return Err(err("DSH ACP did not return the matching cancelled prompt reply"));
            }
            command = ep.commands.recv() => {
                let Some(command) = command else { return Ok(None) };
                let op = command.operation;
                match command.command {
                    RuntimeCommand::Agent(AgentRequest::Input { prompt }) if active.is_none() && prompt.plain_text().is_some_and(|text| !text.trim().is_empty() && text.len() <= MAX_TEXT) => {
                        let text = prompt.plain_text().unwrap().to_owned();
                        let (native_text, delivered) = e_runtime::delegation_guidance::acp_prompt_with_instructions(&text, &instructions, instructed);
                        if native_text.len() > MAX_TEXT { return Err(err("DSH ACP input with guidance exceeds the prompt limit")); }
                        *unsettled = true;
                        let id = io.prompt(&session, vec![acp::text_block(native_text)]).await?;
                        instructed = delivered;
                        requests.clear();
                        active = Some(Prompt { id, operation: op, text: Some(text), next_message: 0, clock: PromptClock::new(BACKEND, Instant::now().into_std()), tools: HashMap::new(), settled: Default::default(), approvals: Default::default(), decisions: 0 });
                        interaction(ep, op, InteractionEvent::PromptDispatched { record_id: None, request_id: id.to_string(), session_id: session.clone() }).await?;
                        status(ep, op, AgentStatus::Running).await?;
                    }
                    RuntimeCommand::Agent(AgentRequest::ModelGet) => publish_catalog(ep, Some(op), catalog.as_ref()).await?,
                    RuntimeCommand::Agent(AgentRequest::ModelSet { provider, model, reasoning_effort }) if active.is_none() => {
                        let target = ModelSelection { provider, model, reasoning_effort };
                        match select_route(io, &session, &mut catalog, &target, None).await {
                            Ok(()) => publish_catalog(ep, Some(op), catalog.as_ref()).await?,
                            Err(error) if error.kind == RuntimeErrorKind::Rejected => ep.events.send(Some(op), RuntimeEventKind::Error(error)).await?,
                            Err(error) => return Err(error),
                        }
                    }
                    RuntimeCommand::Agent(AgentRequest::Interrupt) if active.as_ref().is_some_and(|p| !p.clock.stopping()) => {
                        let p = active.as_mut().unwrap();
                        p.clock.request_stop(BACKEND, Instant::now().into_std());
                        io.cancel_prompt(&session).await?;
                        p.cancel_reviews(io, ep, |_| true).await?;
                    }
                    RuntimeCommand::Agent(AgentRequest::DecideApproval { key, decision }) if active.as_ref().and_then(|p| p.approvals.front()).is_some_and(|p| p.key == key) => {
                        let p = active.as_mut().unwrap();
                        let pending = p.approvals.pop_front().unwrap();
                        let declined = Acp::declined(&pending.event, decision);
                        let selected = match decision {
                            ApprovalDecision::Approve => Some(pending.allow.as_str()),
                            ApprovalDecision::Deny if declined => None,
                            ApprovalDecision::Deny => pending.deny.as_deref(),
                        };
                        io.send(&permission(pending.id.clone(), selected)).await?;
                        withdraw(ep, p.operation, &pending).await?;
                        if declined {
                            interaction(ep, p.operation, e_agent_adapter::permission::review_declined("conflicting DSH tool evidence")).await?;
                        }
                        p.publish(ep).await?;
                    }
                    _ => ep.events.send(Some(op), RuntimeEventKind::Error(error(RuntimeErrorKind::Unsupported, "DSH ACP cannot perform this operation on the current binding"))).await?,
                }
            }
            frame = io.recv() => match frame? {
                Frame::Reply { id, result } => {
                    let Some(p) = active.take().filter(|p| p.id == id) else { return Err(err("Unexpected DSH ACP reply ID")) };
                    let result = result.map_err(|cause| match cause.code {
                        -32000 => err(dsh_notice::AUTH),
                        code => err(format!("DSH ACP prompt settlement unconfirmed (RPC {code})")),
                    })?;
                    let reason = result["stopReason"].as_str().unwrap_or_default();
                    if let Some(pending) = p.approvals.front() { withdraw(ep, p.operation, pending).await?; }
                    if reason == "cancelled" {
                        return Ok(Some((session, p)));
                    }
                    if p.clock.stopping() || !matches!(reason, "end_turn" | "max_tokens" | "max_turn_requests" | "refusal") || !p.tools.is_empty() || !p.approvals.is_empty() {
                        return Err(err("DSH ACP did not confirm settlement of the owned prompt and its work"));
                    }
                    *unsettled = false;
                    settle(ep, &session, p, reason, true).await?;
                }
                Frame::Notification { method, params } if method == acp::UPDATE => {
                    let Some(update_state) = acp::owned_update::<acp::TolerantUpdates>(&params, &session)? else { continue };
                    if update_state["sessionUpdate"] == "config_option_update" {
                        let refreshed = Catalog::parse(update_state).flatten().filter(|fresh| {
                            catalog.as_ref().is_none_or(|confirmed| confirmed.current == fresh.current)
                        }).ok_or_else(|| route_uncertain("DSH reported a different or unverified model outside an owned route request"))?;
                        catalog = Some(refreshed);
                        publish_catalog(ep, None, catalog.as_ref()).await?;
                    } else if let Some(p) = active.as_mut().filter(|p| !p.clock.stopping()) {
                        update(io, ep, &session, p, update_state).await?;
                    }
                }
                Frame::Notification { method, params } if method == "$/cancelRequest" => {
                    if let Some(p) = active.as_mut() { p.cancel_reviews(io, ep, |d| d.id == params["id"]).await?; }
                }
                Frame::Notification { .. } => (),
                Frame::Call { id, method, params } if method == "session/request_permission" => {
                    let fresh = requests.len() < 4096 && requests.insert(id.clone());
                    let Some(p) = active.as_mut().filter(|p| !p.clock.stopping() && params["sessionId"] == session) else {
                        io.send(&permission(id, None)).await?;
                        continue;
                    };
                    if !fresh && p.approvals.iter().any(|pending| pending.id == id) {
                        p.cancel_reviews(io, ep, |pending| pending.id == id).await?;
                        interaction(ep, p.operation, e_agent_adapter::permission::review_declined("repeated DSH tool request")).await?;
                    } else if let Some(pending) = (fresh && p.approvals.len() < 32)
                        .then(|| review(ep.events.binding(), p, id.clone(), &params)).flatten() {
                        admitted(ep, &session, p).await?;
                        p.approvals.push_back(pending);
                        if p.approvals.len() == 1 { p.publish(ep).await?; }
                    } else {
                        io.send(&permission(id, None)).await?;
                        interaction(ep, p.operation, e_agent_adapter::permission::review_declined("incomplete, repeated or excessive DSH tool request")).await?;
                    }
                }
                Frame::Call { id, .. } => io.send(&rpc_error(id, -32601, "Unsupported DSH ACP client method")).await?,
            }
        }
    }
}

async fn publish_catalog(
    ep: &RuntimeEndpoint,
    op: Option<OperationId>,
    catalog: Option<&Catalog>,
) -> Result<(), RuntimeError> {
    if let Some(catalog) = catalog {
        emit(ep, op, AgentEvent::Catalog(catalog.event())).await?;
    }
    Ok(())
}

fn route_uncertain(message: &str) -> RuntimeError {
    error(RuntimeErrorKind::Uncertain, message)
}

async fn select_route(
    io: &mut Transport,
    session: &str,
    catalog: &mut Option<Catalog>,
    target: &ModelSelection,
    budget: Option<Budget>,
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
        *current = set_option(io, session, MODEL, &value, budget).await?;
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
            *current = set_option(io, session, EFFORT, effort, budget).await?;
            if current.current != *target {
                return Err(route_uncertain(
                    "DSH did not confirm the requested model and reasoning effort",
                ));
            }
        }
    } else if budget.is_none() && !changes_model && current.current.reasoning_effort.is_some() {
        let has_provider_default = current.supports_effort("");
        *current = if has_provider_default {
            set_option(io, session, EFFORT, "", None).await?
        } else {
            // DSH's model setter drops the former explicit effort and resolves the new default.
            set_option(io, session, MODEL, &value, None).await?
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
    budget: Option<Budget>,
) -> Result<Catalog, RuntimeError> {
    let failed = || {
        route_uncertain(
            "DSH ACP did not confirm the requested configuration change; no input was sent",
        )
    };
    let response = setup(
        io,
        "session/set_config_option",
        json!({"sessionId":session,"configId":config,"value":value}),
        budget.map_or(CONFIG_LIMIT, |budget| {
            startup_limit(budget, StartupStage::Control)
        }),
    )
    .await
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
        |id, _, _| rpc_error(id, -32601, "Unsupported DSH ACP client method"),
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

async fn admitted(ep: &RuntimeEndpoint, session: &str, p: &mut Prompt) -> Result<(), RuntimeError> {
    let Some(text) = p.text.take() else {
        return Ok(());
    };
    let kind = Some("user".to_owned());
    fact(
        ep,
        p.operation,
        TimelineFact::UserMessage {
            content: vec![ContentBlock::Text(text.clone())],
            text,
            source_kind: kind.clone(),
            source: MessageSource {
                kind,
                ..MessageSource::default()
            },
        },
    )
    .await?;
    interaction(
        ep,
        p.operation,
        InteractionEvent::PromptAdmission {
            request_id: p.id.to_string(),
            session_id: session.into(),
            expects_run: true,
        },
    )
    .await
}

async fn settle(
    ep: &RuntimeEndpoint,
    session: &str,
    mut p: Prompt,
    reason: &str,
    idle: bool,
) -> Result<(), RuntimeError> {
    // A cancelled reply is not admission evidence if no run was observed.
    if idle {
        admitted(ep, session, &mut p).await?;
    } else {
        ep.events
            .send(
                Some(p.operation),
                RuntimeEventKind::PromptCancelled {
                    request_id: p.id.to_string(),
                    session_id: session.into(),
                },
            )
            .await?;
    }
    fact(
        ep,
        p.operation,
        TimelineFact::TurnEnd {
            reason: Some(reason.into()),
            error_message: None,
            error_code: None,
        },
    )
    .await?;
    interaction(
        ep,
        p.operation,
        InteractionEvent::PromptSettlement {
            request_id: p.id.to_string(),
            session_id: session.into(),
            confirmed: true,
        },
    )
    .await?;
    if idle {
        status(ep, p.operation, AgentStatus::Idle).await?;
    }
    Ok(())
}

async fn update(
    io: &mut Transport,
    ep: &RuntimeEndpoint,
    session: &str,
    p: &mut Prompt,
    update: &Value,
) -> Result<(), RuntimeError> {
    let mut facts = Vec::new();
    let retire = project_update(p, update, &mut facts)?;
    if let Some(id) = retire {
        p.cancel_reviews(io, ep, |d| d.tool == id).await?;
    }
    if !facts.is_empty() {
        admitted(ep, session, p).await?;
        for projection in facts {
            fact(ep, p.operation, projection).await?;
        }
    }
    Ok(())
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
            if initial {
                let label = identifier(&update["title"])
                    .ok_or_else(|| err("Invalid DSH ACP tool title"))?;
                if p.tools.len() >= MAX_TOOLS || p.tools.contains_key(id) {
                    return Err(err("Excess or duplicate DSH ACP tool calls"));
                }
                p.tools.insert(
                    id.into(),
                    Tool {
                        invocation: public_call(update, None).invoke(id, ActivityState::Running),
                        evidence: Default::default(),
                        exit_code: None,
                        label: label.into(),
                        kind: update["kind"].as_str().map(str::to_owned),
                        native_command: update["kind"] == "execute"
                            && update["_meta"].is_null()
                            && update["name"].is_null(),
                        input: None,
                    },
                );
            }
            let Some(tool) = p.tools.get_mut(id) else {
                if state.is_none() {
                    return Ok(None);
                }
                return Err(err("Unowned DSH ACP tool completion"));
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
            tool.exit_code = e_agent_acp::tool::exit_code(update, tool.exit_code);
            let changed = if initial {
                Some(tool.invocation.clone().fact())
            } else if conflict {
                None
            } else {
                let next = public_call(update, Some(&tool.invocation.call));
                (next != tool.invocation.call).then(|| {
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
            if p.settled.len() >= 4096 {
                return Err(err("Excess DSH ACP tool identities"));
            }
            p.settled.insert(id.to_owned());
            let tool = p.tools.remove(id).expect("owned tool");
            ToolResult {
                exit_code: tool.exit_code,
                ..Default::default()
            }
            .project(id.into(), state, false)
        }
        _ => return Ok(None),
    };
    facts.push(projection);
    Ok(retire)
}

impl Prompt {
    async fn publish(&self, ep: &RuntimeEndpoint) -> Result<(), RuntimeError> {
        if let Some(next) = self.approvals.front() {
            interaction(ep, self.operation, next.event.clone()).await?;
        }
        Ok(())
    }

    async fn cancel_reviews(
        &mut self,
        io: &mut Transport,
        ep: &RuntimeEndpoint,
        matches: impl Fn(&Pending) -> bool,
    ) -> Result<(), RuntimeError> {
        let removed = self.approvals.front().is_some_and(&matches);
        if removed {
            withdraw(ep, self.operation, &self.approvals[0]).await?;
        }
        while let Some(index) = self.approvals.iter().position(&matches) {
            let pending = self.approvals.remove(index).expect("matched request");
            io.send(&permission(pending.id, None)).await?;
        }
        if removed {
            self.publish(ep).await?;
        }
        Ok(())
    }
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
    let mut current = e_agent_acp::tool::Evidence::default();
    let internally_consistent = current.observe(call);
    tool.evidence.consent |= current.consent;
    if tool.evidence.consent
        || (!call["rawInput"].is_null() && !call["rawInput"].is_object())
        || (!internally_consistent
            && matches!(kind, Some("execute" | "read" | "edit" | "move" | "delete")))
    {
        return None;
    }
    let label = call["title"].as_str().unwrap_or(&tool.label).to_owned();
    let conflict = !tool.evidence.observe(call)
        || call["kind"]
            .as_str()
            .is_some_and(|kind| Some(kind) != tool.kind.as_deref())
        || label != tool.label;
    // Prior arguments may fill omissions only when the callback agrees with the announcement.
    let prior = tool.input.as_ref().filter(|_| !conflict);
    let raw = merged_input(prior, &call["rawInput"]);
    let input = raw.as_ref().and_then(Value::as_object)?;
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
    if !review.is_reviewable(&label) {
        return None;
    }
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
            .is_some_and(|s| std::path::Path::new(s).is_absolute())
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

async fn withdraw(
    ep: &RuntimeEndpoint,
    op: OperationId,
    pending: &Pending,
) -> Result<(), RuntimeError> {
    interaction(
        ep,
        op,
        InteractionEvent::ApprovalWithdrawn {
            key: pending.key.clone(),
        },
    )
    .await
}

async fn status(
    ep: &RuntimeEndpoint,
    op: OperationId,
    status: AgentStatus,
) -> Result<(), RuntimeError> {
    emit(
        ep,
        Some(op),
        AgentEvent::Session(SessionEvent::Status(status)),
    )
    .await
}

async fn interaction(
    ep: &RuntimeEndpoint,
    op: OperationId,
    event: InteractionEvent,
) -> Result<(), RuntimeError> {
    emit(ep, Some(op), AgentEvent::Interaction(event)).await
}

async fn fact(
    ep: &RuntimeEndpoint,
    op: OperationId,
    fact: TimelineFact,
) -> Result<(), RuntimeError> {
    emit(
        ep,
        Some(op),
        AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
            fact,
            sequence: None,
            time_ms: None,
            surface: None,
            source_sequences: Vec::new(),
        })),
    )
    .await
}

async fn emit(
    ep: &RuntimeEndpoint,
    op: Option<OperationId>,
    event: AgentEvent,
) -> Result<(), RuntimeError> {
    ep.events.send(op, RuntimeEventKind::Agent(event)).await
}

fn err(text: impl Into<String>) -> RuntimeError {
    error(RuntimeErrorKind::Transport, text)
}

fn error(kind: RuntimeErrorKind, text: impl Into<String>) -> RuntimeError {
    RuntimeError::new(kind, text)
}
