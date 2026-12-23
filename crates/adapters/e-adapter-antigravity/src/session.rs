use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    time::Duration,
};

use base64::{engine::general_purpose::STANDARD, Engine};
use e_agent_kernel::timing::{startup_budget, PromptClock};
use e_runtime::{
    agent::{
        ActivityState, AgentStatus, AttachedSession, ContentBlock, InteractionEvent,
        ModelSelection, SessionEvent, TimelineEvent, TimelineFact, TimelineRecord, ToolCapability,
    },
    delegation_guidance::acp_prompt_with_instructions,
    tool_observation::{ToolCall, ToolInvocation, ToolResult},
    AgentEvent, AgentRequest, ApprovalAction, ApprovalDecision, ApprovalField, ApprovalKey,
    ApprovalReview, ApprovalScope, BackendId, Capabilities, CommandEnvelope, LaunchRequest,
    NativeContinuation, OperationId, PromptInput, PromptPart, RuntimeCommand, RuntimeEndpoint,
    RuntimeError, RuntimeErrorKind, RuntimeEventKind, Support,
};
use serde_json::{json, Value};
use tokio::time::{timeout, timeout_at, Instant};

use e_agent_acp::{rpc_error, session as acp, Frame, RpcError, Transport, MAX_OUTBOUND_FRAME};

use super::{
    catalog::{Catalog, Field, PROVIDER},
    error, transport,
    wire::{self, bounded, AntigravityUpdates, NativeCapabilities, Permission, PermissionOption},
};

pub(super) mod dispatch;

const CONTROL_LIMIT: Duration = Duration::from_secs(12);
const BACKEND: BackendId = BackendId::Antigravity;
pub const MAX_TEXT: usize = 256 * 1024;
const MAX_OPEN_TOOLS: usize = 256;
const MAX_SETTLED_TOOLS: usize = 4096;
const MAX_PERMISSIONS: usize = 8;
const NO_SETTLEMENT: &str = "Antigravity ACP did not verify that detached work has settled";

fn uncertainty_event() -> AgentEvent {
    AgentEvent::Session(SessionEvent::ExtensionStatus {
        key: "antigravity-settlement".into(),
        text: Some(NO_SETTLEMENT.into()),
    })
}

fn bounded_chunk(text: &str, remaining: usize) -> String {
    if text.len() <= remaining {
        text.to_owned()
    } else if let Some(limit) = remaining.checked_sub('…'.len_utf8()) {
        bounded(text, limit)
    } else {
        text[..text.floor_char_boundary(remaining)].to_owned()
    }
}

#[derive(Default)]
struct Replay {
    messages: Vec<(bool, String)>,
    used: usize,
    split: bool,
}

impl Replay {
    fn push(&mut self, update: &Value) {
        let user = match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("user_message_chunk") => true,
            Some("agent_message_chunk") => false,
            Some("tool_call") => {
                self.split = true;
                return;
            }
            _ => return,
        };
        let Some(text) = update.get("content").and_then(acp::text) else {
            return;
        };
        if self.used >= MAX_TEXT || self.messages.len() >= 512 {
            return;
        }
        let retained = bounded_chunk(text, MAX_TEXT - self.used);
        self.used += retained.len();
        let split = std::mem::take(&mut self.split);
        if let Some((_, previous)) = self
            .messages
            .last_mut()
            .filter(|(role, _)| !split && *role == user)
        {
            previous.push_str(&retained);
        } else {
            self.messages.push((user, retained));
        }
    }
}

struct Session {
    permissions_source: Option<e_runtime::LivePermissions>,
    standalone_full_access: bool,
    native_auto: bool,
    id: String,
    cwd: PathBuf,
    native: NativeCapabilities,
    catalog: Catalog,
    permission_review: bool,
    managed_mcp: bool,
    capture_tools: bool,
    system_guidance: Vec<String>,
    guidance_delivered: bool,
    // ACP has no whole-session idle fence for observed detached work or loaded sessions.
    uncertain: bool,
    prompt: Option<Prompt>,
    next_turn: u32,
    tools: HashMap<String, (ToolInvocation, ToolResult)>,
    evidence: HashMap<String, e_agent_acp::tool::Evidence>,
    settled: HashSet<String>,
    permissions: VecDeque<PendingPermission>,
    permission_ids: std::collections::HashSet<Value>,
    next_permission: u64,
}

struct Prompt {
    id: u64,
    turn: u64,
    step: u64,
    operation: OperationId,
    clock: PromptClock,
    cancel: Option<OperationId>,
    user_text: Option<String>,
    carries_guidance: bool,
    unanswered_decline: bool,
    text: String,
    thought: String,
}

impl Prompt {
    fn finish_segment(&mut self, final_segment: bool) -> Option<TimelineFact> {
        let reasoning = if final_segment {
            std::mem::take(&mut self.thought)
        } else {
            String::new()
        };
        if self.text.is_empty() && reasoning.is_empty() {
            return None;
        }
        let step = self.step;
        self.step += 1;
        Some(TimelineFact::AssistantMessage {
            saved_sequence: None,
            text: std::mem::take(&mut self.text),
            reasoning,
            content: Vec::new(),
            turn: Some(self.turn),
            step: Some(step),
            usage: None,
        })
    }
}

struct ToolProjection<'a> {
    withdraw: Option<&'a str>,
    facts: Vec<(TimelineFact, Option<&'a Value>)>,
}

struct PendingPermission {
    key: ApprovalKey,
    tool_id: String,
    id: Value,
    operation: Option<OperationId>,
    event: InteractionEvent,
    allowed_once: String,
    reject_once: Option<String>,
}

pub(crate) async fn run(
    executable: Option<PathBuf>,
    launch: LaunchRequest,
    permission_review: bool,
    managed: (bool, Option<Value>, Option<e_agent_adapter::mcp::Guidance>),
    mut endpoint: RuntimeEndpoint,
) -> Result<(), RuntimeError> {
    if *endpoint.shutdown.borrow() {
        return Ok(());
    }
    let executable = executable
        .or_else(super::transport::discover)
        .ok_or_else(|| {
            error(
                RuntimeErrorKind::Unsupported,
                "Native agy executable not found; configure an absolute executable path",
            )
        })?;
    let mut transport = transport::spawn(&executable, &launch.cwd)?;
    let mut shutdown = endpoint.shutdown.clone();
    let budget = startup_budget(BACKEND, Instant::now().into_std());
    let setup = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => Ok(None),
        result = timeout_at(budget.deadline().into(), setup(&mut transport, launch, permission_review, managed, &endpoint.events)) => {
            result.unwrap_or_else(|_| Err(error(RuntimeErrorKind::Uncertain, "Antigravity readiness deadline exceeded; no input was sent"))).map(Some)
        }
    };
    let result = match setup {
        Ok(Some(mut session)) => {
            let result = tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => Ok(()),
                result = session.event_loop(&mut transport, &mut endpoint) => result,
            };
            if result.is_ok() && session.native.close() && !session.uncertain {
                let _ = timeout(
                    Duration::from_secs(2),
                    exchange(
                        &mut transport,
                        "session/close",
                        json!({"sessionId":session.id}),
                        None,
                    ),
                )
                .await;
            }
            if let Some((id, operation, cancel)) = session
                .prompt
                .as_ref()
                .map(|p| (p.id, p.operation, p.cancel))
            {
                if result.is_err() {
                    let failed = error(RuntimeErrorKind::Uncertain, "Lost the native prompt response; the Antigravity prompt will not be replayed");
                    let _ = session.withdraw(&mut transport, &endpoint).await;
                    let _ = session
                        .prompt_settlement(&endpoint, id, operation, false)
                        .await;
                    if let Some(cancel) = cancel {
                        let _ = endpoint
                            .events
                            .send(Some(cancel), RuntimeEventKind::Error(failed.clone()))
                            .await;
                    }
                    Err(failed)
                } else {
                    Err(error(RuntimeErrorKind::Uncertain, "Stopped the Antigravity process before the native prompt response; detached-work settlement is unconfirmed"))
                }
            } else {
                result
            }
        }
        Ok(None) => Ok(()),
        Err(err) => Err(err),
    };
    transport
        .close()
        .await
        .map_err(transport::cleanup_error)
        .and(result)
}

async fn setup(
    transport: &mut Transport,
    mut launch: LaunchRequest,
    permission_review: bool,
    (authenticate, managed_mcp_stdio, prompts): (
        bool,
        Option<Value>,
        Option<e_agent_adapter::mcp::Guidance>,
    ),
    events: &e_runtime::RuntimeEventSender,
) -> Result<Session, RuntimeError> {
    let initialized = wire::Initialize::parse(
        exchange(transport, "initialize", wire::initialize(), None).await?,
    )?;
    let personal_oauth = authenticate
        && initialized
            .auth_methods
            .iter()
            .any(|method| method.id == "oauth-personal");
    if personal_oauth {
        exchange(
            transport,
            "authenticate",
            json!({"methodId":"oauth-personal"}),
            None,
        )
        .await?;
    }
    let native = initialized.agent_capabilities.unwrap_or_default();
    let capture_tools = managed_mcp_stdio.is_some();
    let managed_mcp = capture_tools && personal_oauth;
    if let Some(prompts) = prompts {
        launch.system_guidance =
            prompts(managed_mcp).map_err(|reason| error(RuntimeErrorKind::Rejected, reason))?;
    }
    if !managed_mcp && capture_tools {
        launch.host_mcp = None;
    }
    let mut params = json!({"cwd":launch.cwd,"mcpServers":[]});
    if let Some(stdio) = managed_mcp_stdio.filter(|_| managed_mcp && !native.advertises_http_mcp())
    {
        params["mcpServers"] = json!([stdio]);
    } else if let Some(mcp) = launch.host_mcp.as_ref().filter(|_| native.http_mcp()) {
        params["mcpServers"] = json!([{
            "type":"http", "name":mcp.name, "url":mcp.url,
            "headers":[{"name":"Authorization", "value":format!("Bearer {}", mcp.bearer_token)}]
        }]);
    }
    let append_guidance = native.append_system_prompt() && !launch.system_guidance.is_empty();
    if append_guidance {
        params["_meta"] = json!({"antigravity":{
            "systemPrompt":{"append":launch.system_guidance.join("\n\n")}
        }});
    }
    let mut replay = Replay::default();
    let method = if let Some(continuation) = &launch.continuation {
        let method = if native.resume() {
            "session/resume"
        } else if native.load_session {
            "session/load"
        } else {
            return Err(error(
                RuntimeErrorKind::Unsupported,
                "Antigravity did not advertise native continuation",
            ));
        };
        if !native.list() {
            return Err(error(
                RuntimeErrorKind::Unsupported,
                "Antigravity continuation requires session/list workspace verification",
            ));
        }
        verify_workspace(transport, &launch.cwd, &continuation.resume_ref).await?;
        params["sessionId"] = json!(continuation.resume_ref);
        method
    } else {
        "session/new"
    };
    let replay_source = launch
        .continuation
        .as_ref()
        .map(|item| item.resume_ref.as_str())
        .filter(|_| method == "session/load");
    let setup = exchange(
        transport,
        method,
        params,
        replay_source.map(|id| (id, &mut replay)),
    )
    .await?;
    if !setup.is_object() {
        return Err(error(
            RuntimeErrorKind::Transport,
            "Malformed ACP session setup response",
        ));
    }
    let returned_id = match setup.get("sessionId") {
        Some(Value::String(id)) if wire::valid_id(id) => Some(id.as_str()),
        None => None,
        _ => {
            return Err(error(
                RuntimeErrorKind::Transport,
                "Invalid ACP session setup ID",
            ))
        }
    };
    if let Some(cwd) = setup.get("cwd") {
        if !cwd
            .as_str()
            .is_some_and(|cwd| same_workspace(&launch.cwd, cwd))
        {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "Antigravity attached a different workspace",
            ));
        }
    }
    let id = if let Some(continuation) = launch.continuation {
        if returned_id.is_some_and(|id| id != continuation.resume_ref) {
            return Err(error(
                RuntimeErrorKind::Uncertain,
                "Antigravity returned a different native continuation ID",
            ));
        }
        verify_workspace(transport, &launch.cwd, &continuation.resume_ref).await?;
        continuation.resume_ref
    } else {
        returned_id
            .filter(|id| wire::valid_id(id))
            .ok_or_else(|| {
                error(
                    RuntimeErrorKind::Transport,
                    "Antigravity did not return a native session ID",
                )
            })?
            .into()
    };
    let mut session = Session {
        permissions_source: match &launch.policy {
            e_runtime::LaunchPolicy::Managed(source) => Some(source.clone()),
            _ => None,
        },
        standalone_full_access: launch.policy == e_runtime::LaunchPolicy::FullAccess,
        native_auto: false,
        id,
        cwd: launch.cwd,
        native,
        catalog: Catalog::from_setup(&setup),
        permission_review,
        managed_mcp,
        capture_tools,
        system_guidance: launch.system_guidance,
        guidance_delivered: append_guidance,
        uncertain: method != "session/new",
        prompt: None,
        next_turn: 0,
        tools: HashMap::new(),
        evidence: HashMap::new(),
        settled: HashSet::new(),
        permissions: VecDeque::new(),
        permission_ids: Default::default(),
        next_permission: 1,
    };
    if let Some(route) = launch
        .initial_route
        .filter(|route| !session.catalog.confirms(route))
    {
        if session.uncertain {
            return Err(error(RuntimeErrorKind::Uncertain, "Cannot apply a different route to an Antigravity continuation without a native idle fence"));
        }
        session.set_route(transport, &route, None).await?;
    }
    let selected = session.catalog.route();
    let publish = |event| events.send(None, RuntimeEventKind::Agent(event));
    publish(AgentEvent::Session(SessionEvent::Attached(
        AttachedSession {
            id: session.id.clone(),
            protocol_version: Some(initialized.protocol_version),
            max_frame_bytes: Some(MAX_OUTBOUND_FRAME),
            status: session.status(),
            provider: selected.as_ref().map(|route| route.provider.clone()),
            model: selected.map(|route| route.model),
            mode: session
                .catalog
                .mode
                .as_ref()
                .map(|mode| mode.current.clone()),
            title: None,
            workspace: Some(session.cwd.to_string_lossy().into_owned()),
        },
    )))
    .await?;
    if method == "session/load" {
        let records = replay
            .messages
            .into_iter()
            .enumerate()
            .map(|(step, (user, text))| {
                record(if user {
                    user_fact(text, None)
                } else {
                    TimelineFact::AssistantMessage {
                        saved_sequence: None,
                        text,
                        reasoning: String::new(),
                        content: vec![],
                        turn: None,
                        step: Some(step as u64),
                        usage: None,
                    }
                })
            })
            .collect();
        publish(AgentEvent::Timeline(TimelineEvent::Snapshot {
            records,
            truncated: true,
        }))
        .await?;
    }
    publish(AgentEvent::Catalog(session.catalog.models())).await?;
    if session.uncertain {
        publish(uncertainty_event()).await?;
    }
    if session.native.list() && (session.native.resume() || session.native.load_session) {
        events
            .send(
                None,
                RuntimeEventKind::Continuation(NativeContinuation {
                    backend: BackendId::Antigravity,
                    resume_ref: session.id.clone(),
                    source_id: session.id.clone(),
                }),
            )
            .await?;
    }
    events
        .send(None, RuntimeEventKind::Ready(session.capabilities()))
        .await?;

    Ok(session)
}

fn same_workspace(requested: &std::path::Path, reported: &str) -> bool {
    let reported = std::path::Path::new(reported);
    reported.is_absolute()
        && (requested == reported
            || requested
                .canonicalize()
                .ok()
                .is_some_and(|cwd| reported.canonicalize().ok().as_ref() == Some(&cwd)))
}

async fn verify_workspace(
    transport: &mut Transport,
    cwd: &std::path::Path,
    id: &str,
) -> Result<(), RuntimeError> {
    let mut cursor = None;
    let mut matched = false;
    let mut seen = std::collections::HashSet::new();
    for _ in 0..4 {
        let mut params = json!({"cwd":cwd});
        if let Some(next) = cursor {
            params["cursor"] = Value::String(next);
        }
        let page = exchange(transport, "session/list", params, None).await?;
        let sessions = page["sessions"]
            .as_array()
            .filter(|page| page.len() <= 256)
            .ok_or_else(|| {
                error(
                    RuntimeErrorKind::Transport,
                    "Malformed or oversized ACP session list",
                )
            })?;
        for session in sessions.iter().filter(|session| session["sessionId"] == id) {
            if matched
                || !session["cwd"]
                    .as_str()
                    .is_some_and(|reported| same_workspace(cwd, reported))
            {
                return Err(error(
                    RuntimeErrorKind::Rejected,
                    "Antigravity continuation has ambiguous or different workspace scope",
                ));
            }
            matched = true;
        }
        match page.get("nextCursor") {
            None | Some(Value::Null) if matched => return Ok(()),
            None | Some(Value::Null) => break,
            Some(Value::String(next)) if wire::valid_id(next) && seen.insert(next.clone()) => {
                cursor = Some(next.clone())
            }
            _ => {
                return Err(error(
                    RuntimeErrorKind::Transport,
                    "Invalid ACP session list cursor",
                ))
            }
        }
    }
    Err(error(
        RuntimeErrorKind::Rejected,
        "Antigravity could not verify the continuation workspace",
    ))
}

async fn exchange(
    transport: &mut Transport,
    method: &str,
    params: Value,
    mut replay: Option<(&str, &mut Replay)>,
) -> Result<Value, RuntimeError> {
    transport
        .exchange(
            method,
            params,
            CONTROL_LIMIT,
            |method, params| {
                if method == acp::UPDATE {
                    if let Some((session, buffer)) = replay.as_mut() {
                        if let Some(update) =
                            acp::owned_update::<AntigravityUpdates>(&params, session)?
                        {
                            buffer.push(update);
                        }
                    }
                }
                Ok(())
            },
            |id, method, _| refusal(id, method),
        )
        .await?
        .map_err(|err| wire::report_rpc_error(err, method))
}

fn refusal(id: Value, method: &str) -> Value {
    if method == "session/request_permission" {
        wire::permission_response(&id, None)
    } else {
        rpc_error(
            id,
            -32601,
            "This eagent client has no handler for the requested operation",
        )
    }
}

async fn refuse(transport: &mut Transport, id: Value, method: &str) -> Result<(), RuntimeError> {
    transport.send(&refusal(id, method)).await
}

impl Session {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: if self.native.list() && (self.native.resume() || self.native.load_session) {
                Support::Available { constraints: vec!["Exact session, workspace verified through session/list; loaded sessions remain held without an idle fence".into()] }
            } else {
                Support::Unavailable("Antigravity continuation requires session/load or session/resume and session/list".into())
            },
            history_export: Support::Unavailable("No qualified Antigravity export with finalized branch coverage".into()),
            handoff: Support::Unavailable("No qualified Antigravity history/artifact read channel".into()),
            steering: Support::Unavailable("Overlapping ACP prompts are not qualified; cancel is not steering".into()),
            approvals: if self.permission_review { Support::Available { constraints: vec!["Complete tool context and one allow_once option; owned active prompt only".into()] } } else { Support::Unavailable("Complete permission review disabled".into()) },
            questions: Support::Unavailable("Antigravity ACP question mapping is not qualified".into()),
            native_child_observation: Support::Unavailable("Only tool-call/batch labels are projected; child identity and settlement are not qualified".into()),
            native_child_control: Support::Unsupported,
            host_tools: if self.managed_mcp {
                Support::Available { constraints: vec!["Binding-scoped application MCP; managed calls require an admitted run".into()] }
            } else {
                Support::Unavailable("Application MCP is unavailable for this session".into())
            },
            ..Capabilities::default()
        }
    }

    fn status(&self) -> AgentStatus {
        if !self.permissions.is_empty() {
            AgentStatus::Waiting
        } else if self.prompt.is_some() || !self.tools.is_empty() {
            AgentStatus::Running
        } else if self.uncertain {
            AgentStatus::Waiting
        } else {
            AgentStatus::Idle
        }
    }

    async fn publish_status(
        &self,
        endpoint: &RuntimeEndpoint,
        operation: Option<OperationId>,
    ) -> Result<(), RuntimeError> {
        send(
            endpoint,
            operation,
            AgentEvent::Session(SessionEvent::Status(self.status())),
        )
        .await
    }

    async fn publish_models(
        &self,
        endpoint: &RuntimeEndpoint,
        operation: Option<OperationId>,
    ) -> Result<(), RuntimeError> {
        send(
            endpoint,
            operation,
            AgentEvent::Catalog(self.catalog.models()),
        )
        .await
    }

    async fn event_loop(
        &mut self,
        transport: &mut Transport,
        endpoint: &mut RuntimeEndpoint,
    ) -> Result<(), RuntimeError> {
        loop {
            let deadline = self
                .prompt
                .as_ref()
                .and_then(|prompt| prompt.clock.deadline());
            tokio::select! {
                _ = e_runtime::wait_for_deadline(deadline) => {
                    let prompt = self.prompt.as_ref().expect("active deadline");
                    return Err(error(RuntimeErrorKind::Uncertain, if prompt.cancel.is_some() { "Antigravity did not return a prompt result after cancellation" } else { "Antigravity prompt deadline exceeded" }));
                }
                command = endpoint.commands.recv() => {
                    let Some(command) = command else { return Ok(()) };
                    let operation = command.operation;
                    if let Err(error) = self.command(transport, endpoint, command).await {
                        if matches!(error.kind, RuntimeErrorKind::Uncertain | RuntimeErrorKind::Transport) {
                            endpoint.events.send(Some(operation), RuntimeEventKind::Error(error.clone())).await?;
                            return Err(error);
                        }
                        if error.kind == RuntimeErrorKind::Cancelled { return Err(error); }
                        endpoint.events.send(Some(operation), RuntimeEventKind::Error(error)).await?;
                    }
                }
                frame = transport.recv() => match frame? {
                    Frame::Reply { id, result } => self.prompt_reply(transport, endpoint, id, result).await?,
                    Frame::Call { id, method, params } => self.call(transport, endpoint, id, &method, params).await?,
                    Frame::Notification { method, params } => self.notification(transport, endpoint, &method, params).await?,
                }
            }
        }
    }

    async fn command(
        &mut self,
        transport: &mut Transport,
        endpoint: &RuntimeEndpoint,
        envelope: CommandEnvelope,
    ) -> Result<(), RuntimeError> {
        let operation = envelope.operation;
        let op = Some(operation);
        let command = match envelope.command {
            RuntimeCommand::Agent(command) => command,
            RuntimeCommand::CancelSteer { .. } => {
                return Err(error(
                    RuntimeErrorKind::Unsupported,
                    "Antigravity does not expose native steering",
                ))
            }
            RuntimeCommand::NativeControl(_) => {
                return Err(error(
                    RuntimeErrorKind::Rejected,
                    "Typed control dispatch is inactive",
                ))
            }
            RuntimeCommand::PrepareBranch { .. } => {
                return Err(error(
                    RuntimeErrorKind::Unsupported,
                    "Antigravity does not expose native branches",
                ))
            }
            RuntimeCommand::ExportHistory(_) => {
                return Err(error(
                    RuntimeErrorKind::Unsupported,
                    "Antigravity ACP does not expose a bounded native history export",
                ))
            }
            RuntimeCommand::HostToolResponse(_) => {
                return Err(error(
                    RuntimeErrorKind::Unsupported,
                    "Antigravity host-tool callbacks are not supported",
                ))
            }
        };
        match command {
            AgentRequest::Input { prompt } => self.start(transport, endpoint, operation, prompt).await,
            AgentRequest::Interrupt => self.cancel(transport, endpoint, operation).await,
            AgentRequest::DecideApproval { key, decision } => self.answer(transport, endpoint, &key, decision).await,
            AgentRequest::ModelGet => self.publish_models(endpoint, op).await,
            AgentRequest::ModelSet { provider, model, reasoning_effort } => {
                self.require_idle()?;
                let result = self.set_route(transport, &ModelSelection { provider, model, reasoning_effort }, Some(endpoint)).await;
                self.publish_models(endpoint, if result.is_ok() { op } else { None }).await?;
                result
            }
            AgentRequest::Command { line, images } if images.is_empty() && (line == "/mode" || line.starts_with("/mode ")) => {
                if !line[5..].trim().is_empty() {
                    return Err(error(RuntimeErrorKind::Unsupported, "eagent keeps Antigravity permission mode native-owned"));
                }
                interaction(endpoint, op, self.read_mode(operation)?).await
            }
            AgentRequest::ListSessions => self.list(transport, endpoint, operation).await,
            AgentRequest::Ping => self.publish_status(endpoint, op).await,
            AgentRequest::History { .. } => Err(error(RuntimeErrorKind::Unsupported, "Antigravity has no qualified bounded history export")),
            AgentRequest::NewInput { .. } | AgentRequest::Attach { .. } => Err(error(RuntimeErrorKind::Unsupported, "Open a new Antigravity binding through its factory to create or resume a native session")),
            AgentRequest::Record { .. } | AgentRequest::CapturePromptState { .. } => Err(error(RuntimeErrorKind::Unsupported, "Antigravity cannot fence temporary routes against detached work")),
            AgentRequest::Steer { .. } => Err(error(RuntimeErrorKind::Unsupported, "Antigravity overlapping prompts are not qualified for steering")),
            _ => Err(error(RuntimeErrorKind::Unsupported, "This request is not supported by Antigravity ACP")),
        }
    }

    fn read_mode(&self, operation: OperationId) -> Result<InteractionEvent, RuntimeError> {
        let mode = self.catalog.mode.as_ref().ok_or_else(|| {
            error(
                RuntimeErrorKind::Unsupported,
                "Antigravity did not report session modes",
            )
        })?;
        let text = format!(
            "Current Antigravity mode: {}\n{}",
            mode.current,
            mode.descriptions()
        );
        Ok(InteractionEvent::CommandResult {
            id: format!("antigravity-mode-{}", operation.0),
            outcome: "success".into(),
            text: Some(text),
        })
    }

    fn require_idle(&self) -> Result<(), RuntimeError> {
        if self.status() == AgentStatus::Idle {
            Ok(())
        } else {
            Err(error(
                RuntimeErrorKind::Rejected,
                "Antigravity cannot mutate session settings without a confirmed idle session",
            ))
        }
    }

    async fn set_route(
        &mut self,
        transport: &mut Transport,
        route: &ModelSelection,
        endpoint: Option<&RuntimeEndpoint>,
    ) -> Result<(), RuntimeError> {
        if route.provider != PROVIDER {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "The model route does not belong to Antigravity",
            ));
        }
        if route.reasoning_effort.is_some() && self.catalog.get(Field::Effort).is_none() {
            return Err(error(RuntimeErrorKind::Unsupported, "This Antigravity catalog encodes effort in the model choice or does not offer independent effort"));
        }
        let changes_model = self
            .catalog
            .get(Field::Model)
            .is_some_and(|model| model.current != route.model);
        self.mutate(transport, Field::Model, &route.model, endpoint)
            .await?;
        if let Some(effort) = &route.reasoning_effort {
            if let Err(failure) = self
                .mutate(transport, Field::Effort, effort, endpoint)
                .await
            {
                return Err(if changes_model {
                    error(
                        RuntimeErrorKind::Uncertain,
                        "Antigravity changed the model but did not confirm the requested reasoning effort; no input was sent",
                    )
                } else {
                    failure
                });
            }
        }
        if !self.catalog.confirms(route) {
            return Err(error(
                RuntimeErrorKind::Uncertain,
                "Antigravity did not confirm the entire requested route",
            ));
        }
        Ok(())
    }

    async fn mutate(
        &mut self,
        transport: &mut Transport,
        field: Field,
        target: &str,
        endpoint: Option<&RuntimeEndpoint>,
    ) -> Result<(), RuntimeError> {
        let current = self.catalog.get(field).ok_or_else(|| {
            error(
                RuntimeErrorKind::Unsupported,
                "Antigravity did not advertise that native catalog",
            )
        })?;
        if current.current == target {
            return Ok(());
        }
        let (method, params) = current.mutation(&self.id, target, field)?;
        let value = match endpoint {
            Some(endpoint) => self.control(transport, endpoint, method, params).await,
            None => exchange(transport, method, params, None).await,
        }
        .map_err(|err| {
            if err.kind == RuntimeErrorKind::Transport {
                error(
                    RuntimeErrorKind::Uncertain,
                    "Could not verify the Antigravity setting mutation",
                )
            } else {
                err
            }
        })?;
        self.catalog.apply_mutation(field, method, target, &value)
    }

    async fn control(
        &mut self,
        transport: &mut Transport,
        endpoint: &RuntimeEndpoint,
        method: &str,
        params: Value,
    ) -> Result<Value, RuntimeError> {
        timeout(CONTROL_LIMIT, async {
            let expected = transport.request(method, params).await?;
            loop {
                match transport.recv().await? {
                    Frame::Reply { id, result } if id == expected => {
                        return result.map_err(|err| wire::report_rpc_error(err, method))
                    }
                    Frame::Reply { .. } => {
                        return Err(error(
                            RuntimeErrorKind::Transport,
                            "Unexpected ACP reply ID during session control",
                        ))
                    }
                    Frame::Notification { method, params } => {
                        self.notification(transport, endpoint, &method, params)
                            .await?
                    }
                    Frame::Call { id, method, .. } => {
                        // Interactive decisions must not wait behind a control exchange.
                        refuse(transport, id, &method).await?;
                    }
                }
            }
        })
        .await
        .map_err(|_| {
            error(
                RuntimeErrorKind::Uncertain,
                format!("ACP {method} deadline exceeded"),
            )
        })?
    }

    async fn list(
        &mut self,
        transport: &mut Transport,
        endpoint: &RuntimeEndpoint,
        operation: OperationId,
    ) -> Result<(), RuntimeError> {
        use e_runtime::agent::SessionSummary;
        if !self.native.list() {
            return Err(error(
                RuntimeErrorKind::Unsupported,
                "Antigravity did not advertise session/list",
            ));
        }
        if self.prompt.is_some() || !self.permissions.is_empty() {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "Cannot list Antigravity sessions during a prompt or pending question",
            ));
        }
        // The common list response has no cursor. Bound retrieval, and reject incomplete listings.
        let mut sessions = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..4 {
            let params = cursor.as_ref().map_or_else(
                || json!({"cwd":self.cwd}),
                |cursor| json!({"cwd":self.cwd,"cursor":cursor}),
            );
            let value = self
                .control(transport, endpoint, "session/list", params)
                .await?;
            let entries = value
                .get("sessions")
                .and_then(Value::as_array)
                .ok_or_else(|| error(RuntimeErrorKind::Transport, "Malformed ACP session list"))?;
            for entry in entries {
                let Some(id) = entry
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .filter(|id| wire::valid_id(id))
                else {
                    return Err(error(
                        RuntimeErrorKind::Transport,
                        "Invalid ACP session-list ID",
                    ));
                };
                if sessions.len() == 256 {
                    return Err(error(
                        RuntimeErrorKind::Unsupported,
                        "Antigravity session listing exceeds the application bound",
                    ));
                }
                sessions.push(SessionSummary {
                    id: id.into(),
                    title: bounded(
                        entry.get("title").and_then(Value::as_str).unwrap_or(id),
                        1024,
                    ),
                    live: id == self.id,
                    created_at: 0,
                    modified_at: None,
                });
            }
            match value.get("nextCursor") {
                None | Some(Value::Null) => {
                    return send(
                        endpoint,
                        Some(operation),
                        AgentEvent::Session(SessionEvent::List {
                            sessions,
                            titles_pending: false,
                        }),
                    )
                    .await
                }
                Some(Value::String(next)) if wire::valid_id(next) && seen.insert(next.clone()) => {
                    cursor = Some(next.clone())
                }
                _ => {
                    return Err(error(
                        RuntimeErrorKind::Transport,
                        "Invalid ACP session-list cursor",
                    ))
                }
            }
        }
        Err(error(
            RuntimeErrorKind::Unsupported,
            "Antigravity session listing exceeds the application page bound",
        ))
    }
    async fn start(
        &mut self,
        transport: &mut Transport,
        endpoint: &RuntimeEndpoint,
        operation: OperationId,
        prompt: PromptInput,
    ) -> Result<(), RuntimeError> {
        if self.status() != AgentStatus::Idle {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "Antigravity has unsettled work, a pending prompt, or a pending decision",
            ));
        }
        let (mut blocks, display) = build_prompt(prompt, self.native.images())?;
        if let Some(source) = self.permissions_source.clone() {
            let mode = self.catalog.mode.as_ref();
            let auto = source.level() == e_runtime::PermissionLevel::Automatic
                && mode.is_some_and(|m| {
                    m.offers("auto")
                        && m.offers("default")
                        && matches!(m.current.as_str(), "default" | "auto")
                });
            if auto
                || self.native_auto
                || mode.is_some_and(|m| matches!(m.current.as_str(), "auto" | "auto_edit" | "yolo"))
            {
                self.mutate(
                    transport,
                    Field::Mode,
                    if auto { "auto" } else { "default" },
                    Some(endpoint),
                )
                .await?;
                self.native_auto = auto;
                if auto && source.level() != e_runtime::PermissionLevel::Automatic {
                    self.mutate(transport, Field::Mode, "default", Some(endpoint))
                        .await?;
                    self.native_auto = false;
                }
            }
        }
        // Mode controls can dispatch late notifications from the preceding turn.
        if self.status() != AgentStatus::Idle {
            return Err(error(RuntimeErrorKind::Rejected, "Antigravity reported unsettled work while applying permissions; the new prompt was not sent"));
        }
        let mut carries_guidance = false;
        if !display.trim_start().starts_with('/') && !self.guidance_delivered {
            let leading = blocks.first_mut().filter(|block| block["type"] == "text");
            let text = leading
                .as_ref()
                .and_then(|block| block["text"].as_str())
                .unwrap_or("");
            let (text, wrapped) = acp_prompt_with_instructions(text, &self.system_guidance, false);
            if wrapped {
                let block = json!({"type":"text","text":text});
                if let Some(leading) = leading {
                    *leading = block;
                } else {
                    blocks.insert(0, block);
                }
                carries_guidance = true;
            }
        }
        self.next_turn = self.next_turn.checked_add(1).ok_or_else(|| {
            error(
                RuntimeErrorKind::Transport,
                "Antigravity turn identity limit",
            )
        })?;
        let id = transport.prompt(&self.id, blocks).await.map_err(|err| {
            if err.kind == RuntimeErrorKind::Transport {
                error(
                    RuntimeErrorKind::Uncertain,
                    "Could not confirm Antigravity prompt delivery; it will not be replayed",
                )
            } else {
                err
            }
        })?;
        self.settled.clear();
        self.evidence.clear();
        self.permission_ids.clear();
        self.prompt = Some(Prompt {
            id,
            turn: u64::from(self.next_turn),
            step: 0,
            operation,
            clock: PromptClock::new(BACKEND, Instant::now().into_std()),
            cancel: None,
            user_text: Some(display),
            carries_guidance,
            unanswered_decline: false,
            text: String::new(),
            thought: String::new(),
        });
        interaction(
            endpoint,
            Some(operation),
            InteractionEvent::PromptDispatched {
                record_id: None,
                request_id: id.to_string(),
                session_id: self.id.clone(),
            },
        )
        .await?;
        self.publish_status(endpoint, Some(operation)).await
    }

    async fn admit(&mut self, endpoint: &RuntimeEndpoint) -> Result<(), RuntimeError> {
        if let Some(prompt) = &mut self.prompt {
            if let Some(user) = prompt.user_text.take() {
                self.guidance_delivered |= prompt.carries_guidance;
                let operation = Some(prompt.operation);
                interaction(
                    endpoint,
                    operation,
                    InteractionEvent::PromptAdmission {
                        request_id: prompt.id.to_string(),
                        session_id: self.id.clone(),
                        expects_run: true,
                    },
                )
                .await?;
                timeline(endpoint, operation, user_fact(user, Some("user".into()))).await?;
                timeline(endpoint, operation, TimelineFact::RunStarted).await?;
                timeline(endpoint, operation, TimelineFact::TurnStart).await?;
            }
        }
        Ok(())
    }

    async fn cancel(
        &mut self,
        transport: &mut Transport,
        endpoint: &RuntimeEndpoint,
        operation: OperationId,
    ) -> Result<(), RuntimeError> {
        let Some(prompt) = &mut self.prompt else {
            return Err(error(RuntimeErrorKind::Unsupported, "No Antigravity prompt is pending; ACP cannot cancel detached work individually or prove that it stopped"));
        };
        if prompt.cancel.is_some() {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "Antigravity cancellation is already awaiting the native prompt result",
            ));
        }
        prompt.cancel = Some(operation);
        prompt
            .clock
            .request_stop(BACKEND, Instant::now().into_std());
        transport.cancel_prompt(&self.id).await?;
        self.withdraw(transport, endpoint).await?;
        self.publish_status(endpoint, Some(operation)).await
    }

    async fn prompt_settlement(
        &self,
        endpoint: &RuntimeEndpoint,
        id: u64,
        operation: OperationId,
        confirmed: bool,
    ) -> Result<(), RuntimeError> {
        interaction(
            endpoint,
            Some(operation),
            InteractionEvent::PromptSettlement {
                request_id: id.to_string(),
                session_id: self.id.clone(),
                confirmed,
            },
        )
        .await
    }

    async fn prompt_reply(
        &mut self,
        transport: &mut Transport,
        endpoint: &RuntimeEndpoint,
        id: u64,
        result: Result<Value, RpcError>,
    ) -> Result<(), RuntimeError> {
        if self.prompt.as_ref().is_none_or(|prompt| prompt.id != id) {
            return Err(error(
                RuntimeErrorKind::Transport,
                "Unexpected ACP prompt reply ID",
            ));
        }
        let outcome = match result {
            Ok(value) => {
                let reply: wire::PromptResult = wire::decode(value, "prompt response")?;
                if reply.stop_reason == "cancelled"
                    && self.prompt.as_ref().is_some_and(|p| p.user_text.is_some())
                {
                    return Err(error(RuntimeErrorKind::Uncertain, "Antigravity cancelled before confirming prompt admission; input was not replayed"));
                }
                self.admit(endpoint).await?;
                Ok(reply.stop_reason)
            }
            Err(err) => {
                let code = err.code;
                let mut failure = wire::report_rpc_error(err, "session/prompt");
                failure.kind = if matches!(code, -32601 | -32602 | -32000) {
                    RuntimeErrorKind::Rejected
                } else {
                    RuntimeErrorKind::Uncertain
                };
                Err(failure)
            }
        };
        self.withdraw(transport, endpoint).await?;
        let mut prompt = self.prompt.take().expect("matched prompt");
        let operation = Some(prompt.operation);
        if let Some(fact) = prompt.finish_segment(true) {
            timeline(endpoint, operation, fact).await?;
        }
        self.uncertain |= !self.tools.is_empty();
        match outcome {
            Ok(reason) => {
                let reason = match reason.as_str() {
                    "end_turn" | "max_tokens" | "max_turn_requests" | "refusal" | "cancelled" => {
                        reason
                    }
                    _ => {
                        self.uncertain = true;
                        "unknown ACP stop reason".into()
                    }
                };
                if reason == "end_turn"
                    && prompt.unanswered_decline
                    && !self.uncertain
                    && prompt.cancel.is_none()
                {
                    interaction(
                        endpoint,
                        operation,
                        InteractionEvent::Error {
                            code: e_agent_adapter::permission::REVIEW_DECLINED.into(),
                            message: "Antigravity ended the turn without a final reply after a permission request was automatically declined. Task completion is unconfirmed.".into(),
                        },
                    )
                    .await?;
                }
                if let Some(cancel) = prompt
                    .cancel
                    .filter(|_| reason != "cancelled" || self.uncertain)
                {
                    self.uncertain = true;
                    let message = if reason == "cancelled" {
                        NO_SETTLEMENT
                    } else {
                        "Antigravity returned without confirming cancellation or detached-work settlement"
                    };
                    endpoint
                        .events
                        .send(
                            Some(cancel),
                            RuntimeEventKind::Error(error(RuntimeErrorKind::Uncertain, message)),
                        )
                        .await?;
                }
                timeline(
                    endpoint,
                    operation,
                    TimelineFact::TurnEnd {
                        reason: Some(reason),
                        error_message: None,
                        error_code: None,
                    },
                )
                .await?;
            }
            Err(mut err) => {
                self.uncertain |= prompt.user_text.is_none()
                    || prompt.cancel.is_some()
                    || !matches!(
                        err.kind,
                        RuntimeErrorKind::Rejected | RuntimeErrorKind::Unsupported
                    );
                if self.uncertain {
                    err.kind = RuntimeErrorKind::Uncertain;
                }
                if prompt.user_text.is_none() {
                    timeline(
                        endpoint,
                        operation,
                        TimelineFact::TurnEnd {
                            reason: Some("error".into()),
                            error_message: Some(err.message.clone()),
                            error_code: None,
                        },
                    )
                    .await?;
                }
                endpoint
                    .events
                    .send(operation, RuntimeEventKind::Error(err))
                    .await?;
                if let Some(cancel) = prompt.cancel {
                    endpoint
                        .events
                        .send(
                            Some(cancel),
                            RuntimeEventKind::Error(error(
                                RuntimeErrorKind::Uncertain,
                                NO_SETTLEMENT,
                            )),
                        )
                        .await?;
                }
            }
        }
        if self.uncertain {
            self.publish_uncertainty(endpoint, operation).await?;
        } else if prompt.user_text.is_none() {
            timeline(endpoint, operation, TimelineFact::RunFinished).await?;
        }
        self.prompt_settlement(endpoint, id, prompt.operation, !self.uncertain)
            .await?;
        self.publish_status(endpoint, operation).await
    }

    async fn publish_uncertainty(
        &self,
        endpoint: &RuntimeEndpoint,
        operation: Option<OperationId>,
    ) -> Result<(), RuntimeError> {
        debug_assert!(self.prompt.is_none());
        send(endpoint, operation, uncertainty_event()).await
    }

    fn update_operation(&self) -> Option<OperationId> {
        self.prompt.as_ref().map(|prompt| prompt.operation)
    }

    async fn notification(
        &mut self,
        transport: &mut Transport,
        endpoint: &RuntimeEndpoint,
        method: &str,
        params: Value,
    ) -> Result<(), RuntimeError> {
        if method == "$/cancelRequest" {
            if let Some(id) = params.get("id") {
                self.withdraw_matching(transport, endpoint, |pending| &pending.id == id)
                    .await?;
            }
            return Ok(());
        }
        if method != acp::UPDATE {
            return Ok(());
        }
        let Some(update) = acp::owned_update::<AntigravityUpdates>(&params, &self.id)? else {
            return Ok(());
        };
        let Some(kind) = update.get("sessionUpdate").and_then(Value::as_str) else {
            return Err(error(
                RuntimeErrorKind::Transport,
                "ACP session update is missing its type",
            ));
        };
        // Standard ACP updates identify the session, not the prompt. When prior work
        // may still exist, keep these updates live and session-scoped.
        let operation = self.update_operation();
        match kind {
            "agent_message_chunk" | "agent_thought_chunk" => {
                let Some(text) = update.get("content").and_then(acp::text) else {
                    return Ok(());
                };
                if operation.is_some() {
                    self.admit(endpoint).await?;
                }
                if kind == "agent_message_chunk" {
                    if let Some(prompt) = self.prompt.as_mut() {
                        if !text.trim().is_empty() {
                            prompt.unanswered_decline = false;
                        }
                        let mut remaining = text;
                        while !remaining.is_empty() {
                            let end = remaining.floor_char_boundary(
                                (MAX_TEXT - prompt.text.len()).min(remaining.len()),
                            );
                            if end != 0 {
                                let (part, rest) = remaining.split_at(end);
                                prompt.text.push_str(part);
                                remaining = rest;
                                timeline(
                                    endpoint,
                                    operation,
                                    TimelineFact::AssistantChunk {
                                        text: part.to_owned(),
                                        reasoning: String::new(),
                                        turn: Some(prompt.turn),
                                        step: Some(prompt.step),
                                        usage: None,
                                    },
                                )
                                .await?;
                            }
                            if !remaining.is_empty() {
                                if let Some(fact) = prompt.finish_segment(false) {
                                    timeline(endpoint, operation, fact).await?;
                                }
                            }
                        }
                        return Ok(());
                    }
                }
                let (text, turn, step) = if let Some(prompt) = self.prompt.as_mut() {
                    let text = bounded_chunk(text, MAX_TEXT - prompt.thought.len());
                    prompt.thought.push_str(&text);
                    (text, prompt.turn, prompt.step)
                } else {
                    if !self.uncertain {
                        self.uncertain = true;
                        self.publish_uncertainty(endpoint, None).await?;
                        self.publish_status(endpoint, None).await?;
                    }
                    (bounded_chunk(text, MAX_TEXT), 0, 0)
                };
                if text.is_empty() {
                    return Ok(());
                }
                let (text, reasoning) = if kind == "agent_thought_chunk" {
                    (String::new(), text)
                } else {
                    (text, String::new())
                };
                timeline(
                    endpoint,
                    operation,
                    TimelineFact::AssistantChunk {
                        text,
                        reasoning,
                        turn: Some(turn),
                        step: Some(step),
                        usage: None,
                    },
                )
                .await?;
            }
            "tool_call" | "tool_call_update" => {
                if operation.is_some() {
                    self.admit(endpoint).await?;
                }
                self.tool(transport, endpoint, operation, update).await?;
            }
            "plan" => {
                if operation.is_some() {
                    self.admit(endpoint).await?;
                }
                let todos = update
                    .get("entries")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .take(128)
                    .filter_map(|entry| {
                        Some((
                            bounded(entry.get("content")?.as_str()?, 1024),
                            bounded(entry.get("status")?.as_str()?, 32),
                        ))
                    })
                    .collect();
                timeline(endpoint, operation, TimelineFact::TodoWrite { todos }).await?;
            }
            "config_option_update" => {
                let config = update
                    .get("configOptions")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        error(
                            RuntimeErrorKind::Transport,
                            "Invalid ACP config option update",
                        )
                    })?;
                let previous = self.catalog.mode.as_ref().map(|mode| mode.current.clone());
                let had_model = self.catalog.model.is_some();
                self.catalog.apply_config(config);
                if had_model && self.catalog.model.is_none() {
                    return Err(error(
                        RuntimeErrorKind::Uncertain,
                        "Antigravity no longer confirms the active model; the binding was retired",
                    ));
                }
                if let Some(mode) = self
                    .catalog
                    .mode
                    .as_ref()
                    .filter(|mode| previous.as_ref() != Some(&mode.current))
                {
                    timeline(
                        endpoint,
                        operation,
                        TimelineFact::ModeChanged {
                            mode: mode.current.clone(),
                        },
                    )
                    .await?;
                }
                self.publish_models(endpoint, operation).await?;
            }
            "current_mode_update" => {
                if let Some((mode, current)) = self.catalog.mode.as_mut().zip(
                    update
                        .get("currentModeId")
                        .and_then(Value::as_str)
                        .filter(|id| wire::valid_id(id)),
                ) {
                    mode.current = current.into();
                    timeline(
                        endpoint,
                        operation,
                        TimelineFact::ModeChanged {
                            mode: current.into(),
                        },
                    )
                    .await?;
                }
            }
            "session_info_update" => {
                if let Some(title) = update.get("title").and_then(Value::as_str) {
                    send(
                        endpoint,
                        operation,
                        AgentEvent::Session(SessionEvent::Title(bounded(title, 1024))),
                    )
                    .await?;
                }
            }
            _ => {} // Includes history-only user chunks: live input is echoed once on native admission.
        }
        Ok(())
    }

    async fn tool(
        &mut self,
        transport: &mut Transport,
        endpoint: &RuntimeEndpoint,
        operation: Option<OperationId>,
        update: &Value,
    ) -> Result<(), RuntimeError> {
        let before = self.uncertain;
        let Some(projected) = self.project_tool(operation.is_some(), update)? else {
            return Ok(());
        };
        if !before && self.uncertain && operation.is_none() {
            self.publish_uncertainty(endpoint, None).await?;
        }
        if let Some(id) = projected.withdraw {
            self.withdraw_matching(transport, endpoint, |pending| pending.tool_id == id)
                .await?;
        }
        for (fact, raw) in projected.facts {
            self.tool_timeline(endpoint, operation, fact, raw).await?;
        }
        self.publish_status(endpoint, operation).await
    }

    fn project_tool<'a>(
        &mut self,
        foreground: bool,
        update: &'a Value,
    ) -> Result<Option<ToolProjection<'a>>, RuntimeError> {
        let id = update
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|id| wire::valid_id(id))
            .ok_or_else(|| {
                error(
                    RuntimeErrorKind::Transport,
                    "Missing or invalid ACP tool ID",
                )
            })?;
        if self.settled.contains(id) {
            return Ok(None);
        }
        self.uncertain |= !foreground || update["rawInput"]["IsDaemon"] == true;
        let mut facts = Vec::new();
        let status = update["status"].as_str();
        let terminal = match status {
            Some("completed") => Some(ActivityState::Success),
            Some("failed") => Some(ActivityState::Failure),
            Some("cancelled") => Some(ActivityState::Cancelled),
            _ => None,
        };
        let conflict = !self.evidence.entry(id.into()).or_default().observe(update);
        if terminal.is_some() {
            self.evidence.remove(id);
        }
        let withdraw = (terminal.is_some() || conflict).then_some(id);
        let (previous, mut result) = self
            .tools
            .remove(id)
            .map(|(call, result)| (Some(call), result))
            .unwrap_or_default();
        if previous.is_none() {
            if let Some(fact) = self
                .prompt
                .as_mut()
                .and_then(|prompt| prompt.finish_segment(false))
            {
                facts.push((fact, None));
            }
            if terminal.is_none() && self.tools.len() == MAX_OPEN_TOOLS {
                return Err(error(
                    RuntimeErrorKind::Uncertain,
                    "Too many unresolved Antigravity tool calls to track safely",
                ));
            }
        }
        let state = match status {
            Some("pending") => ActivityState::Waiting,
            Some("in_progress") => ActivityState::Running,
            _ => previous
                .as_ref()
                .map_or(ActivityState::Running, |p| p.state),
        };
        let mut call = e_agent_acp::tool::call(
            update,
            &update["rawInput"],
            previous.as_ref().map(|c| &c.call),
        );
        if matches!(
            update["title"].as_str(),
            Some(
                "Running start_subagent"
                    | "Run start_subagent?"
                    | "Running invoke_subagent"
                    | "Run invoke_subagent"
                    | "Run invoke_subagent?"
            )
        ) && matches!(call, ToolCall::Custom { name: None, .. })
            && update.pointer("/_meta/is_mcp_tool_call") != Some(&Value::Bool(true))
        {
            call = ToolCall::custom(
                Some("antigravity"),
                Some("native-child-batch"),
                None,
                update["title"].as_str(),
            );
        }
        let invocation = call.invoke(id, state);
        if previous.as_ref() != Some(&invocation)
            || (self.capture_tools && !update["rawInput"].is_null())
        {
            facts.push((invocation.clone().fact(), update.get("rawInput")));
        }
        let output = tool_output(update);
        if !output.is_empty() {
            result.truncated |= output.len() > 8192;
            result.output = Some(bounded(&output, 8192));
        }
        let raw = &update["rawOutput"];
        result.exit_code = e_agent_acp::tool::exit_code(update, result.exit_code);
        result.duration_ms = raw["durationMs"].as_u64().or(result.duration_ms);
        result.truncated |= raw["truncated"] == true;
        if let Some(state) = terminal {
            if self.settled.len() == MAX_SETTLED_TOOLS {
                return Err(error(
                    RuntimeErrorKind::Uncertain,
                    "Antigravity exceeded the tool identity limit for this turn",
                ));
            }
            self.settled.insert(id.to_owned());
            facts.push((
                result.project(id.into(), state, false),
                update
                    .get("rawOutput")
                    .filter(|v| !v.is_null())
                    .or_else(|| update.get("content")),
            ));
        } else {
            self.tools.insert(id.into(), (invocation, result));
        }
        Ok(Some(ToolProjection { withdraw, facts }))
    }

    async fn tool_timeline(
        &self,
        endpoint: &RuntimeEndpoint,
        operation: Option<OperationId>,
        fact: TimelineFact,
        payload: Option<&Value>,
    ) -> Result<(), RuntimeError> {
        if let Some(payload) = payload.filter(|value| self.capture_tools && !value.is_null()) {
            endpoint
                .events
                .send(
                    operation,
                    RuntimeEventKind::CapturedTool {
                        record: record(fact),
                        payload: payload.clone(),
                    },
                )
                .await
        } else {
            timeline(endpoint, operation, fact).await
        }
    }

    async fn call(
        &mut self,
        transport: &mut Transport,
        endpoint: &RuntimeEndpoint,
        id: Value,
        method: &str,
        params: Value,
    ) -> Result<(), RuntimeError> {
        if method != "session/request_permission"
            || !(self.permission_review || self.standalone_full_access)
        {
            return refuse(transport, id, method).await;
        }
        let Some(operation) = self.update_operation() else {
            // Standard ACP has no prompt ID on permission callbacks. Do not
            // grant requests when prior, unconfirmed work may own them.
            return refuse(transport, id, method).await;
        };
        let operation = Some(operation);
        if params["sessionId"] != self.id
            || self.prompt.as_ref().is_some_and(|p| p.cancel.is_some())
        {
            return refuse(transport, id, method).await;
        }
        if self.permission_ids.len() >= 4096 || !self.permission_ids.insert(id.clone()) {
            return Err(error(
                RuntimeErrorKind::Uncertain,
                "Antigravity repeated or exceeded the prompt permission identity limit",
            ));
        }
        let context = self.permission_context(&params);
        let request: Permission = match wire::decode(params, "permission request") {
            Ok(request) => request,
            Err(_) => {
                transport
                    .send(&rpc_error(id, -32602, "Invalid ACP permission request"))
                    .await?;
                self.prompt
                    .as_mut()
                    .expect("owned permission")
                    .unanswered_decline = true;
                return interaction(
                    endpoint,
                    operation,
                    e_agent_adapter::permission::review_declined(
                        "invalid Antigravity permission request",
                    ),
                )
                .await;
            }
        };
        let key = self.next_review_key(endpoint.events.binding())?;
        if context.conflict {
            self.withdraw_matching(transport, endpoint, |pending| {
                pending.tool_id == request.tool_call.tool_call_id
            })
            .await?;
        }
        let (review, allowed_once) = match self.classify_permission(&request, &key, context) {
            Ok(review) => review,
            Err(reason) => {
                transport
                    .send(&wire::permission_response(&id, None))
                    .await?;
                self.prompt
                    .as_mut()
                    .expect("owned permission")
                    .unanswered_decline = true;
                return interaction(
                    endpoint,
                    operation,
                    e_agent_adapter::permission::review_declined(reason),
                )
                .await;
            }
        };
        self.admit(endpoint).await?;
        if self.standalone_full_access && review.automation.is_some() {
            return transport
                .send(&wire::permission_response(
                    &id,
                    Some(&allowed_once.option_id),
                ))
                .await;
        }
        if !self.permission_review {
            return refuse(transport, id, method).await;
        }
        let pending = pending_permission(id, operation, &request, review, allowed_once);
        let first = self.permissions.is_empty();
        self.permissions.push_back(pending);
        if first {
            self.publish_status(endpoint, operation).await?;
            self.publish_permission(endpoint).await?;
        }
        Ok(())
    }

    fn permission_context(&mut self, params: &Value) -> PermissionContext {
        let tool = &params["toolCall"];
        let conflict = tool["toolCallId"]
            .as_str()
            .filter(|id| wire::valid_id(id))
            .is_some_and(|id| {
                !self
                    .evidence
                    .entry(id.to_owned())
                    .or_default()
                    .observe(tool)
            });
        PermissionContext {
            conflict,
            mcp: e_agent_acp::permission::Acp::mcp(tool),
            native: params["_meta"].is_null()
                && tool["_meta"].is_null()
                && tool["name"].is_null()
                && tool["rawInput"]["IsDaemon"] != true,
        }
    }

    fn next_review_key(
        &mut self,
        binding: e_runtime::Binding,
    ) -> Result<ApprovalKey, RuntimeError> {
        let id = self.next_permission;
        self.next_permission = id.checked_add(1).ok_or_else(|| {
            error(
                RuntimeErrorKind::Transport,
                "Antigravity permission ID limit",
            )
        })?;
        Ok(ApprovalKey {
            binding,
            request_id: format!("antigravity-permission-{id}"),
        })
    }

    fn classify_permission<'a>(
        &self,
        request: &'a Permission,
        key: &ApprovalKey,
        context: PermissionContext,
    ) -> Result<(ApprovalReview, &'a PermissionOption), &'static str> {
        let (mut review, allowed) = self.review(request, key)?;
        let tool = &request.tool_call;
        if (self.uncertain && !self.tools.contains_key(&tool.tool_call_id))
            || (self.permissions_source.is_none() && !self.standalone_full_access)
        {
            return if context.conflict {
                Err("the Antigravity permission contains conflicting evidence")
            } else {
                Ok((review, allowed))
            };
        }
        use e_agent_acp::permission::{AcpCall, Handler};
        let input = tool.raw_input.as_ref();
        let exact = !self.native_auto
            && !self
                .catalog
                .mode
                .as_ref()
                .is_some_and(|mode| mode.current == "auto")
            && !self.uncertain
            && context.native
            && !self
                .tools
                .get(&tool.tool_call_id)
                .is_some_and(|(t, _)| matches!(t.call, ToolCall::Custom { .. }))
            && input.is_some_and(|v| {
                working_directory(v).flatten().is_some()
                    && v.as_object().is_some_and(|args| {
                        args.keys().all(|k| {
                            matches!(k.as_str(), "CommandLine" | "command" | "Cwd" | "cwd")
                        })
                    })
            });
        let operation = super::permission::Handler.operation(AcpCall {
            kind: tool.kind.as_deref(),
            command: input.and_then(command_line).flatten(),
            mcp: context.mcp,
            exact,
        });
        review.automation = e_agent_acp::permission::Acp::correlate(
            operation.or(Some(e_runtime::ToolOperation::Native)),
            context.conflict,
        )?;
        Ok((review, allowed))
    }

    fn review<'a>(
        &self,
        request: &'a Permission,
        key: &ApprovalKey,
    ) -> Result<(ApprovalReview, &'a PermissionOption), &'static str> {
        let tool = &request.tool_call;
        if request.session_id != self.id
            || self.settled.contains(&tool.tool_call_id)
            || tool
                .status
                .as_deref()
                .is_some_and(|s| !matches!(s, "pending" | "in_progress"))
        {
            return Err("the Antigravity tool is no longer pending");
        }
        if request.is_question()
            || self
                .evidence
                .get(&tool.tool_call_id)
                .is_some_and(|seen| seen.consent)
            || self.permissions.len() == MAX_PERMISSIONS
        {
            return Err("unsupported Antigravity interaction or permission queue full");
        }
        let allowed = single_option(request, "allow_once")
            .filter(|_| request.valid_options())
            .ok_or("Antigravity did not offer an unambiguous one-time permission")?;
        let review = approval_review(request, key.clone())
            .ok_or("Antigravity review is incomplete or contains conflicting evidence")?;
        if !review.is_reviewable(tool.title.as_deref().unwrap_or_default()) {
            return Err("Antigravity review exceeds the display limit or contains unsafe text");
        }
        Ok((review, allowed))
    }

    async fn publish_permission(&self, endpoint: &RuntimeEndpoint) -> Result<(), RuntimeError> {
        if let Some(front) = self.permissions.front() {
            interaction(endpoint, front.operation, front.event.clone()).await?;
        }
        Ok(())
    }

    async fn answer(
        &mut self,
        transport: &mut Transport,
        endpoint: &RuntimeEndpoint,
        key: &ApprovalKey,
        decision: ApprovalDecision,
    ) -> Result<(), RuntimeError> {
        let pending = self
            .permissions
            .front()
            .filter(|pending| {
                &pending.key == key
                    && self.update_operation() == pending.operation
                    && !self.settled.contains(&pending.tool_id)
            })
            .ok_or_else(|| {
                error(
                    RuntimeErrorKind::Rejected,
                    "This Antigravity request is no longer pending",
                )
            })?;
        let current_request_only =
            e_agent_acp::permission::Acp::declined(&pending.event, ApprovalDecision::Deny);
        let declined = current_request_only
            && (decision == ApprovalDecision::Deny
                || self
                    .permissions_source
                    .as_ref()
                    .is_some_and(|source| source.level() != e_runtime::PermissionLevel::Full));
        let option = if declined {
            None
        } else if decision == ApprovalDecision::Approve {
            Some(pending.allowed_once.as_str())
        } else {
            pending.reject_once.as_deref()
        };
        transport
            .send(&wire::permission_response(&pending.id, option))
            .await?;
        let pending = self.permissions.pop_front().expect("matched permission");
        self.clear_permission(endpoint, pending).await?;
        if declined {
            self.prompt
                .as_mut()
                .expect("owned permission")
                .unanswered_decline = true;
            interaction(
                endpoint,
                self.update_operation(),
                e_agent_adapter::permission::review_declined(
                    "conflicting Antigravity tool evidence",
                ),
            )
            .await?;
        }
        self.publish_status(endpoint, self.update_operation())
            .await?;
        self.publish_permission(endpoint).await
    }

    async fn withdraw(
        &mut self,
        transport: &mut Transport,
        endpoint: &RuntimeEndpoint,
    ) -> Result<(), RuntimeError> {
        self.withdraw_matching(transport, endpoint, |_| true).await
    }

    async fn withdraw_matching(
        &mut self,
        transport: &mut Transport,
        endpoint: &RuntimeEndpoint,
        matches: impl Fn(&PendingPermission) -> bool,
    ) -> Result<(), RuntimeError> {
        let front_removed = self.permissions.front().is_some_and(&matches);
        let mut cursor = 0;
        while cursor < self.permissions.len() {
            if !matches(&self.permissions[cursor]) {
                cursor += 1;
                continue;
            }
            let pending = self.permissions.remove(cursor).expect("matched permission");
            transport
                .send(&wire::permission_response(&pending.id, None))
                .await?;
            self.clear_permission(endpoint, pending).await?;
        }
        if front_removed {
            self.publish_status(endpoint, self.update_operation())
                .await?;
            self.publish_permission(endpoint).await?;
        }
        Ok(())
    }

    async fn clear_permission(
        &mut self,
        endpoint: &RuntimeEndpoint,
        pending: PendingPermission,
    ) -> Result<(), RuntimeError> {
        interaction(
            endpoint,
            pending.operation,
            InteractionEvent::ApprovalWithdrawn { key: pending.key },
        )
        .await
    }
}

struct PermissionContext {
    conflict: bool,
    mcp: bool,
    native: bool,
}

fn pending_permission(
    id: Value,
    operation: Option<OperationId>,
    request: &Permission,
    review: ApprovalReview,
    allowed: &PermissionOption,
) -> PendingPermission {
    let key = review.key.clone();
    PendingPermission {
        event: InteractionEvent::Approval {
            id: review.key.request_id.clone(),
            capability: capability(request.tool_call.kind.as_deref()),
            label: request.tool_call.title.clone().unwrap_or_default(),
            reason: String::new(),
            review: Some(review),
        },
        key,
        tool_id: request.tool_call.tool_call_id.clone(),
        id,
        operation,
        allowed_once: allowed.option_id.clone(),
        reject_once: single_option(request, "reject_once").map(|option| option.option_id.clone()),
    }
}

fn single_option<'a>(request: &'a Permission, kind: &str) -> Option<&'a PermissionOption> {
    let mut choices = request.options.iter().filter(|option| option.kind == kind);
    let first = choices.next()?;
    (choices.next().is_none() && reviewable(&first.name, 512)).then_some(first)
}

fn approval_review(request: &Permission, key: ApprovalKey) -> Option<ApprovalReview> {
    let tool = &request.tool_call;
    let label = tool.title.as_deref()?;
    if !reviewable(label, 1024) {
        return None;
    }
    if !matches!(
        tool.kind.as_deref(),
        Some("execute" | "edit" | "move" | "delete" | "read")
    ) {
        let mut review = e_agent_acp::permission::Acp::fallback(
            key,
            label,
            tool.kind.as_deref(),
            tool.raw_input.as_ref(),
            &tool.locations,
            &tool.content,
        )?;
        review.reason = single_option(request, "allow_once").map(|opt| opt.name.clone());
        return Some(review);
    }
    let empty = json!({});
    let input = tool.raw_input.as_ref().unwrap_or(&empty);
    let args = input.as_object()?;
    if (args.is_empty() && tool.locations.is_empty() && tool.content.is_empty())
        || args.len() > 128
        || tool.locations.len() > 128
        || tool.content.len() > 128
    {
        return None;
    }
    let mut fields = Vec::new();
    let mut push = |label: &str, value: &str| {
        fields.push(ApprovalField {
            label: label.into(),
            value: value.into(),
        })
    };
    let mut repeated_body = false;
    let action = match tool.kind.as_deref()? {
        "execute" => {
            let command = command_line(input)?.unwrap_or("Command not provided");
            let cwd = working_directory(input)?.unwrap_or("Not provided (absolute cwd missing)");
            if command.trim().is_empty() {
                return None;
            }
            push("Command line", command);
            push("Working directory", cwd);
            ApprovalAction::Command
        }
        kind @ ("edit" | "delete" | "move") => {
            let path = consistent_text(
                input,
                &["Path", "path", "file_path", "AbsolutePath", "TargetFile"],
            )?;
            let body = consistent_text(input, &["Content", "content", "newText", "FileContent"])?;
            if path.is_some_and(|p| p.trim().is_empty()) {
                return None;
            }
            let mut diff = false;
            for change in tool.content.iter().filter(|c| c["type"] == "diff") {
                let target = change["path"].as_str().filter(|p| !p.trim().is_empty())?;
                let after = change["newText"].as_str()?;
                if kind != "edit"
                    || path.is_some_and(|p| p != target)
                    || body.is_some_and(|b| b != after)
                {
                    return None;
                }
                diff = true;
            }
            repeated_body = diff && path.is_some() && body.is_some();
            let to = consistent_text(input, &["Destination", "destination", "NewPath", "newPath"])?;
            for location in &tool.locations {
                let affected = location["path"].as_str()?;
                if Some(affected) != path
                    && Some(affected) != to
                    && !tool
                        .content
                        .iter()
                        .any(|entry| entry["type"] == "diff" && entry["path"] == affected)
                {
                    return None;
                }
            }
            let complete = match kind {
                "edit" => to.is_none() && (diff || (path.is_some() && body.is_some())),
                "delete" => to.is_none() && path.is_some() && body.is_none(),
                "move" => {
                    let destination = to?;
                    body.is_none() && !destination.trim().is_empty() && destination != path?
                }
                _ => false,
            };
            if !complete {
                return None;
            }
            ApprovalAction::FileChange
        }
        "read" => {
            if let Some(path) = consistent_text(
                input,
                &["Path", "path", "file_path", "AbsolutePath", "TargetFile"],
            )? {
                if path.trim().is_empty() || tool.locations.iter().any(|l| l["path"] != path) {
                    return None;
                }
            } else if tool.locations.is_empty()
                || tool
                    .locations
                    .iter()
                    .any(|l| l["path"].as_str().is_none_or(|p| p.trim().is_empty()))
            {
                return None;
            }
            ApprovalAction::Permission
        }
        _ => ApprovalAction::Permission,
    };
    for (key, value) in args {
        push(
            &format!("Argument {key}"),
            &serde_json::to_string(value).ok()?,
        );
    }
    for location in &tool.locations {
        let path = location.get("path")?.as_str()?;
        push("Affected path", path);
        if let Some(line) = location.get("line").filter(|value| !value.is_null()) {
            push("Affected line", &line.as_u64()?.to_string());
        }
    }
    for content in &tool.content {
        match content.get("type")?.as_str()? {
            "diff" => {
                let path = content.get("path")?.as_str()?;
                push("Diff path", path);
                if let Some(old) = content.get("oldText").filter(|v| !v.is_null()) {
                    push("Before", old.as_str()?);
                }
                let after = content.get("newText")?.as_str()?;
                if repeated_body {
                    push("After", "Identical to the file content argument above");
                } else {
                    push("After", after);
                }
            }
            "content" => push("Tool context", acp::text(content.get("content")?)?),
            _ => return None,
        }
    }
    let review = ApprovalReview {
        automation: None,
        key,
        action,
        scope: ApprovalScope::Once,
        fields,
        reason: single_option(request, "allow_once").map(|option| option.name.clone()),
        policy_reason: None,
        child_task: None,
    };
    Some(review)
}

fn reviewable(text: &str, max: usize) -> bool {
    !text.trim().is_empty()
        && text.len() <= max
        && !text.chars().any(|ch| {
            (ch.is_control() && ch != '\n' && ch != '\t')
                || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn consistent_text<'a>(input: &'a Value, keys: &[&str]) -> Option<Option<&'a str>> {
    let mut value = None;
    for field in keys.iter().filter_map(|key| input.get(key)) {
        let text = field.as_str()?;
        if value.is_some_and(|v| v != text) {
            return None;
        }
        value = Some(text);
    }
    Some(value)
}

fn working_directory(input: &Value) -> Option<Option<&str>> {
    Some(
        consistent_text(
            input,
            &[
                "cwd",
                "Cwd",
                "WorkingDirectory",
                "workingDirectory",
                "working_directory",
            ],
        )?
        .filter(|cwd| std::path::Path::new(cwd).is_absolute()),
    )
}

fn command_line(input: &Value) -> Option<Option<&str>> {
    consistent_text(
        input,
        &[
            "CommandLine",
            "commandLine",
            "command_line",
            "command",
            "cmd",
        ],
    )
}

fn capability(kind: Option<&str>) -> ToolCapability {
    match kind {
        Some("execute") => ToolCapability::Command,
        Some("read") => ToolCapability::Read,
        Some("edit" | "delete" | "move") => ToolCapability::Edit,
        Some("search") => ToolCapability::Search,
        Some("fetch") => ToolCapability::View,
        _ => ToolCapability::Generic,
    }
}

fn tool_output(update: &Value) -> String {
    let raw = update.get("rawOutput");
    if let Some(text) = raw.and_then(|raw| {
        raw.as_str().or_else(|| {
            raw.get("combinedOutput")
                .or_else(|| raw.get("combined_output"))
                .and_then(Value::as_str)
        })
    }) {
        return bounded(text, 8200);
    }
    let mut output = String::new();
    for text in update
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("content").and_then(acp::text))
    {
        if output.len() >= 8200 {
            break;
        }
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(&bounded(text, 8200 - output.len()));
    }
    output
}

fn build_prompt(prompt: PromptInput, images: bool) -> Result<(Vec<Value>, String), RuntimeError> {
    if prompt.is_empty() || prompt.parts.len() > 64 {
        return Err(error(
            RuntimeErrorKind::Rejected,
            "Antigravity prompt is empty or has too many parts",
        ));
    }
    let mut display = String::new();
    let mut blocks = Vec::new();
    let mut budget = 0usize;
    for part in prompt.parts {
        match part {
            PromptPart::Text(text) => {
                if display.len().saturating_add(text.len()) > MAX_TEXT {
                    return Err(error(
                        RuntimeErrorKind::Rejected,
                        "Antigravity prompt text exceeds the adapter bound",
                    ));
                }
                display.push_str(&text);
                budget = budget.saturating_add(text.len().saturating_mul(6));
                blocks.push(json!({"type":"text","text":text}));
            }
            PromptPart::Image(image) => {
                if !images
                    || !matches!(
                        image.media_type.as_str(),
                        "image/png" | "image/jpeg" | "image/webp" | "image/bmp"
                    )
                {
                    return Err(error(
                        RuntimeErrorKind::Unsupported,
                        "The live Antigravity binding does not support this image attachment",
                    ));
                }
                budget = budget.saturating_add(image.data.len().div_ceil(3).saturating_mul(4));
                if image.data.is_empty() || budget > MAX_OUTBOUND_FRAME - 16 * 1024 {
                    return Err(error(
                        RuntimeErrorKind::Rejected,
                        "Antigravity image payload is empty or exceeds the frame bound",
                    ));
                }
                let name = bounded(image.name.as_deref().unwrap_or("image"), 256);
                if display.len() + name.len() + 10 > MAX_TEXT {
                    return Err(error(
                        RuntimeErrorKind::Rejected,
                        "Antigravity prompt display exceeds the adapter bound",
                    ));
                }
                display.push_str(&format!("[Image: {name}]"));
                blocks.push(json!({"type":"image","data":STANDARD.encode(image.data),"mimeType":image.media_type}));
            }
        }
    }
    if budget > MAX_OUTBOUND_FRAME - 16 * 1024 {
        return Err(error(
            RuntimeErrorKind::Rejected,
            "Antigravity prompt exceeds the frame bound",
        ));
    }
    Ok((blocks, display))
}

fn user_fact(text: String, source_kind: Option<String>) -> TimelineFact {
    TimelineFact::UserMessage {
        content: vec![ContentBlock::Text(text.clone())],
        text,
        source_kind,
        source: Default::default(),
    }
}

fn record(fact: TimelineFact) -> TimelineRecord {
    TimelineRecord {
        sequence: None,
        time_ms: None,
        surface: None,
        source_sequences: vec![],
        fact,
    }
}

async fn send(
    endpoint: &RuntimeEndpoint,
    operation: Option<OperationId>,
    event: AgentEvent,
) -> Result<(), RuntimeError> {
    endpoint
        .events
        .send(operation, RuntimeEventKind::Agent(event))
        .await
}

async fn timeline(
    endpoint: &RuntimeEndpoint,
    operation: Option<OperationId>,
    fact: TimelineFact,
) -> Result<(), RuntimeError> {
    send(
        endpoint,
        operation,
        AgentEvent::Timeline(TimelineEvent::Append(record(fact))),
    )
    .await
}

async fn interaction(
    endpoint: &RuntimeEndpoint,
    operation: Option<OperationId>,
    event: InteractionEvent,
) -> Result<(), RuntimeError> {
    send(endpoint, operation, AgentEvent::Interaction(event)).await
}
