pub(super) mod live;
mod progress;
use e_agent_kernel::{
    progress::Activity,
    timing::{startup_budget, StopClock},
};
use e_runtime::agent::progress::Phase;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use e_runtime::{
    agent::{
        ActivityState, AgentStatus, AttachedSession, CatalogEvent, InteractionEvent, MessageSource,
        ModelProvider, ModelSelection, SessionEvent, TimelineEvent, TimelineFact, TimelineRecord,
    },
    wait_for_deadline, AgentEvent, AgentRequest, ApprovalDecision, ApprovalKey, BackendId,
    Capabilities, CommandEnvelope, LaunchRequest, OperationId, RuntimeCommand, RuntimeEndpoint,
    RuntimeError, RuntimeErrorKind, RuntimeEventKind, RuntimeEventSender, Support,
};
use serde_json::{json, Value};
use tokio::time::{timeout, timeout_at, Instant};

use super::{
    allowed_tools, error, has_sdk_catalog, invalid,
    models::Catalog,
    request_id, route_error, tools,
    transport::{self, control, text, Transport},
    valid_id, valid_route, CONTROL_LIMIT, PROVIDER,
};

const ADMISSION_LIMIT: std::time::Duration = std::time::Duration::from_secs(25);
const MAX_TURN_TEXT: usize = 512 * 1024;
const MAX_TOOLS: usize = 128;
const MAX_BLOCKS: u64 = 512;

type Result<T> = std::result::Result<T, RuntimeError>;

pub async fn discover_models(cwd: &std::path::Path) -> Result<Vec<ModelProvider>> {
    let exe = transport::locate(super::executable(None)?)?;
    let (_stop, mut shutdown) = tokio::sync::watch::channel(false);
    let version = transport::check_version(&exe, &mut shutdown)
        .await?
        .ok_or_else(invalid)?;
    let session = request_id()?;
    let mut pipe = Transport::open(&exe, cwd, &session, None, "")?;
    let result = timeout(e_runtime::agent::MODEL_DISCOVERY_TIMEOUT, async {
        let catalog = initialize(&mut pipe, &session, "", version).await?;
        if has_sdk_catalog(version) {
            require_empty_mcp(&mut pipe, &session).await?;
        }
        let current = catalog.confirm(&mut pipe, &session, version, None).await?;
        Ok(catalog.providers(&current.model))
    })
    .await;
    pipe.close().await?;
    result.map_err(|_| {
        error(
            RuntimeErrorKind::Transport,
            "Claude Code discovery timed out",
        )
    })?
}

pub async fn usage(cwd: &std::path::Path) -> Option<Vec<e_agent_adapter::usage::Window>> {
    let exe = transport::locate(super::executable(None).ok()?).ok()?;
    let (_stop, mut shutdown) = tokio::sync::watch::channel(false);
    transport::check_version(&exe, &mut shutdown).await.ok()??;
    let session = request_id().ok()?;
    let mut pipe = Transport::open(&exe, cwd, &session, None, "").ok()?;
    let result = async {
        control(&mut pipe, &session, json!({"subtype":"initialize"})).await?;
        control(
            &mut pipe,
            &session,
            json!({"subtype":"get_usage", "skip_behaviors":true}),
        )
        .await
    }
    .await;
    pipe.close().await.ok()?;
    windows(&result.ok()?)
}

fn windows(data: &Value) -> Option<Vec<e_agent_adapter::usage::Window>> {
    let mut windows = Vec::new();
    if !data["rate_limits_available"].as_bool()? {
        return Some(windows);
    }
    for (key, w) in data["rate_limits"].as_object()? {
        let (minutes, group) = match key.as_str() {
            "five_hour" => (300, ""),
            "seven_day" => (10080, ""),
            "seven_day_opus" => (10080, "Opus"),
            "seven_day_sonnet" => (10080, "Sonnet"),
            "seven_day_oauth_apps" => (10080, "OAuth"),
            _ => continue,
        };
        if let Some(used) = w["utilization"].as_f64() {
            windows.extend(e_agent_adapter::usage::Window::new(
                group,
                minutes,
                100. - used,
                w["resets_at"].as_str().and_then(|t| t.parse().ok()),
            ));
        }
    }
    Some(windows)
}

#[test]
fn usage_distinguishes_missing_limits_from_spent_and_unused_windows() {
    let unavailable = json!({"rate_limits_available":false, "rate_limits":null});
    assert!(windows(&unavailable).unwrap().is_empty());
    let data = json!({"rate_limits_available":true, "rate_limits":{
        "five_hour":{"utilization":100}, "seven_day":{"utilization":0}, "seven_day_opus":{"utilization":null}
    }});
    let rows = windows(&data).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|w| w.minutes == 300 && w.remaining == 0));
    assert!(rows
        .iter()
        .any(|w| w.minutes == 10080 && w.remaining == 100));
}

pub(super) enum Endpoint {
    Legacy(RuntimeEndpoint),
    Dispatch(
        e_runtime::DispatchEndpoint,
        std::sync::Arc<e_agent_adapter::dispatch::Features<live::Claude>>,
    ),
}

pub(super) async fn run<T>(
    endpoint: Endpoint,
    launch: LaunchRequest,
    explicit: Option<PathBuf>,
    parent: Option<super::Parent<T>>,
) -> Result<()> {
    let budget = startup_budget(BackendId::Claude, Instant::now().into_std());
    let exe = transport::locate(explicit)?;
    let (events, mut shutdown) = match &endpoint {
        Endpoint::Legacy(ep) => (ep.events.clone(), ep.shutdown.clone()),
        Endpoint::Dispatch(ep, _) => (ep.events.clone(), ep.shutdown.clone()),
    };
    if *shutdown.borrow() {
        return Ok(());
    }
    let Some(version) = transport::check_version(&exe, &mut shutdown).await? else {
        return Ok(());
    };
    if *shutdown.borrow() {
        return Ok(());
    }
    let session = request_id()?;
    let mut pipe = Transport::open(
        &exe,
        &launch.cwd,
        &session,
        // On the SDK catalog release, --model removes the user's custom default from initialize.
        launch
            .initial_route
            .as_ref()
            .filter(|_| !has_sdk_catalog(version))
            .map(|m| m.model.as_str()),
        allowed_tools(launch.execution),
    )?;
    let outcome = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => Ok(None),
        outcome = async {
            timeout_at(budget.deadline().into(), ready(&mut pipe, &events, launch, session, version, parent))
                .await.map_err(|_| error(RuntimeErrorKind::Uncertain, "Claude Code readiness deadline exceeded; no input was sent"))?
                .map(Some)
        } => outcome,
    };
    match (outcome, endpoint) {
        (Ok(Some(state)), Endpoint::Dispatch(endpoint, table)) => {
            live::drive(pipe, endpoint, state, table).await
        }
        (Ok(Some(state)), Endpoint::Legacy(mut endpoint)) => {
            let outcome = tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => Ok(()),
                outcome = serve(&mut pipe, &mut endpoint, state) => outcome,
            };
            pipe.close().await?;
            outcome
        }
        (outcome, _) => {
            pipe.close().await?;
            outcome.map(drop)
        }
    }
}

async fn initialize(
    pipe: &mut Transport,
    session: &str,
    guidance: &str,
    version: &str,
) -> Result<Catalog> {
    let init = control(
        pipe,
        session,
        json!({"subtype":"initialize", "appendSystemPrompt":guidance}),
    )
    .await?;
    Catalog::read(&init, version)
}

async fn require_empty_mcp(pipe: &mut Transport, session: &str) -> Result<()> {
    let status = control(pipe, session, json!({"subtype":"mcp_status"})).await?;
    if status["mcpServers"] != json!([]) {
        return Err(error(
            RuntimeErrorKind::Rejected,
            "Claude Code exposed servers outside the requested profile; nothing was sent",
        ));
    }
    Ok(())
}

async fn register<T>(
    pipe: &mut Transport,
    session: &str,
    bridge: &e_agent_adapter::mcp::McpCandidate<T>,
    helper: super::StdioHelper,
) -> Result<HashSet<String>> {
    let rejected = || {
        error(
            RuntimeErrorKind::Rejected,
            "Claude Code did not confirm the isolated application tool server; nothing was sent",
        )
    };
    let status = control(pipe, session, json!({"subtype":"mcp_status"})).await?;
    let host = bridge.host_mcp();
    if status["mcpServers"]
        .as_array()
        .ok_or_else(rejected)?
        .iter()
        .any(|s| s["name"] == host.name)
    {
        return Err(rejected());
    }
    let helper = helper(&host).map_err(|_| rejected())?;
    let env: serde_json::Map<_, _> = helper
        .env
        .into_iter()
        .map(|(name, value)| (name, Value::String(value)))
        .collect();
    let descriptor =
        json!({"type":"stdio", "command":helper.command, "args":helper.args, "env":env});
    let response = control(
        pipe,
        session,
        json!({"subtype":"mcp_set_servers", "servers":{(host.name.clone()):descriptor}}),
    )
    .await?;
    if response["added"] != json!([host.name])
        || response["removed"] != json!([])
        || response["errors"] != json!({})
    {
        return Err(rejected());
    }
    let status = control(pipe, session, json!({"subtype":"mcp_status"})).await?;
    let mut matches = status["mcpServers"]
        .as_array()
        .ok_or_else(rejected)?
        .iter()
        .filter(|s| s["name"] == host.name);
    let server = matches.next().ok_or_else(rejected)?;
    if matches.next().is_some() {
        return Err(rejected());
    }
    let names = bridge.tool_names();
    let mut expected: HashSet<_> = names.iter().map(String::as_str).collect();
    let tools = server["tools"].as_array().ok_or_else(rejected)?;
    if !bridge.listed()
        || server["name"] != host.name
        || server["status"] != "connected"
        || server["scope"] != "dynamic"
        || server["serverInfo"]["name"] != host.name
        || server["serverInfo"]["version"] != env!("CARGO_PKG_VERSION")
        || server["config"]["type"] != "stdio"
        || server["config"]["command"] != descriptor["command"]
        || server["config"]["args"] != descriptor["args"]
        || !tools
            .iter()
            .all(|tool| text(tool, "name").is_some_and(|name| expected.remove(name)))
        || !expected.is_empty()
    {
        return Err(rejected());
    }
    Ok(names
        .iter()
        .map(|name| format!("mcp__{}__{name}", host.name))
        .collect())
}

async fn ready<T>(
    pipe: &mut Transport,
    events: &RuntimeEventSender,
    launch: LaunchRequest,
    session: String,
    version: &'static str,
    parent: Option<super::Parent<T>>,
) -> Result<Session> {
    let managed = parent.is_some()
        && launch.execution == e_runtime::ExecutionBoundary::Native
        && std::env::var_os("CLAUDE_CODE_DISABLE_MCP").is_none();
    let guidance = match &parent {
        Some((parent, _)) => parent.guidance(managed)?,
        None => launch.system_guidance,
    };
    let catalog = initialize(pipe, &session, &guidance.join("\n\n"), version).await?;
    if launch.execution != e_runtime::ExecutionBoundary::Native && has_sdk_catalog(version) {
        require_empty_mcp(pipe, &session).await?;
    }
    let route = if let Some(target) = launch
        .initial_route
        .as_ref()
        .filter(|_| has_sdk_catalog(version))
    {
        let initial = catalog.confirm(pipe, &session, version, None).await?;
        catalog
            .select(pipe, &session, version, &initial, target)
            .await?
    } else {
        catalog
            .confirm(pipe, &session, version, launch.initial_route.as_ref())
            .await?
    };
    let mut application = HashSet::new();
    if let Some((parent, descriptor)) = parent {
        let bridge = if managed {
            let bridge = parent.candidate().await?;
            application = register(pipe, &session, &bridge, descriptor).await?;
            Some(bridge)
        } else {
            None
        };
        parent.confirm(bridge)?;
    }
    let state = Session {
        events: events.clone(),
        route,
        catalog,
        stream: Stream {
            allowed: allowed_tools(launch.execution),
            application,
            cwd: launch.cwd,
            session,
            version,
            turn: 0,
            active: None,
            approvals: HashSet::new(),
        },
    };
    state
        .emit(
            None,
            AgentEvent::Session(SessionEvent::Attached(AttachedSession {
                protocol_version: None,
                max_frame_bytes: None,
                id: state.session.clone(),
                status: AgentStatus::Idle,
                provider: Some(PROVIDER.into()),
                model: Some(state.route.model.clone()),
                mode: None,
                title: None,
                workspace: Some(state.cwd.to_string_lossy().into_owned()),
            })),
        )
        .await?;
    state.catalog(None).await?;
    let available = || Support::Available {
        constraints: Vec::new(),
    };
    state
        .events
        .send(
            None,
            RuntimeEventKind::Ready(Capabilities {
                execution: launch.execution,
                handoff: available(),
                host_tools: if managed {
                    available()
                } else {
                    Support::Unsupported
                },
                approvals: if launch.execution == e_runtime::ExecutionBoundary::Native {
                    available()
                } else {
                    Support::Unsupported
                },
                prompt_admission: available(),
                prompt_settlement: available(),
                ..Capabilities::default()
            }),
        )
        .await?;
    Ok(state)
}

async fn serve(
    pipe: &mut Transport,
    endpoint: &mut RuntimeEndpoint,
    mut state: Session,
) -> Result<()> {
    loop {
        let deadline = state
            .active
            .as_ref()
            .and_then(Active::deadline)
            .map(Instant::into_std);
        tokio::select! {
            _ = wait_for_deadline(deadline) => return Err(error(RuntimeErrorKind::Uncertain,
                "Claude Code did not confirm prompt admission, interruption or settlement; native work was not retried")),
            _ = wait_for_deadline(state.active.as_ref().and_then(Active::refresh_due)) => {},
            frame = pipe.recv() => state.receive(pipe, frame?).await?,
            command = endpoint.commands.recv() => match command {
                Some(command) => state.command(pipe, command).await?,
                None => return Ok(()),
            },
        }
        if let Some(active) = &mut state.stream.active {
            active.publish_progress(&state.events).await?;
        }
        state.settle().await?;
    }
}

struct Session {
    stream: Stream,
    events: RuntimeEventSender,
    route: ModelSelection,
    catalog: Catalog,
}

struct Stream {
    allowed: &'static str,
    application: HashSet<String>,
    cwd: PathBuf,
    session: String,
    version: &'static str,
    turn: u64,
    active: Option<Active>,
    // Native approval IDs cannot be reused anywhere in this binding.
    approvals: HashSet<String>,
}

impl std::ops::Deref for Session {
    type Target = Stream;
    fn deref(&self) -> &Stream {
        &self.stream
    }
}
impl std::ops::DerefMut for Session {
    fn deref_mut(&mut self) -> &mut Stream {
        &mut self.stream
    }
}

struct Active {
    op: OperationId,
    turn: u64,
    input_id: String,
    input: String,
    admission: Instant,
    activity: Activity,
    initialized: bool,
    admitted: bool,
    lifecycle_due: Option<Instant>,
    lifecycle: Option<LifecycleEnd>,
    interrupted: Option<Interrupt>,
    terminal: Option<End>,
    native_error: bool,
    auth_error: bool,
    rate_limited: bool,
    message: Option<Message>,
    step_base: u64,
    display_bytes: usize,
    received_bytes: usize,
    tools: HashMap<String, Tool>,
    reviews: std::collections::VecDeque<Pending>,
}

struct Message {
    id: String,
    next_final: u64,
    streamed: HashMap<u64, usize>,
    stopped: bool,
}
struct Tool {
    name: String,
    authorization: ToolAuthorization,
    reviewed: bool,
    finished: bool,
}
enum ToolAuthorization {
    Available(tools::ToolInput),
    AwaitingNonExecution(Instant),
}
struct Pending {
    event: InteractionEvent,
    id: String,
    tool_id: String,
    request: Value,
}
struct Interrupt {
    id: String,
    acknowledged: bool,
    deadline: Instant,
}

#[derive(Clone, Copy)]
enum End {
    Complete,
    Error,
    Aborted,
}

#[derive(Clone, Copy)]
enum LifecycleEnd {
    Complete,
    Cancelled,
}

impl LifecycleEnd {
    fn agrees(self, result: End) -> bool {
        matches!(
            (self, result),
            (Self::Complete, End::Complete) | (Self::Cancelled, End::Aborted) | (_, End::Error)
        )
    }
}

impl Active {
    fn new(op: OperationId, turn: u64, input_id: String, input: String) -> Self {
        let now = Instant::now();
        Self {
            op,
            turn,
            input_id,
            input,
            admission: now + ADMISSION_LIMIT,
            activity: Activity::new(now.into_std()),
            initialized: false,
            admitted: false,
            lifecycle_due: None,
            lifecycle: None,
            interrupted: None,
            terminal: None,
            native_error: false,
            auth_error: false,
            rate_limited: false,
            message: None,
            step_base: 0,
            display_bytes: 0,
            received_bytes: 0,
            tools: HashMap::new(),
            reviews: Default::default(),
        }
    }

    fn deadline(&self) -> Option<Instant> {
        self.interrupted
            .as_ref()
            .map(|i| i.deadline)
            .into_iter()
            .chain((!self.admitted).then_some(self.admission))
            .chain(self.lifecycle_due)
            .chain(
                self.tools
                    .values()
                    .filter_map(|tool| match tool.authorization {
                        ToolAuthorization::AwaitingNonExecution(deadline) if !tool.finished => {
                            Some(deadline)
                        }
                        _ => None,
                    }),
            )
            .min()
    }

    fn message(&mut self, id: &str) -> Result<&mut Message> {
        if !valid_id(id) {
            return Err(invalid());
        }
        if self.message.as_ref().is_none_or(|m| m.id != id) {
            if self.message.as_ref().is_some_and(|m| !m.stopped) {
                return Err(invalid());
            }
            self.step_base = self.step_base.checked_add(MAX_BLOCKS).ok_or_else(invalid)?;
            self.message = Some(Message {
                id: id.into(),
                next_final: 0,
                streamed: HashMap::new(),
                stopped: false,
            });
        }
        Ok(self.message.as_mut().expect("message initialized"))
    }

    fn count_text(&mut self, text: &str, replaced: usize) -> Result<()> {
        self.received_bytes = self.received_bytes.saturating_add(text.len());
        self.display_bytes = (self.display_bytes - replaced).saturating_add(text.len());
        if self.display_bytes > MAX_TURN_TEXT || self.received_bytes > 2 * MAX_TURN_TEXT {
            return Err(error(
                RuntimeErrorKind::Uncertain,
                "Claude Code turn output exceeded the display bound; native work was not retried",
            ));
        }
        Ok(())
    }
}

impl Session {
    async fn emit(&self, op: Option<OperationId>, event: AgentEvent) -> Result<()> {
        self.events.send(op, RuntimeEventKind::Agent(event)).await
    }

    async fn status(&self, status: AgentStatus) -> Result<()> {
        self.emit(None, AgentEvent::Session(SessionEvent::Status(status)))
            .await
    }

    async fn catalog(&self, op: Option<OperationId>) -> Result<()> {
        self.emit(
            op,
            AgentEvent::Catalog(CatalogEvent::Models {
                providers: self.catalog.providers(&self.route.model),
                current: Some(self.route.clone()),
            }),
        )
        .await
    }

    async fn reject(&self, operation: OperationId, err: RuntimeError) -> Result<()> {
        self.events
            .send(Some(operation), RuntimeEventKind::Error(err))
            .await
    }

    async fn command(&mut self, pipe: &mut Transport, frame: CommandEnvelope) -> Result<()> {
        let op = frame.operation;
        match frame.command {
            RuntimeCommand::Agent(AgentRequest::Input { prompt }) if self.active.is_none() => {
                let Some(input) = prompt.plain_text().filter(|s| super::ordinary_text(s)) else {
                    return self.reject(op, error(RuntimeErrorKind::Rejected, "Claude Code only accepts ordinary text, not native slash commands")).await;
                };
                self.turn = self.turn.checked_add(1).ok_or_else(invalid)?;
                let id = request_id()?;
                self.emit(Some(op), AgentEvent::Interaction(InteractionEvent::PromptDispatched {
                    record_id: None, request_id: id.clone(), session_id: self.session.clone(),
                })).await?;
                self.status(AgentStatus::Running).await?;
                timeline(&self.events, op, TimelineFact::RunStarted).await?;
                timeline(&self.events, op, TimelineFact::TurnStart).await?;
                pipe.send(&json!({"type":"user", "uuid":id, "session_id":self.session,
                    "parent_tool_use_id":null, "message":{"role":"user","content":input}})).await?;
                self.active = Some(Active::new(op, self.turn, id, input.into()));
                Ok(())
            }
            RuntimeCommand::Agent(AgentRequest::Interrupt) => {
                let Some(active) = self.active.as_mut().filter(|active| active.interrupted.is_none() && active.terminal.is_none()) else {
                    return self.reject(op, error(RuntimeErrorKind::Rejected, "Claude Code has no interruptible owned turn")).await;
                };
                let id = request_id()?;
                active.interrupted = Some(Interrupt { id: id.clone(), acknowledged: false, deadline: StopClock::start(BackendId::Claude, Instant::now().into_std()).deadline().into() });
                pipe.send(&json!({"type":"control_request", "request_id":id, "request":{"subtype":"interrupt"}})).await?;
                self.withdraw().await
            }
            RuntimeCommand::Agent(AgentRequest::DecideApproval { key, decision }) => {
                let pending = self.stream.active.as_mut().filter(|a| a.interrupted.is_none() && a.terminal.is_none())
                    .filter(|_| key.binding == self.events.binding())
                    .filter(|a| a.reviews.front().is_some_and(|p| p.id == key.request_id))
                    .and_then(|a| a.reviews.pop_front());
                let Some(pending) = pending else {
                    return self.reject(op, error(RuntimeErrorKind::Rejected, "Claude Code approval is no longer pending")).await;
                };
                let allowed = decision == ApprovalDecision::Approve;
                decision_reply(pipe, &pending.id, allowed.then(|| pending.request["input"].clone())).await?;
                self.emit(None, AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key })).await?;
                self.publish_front().await
            }
            RuntimeCommand::Agent(AgentRequest::ModelGet | AgentRequest::Ping) if self.active.is_none() => self.catalog(Some(op)).await,
            RuntimeCommand::Agent(AgentRequest::ModelSet { provider, model, reasoning_effort }) if self.active.is_none() => {
                let requested = ModelSelection { provider, model, reasoning_effort };
                if !valid_route(&requested) || !self.catalog.accepts(&requested) {
                    return self.reject(op, route_error()).await;
                }
                // Do not reuse the old route after an ambiguous mutation.
                self.route = self.catalog.select(pipe, &self.session, self.version, &self.route, &requested).await?;
                self.catalog(Some(op)).await
            }
            _ => self.reject(op, error(RuntimeErrorKind::Unsupported,
                "Unsupported Claude Code operation; use ordinary shared text, one-time tool reviews or interrupt")).await,
        }
    }

    async fn receive(&mut self, pipe: &mut Transport, frame: Value) -> Result<()> {
        let kind = text(&frame, "type").ok_or_else(invalid)?;
        match kind {
            "control_request" => return self.review(pipe, frame).await,
            "control_cancel_request" => {
                self.remove_reviews(|p| text(&frame, "request_id") == Some(&p.id))
                    .await?;
                return Ok(());
            }
            "control_response" => {
                let response = frame.get("response").ok_or_else(invalid)?;
                let id = text(response, "request_id").ok_or_else(invalid)?;
                if let Some(interrupt) = self
                    .active
                    .as_mut()
                    .and_then(|a| a.interrupted.as_mut())
                    .filter(|i| i.id == id)
                {
                    if interrupt.acknowledged || text(response, "subtype") != Some("success") {
                        return Err(invalid());
                    }
                    interrupt.acknowledged = true;
                } else if !self.approvals.contains(id) {
                    return Err(invalid());
                }
                return Ok(());
            }
            "keep_alive" => return Ok(()),
            _ => {}
        }
        let workspace = reported_workspace(&frame).await;
        let mut effects = Vec::new();
        self.stream.reduce_native(
            &frame,
            workspace.as_deref(),
            &self.route.model,
            &mut effects,
        )?;
        let op = self.active.as_ref().map(|a| a.op);
        for effect in effects {
            if let Some(id) = effect.closed_tool {
                self.remove_reviews(|p| p.tool_id == id).await?;
            }
            self.emit(op, effect.event).await?;
        }
        Ok(())
    }
}

impl Stream {
    fn reduce_native(
        &mut self,
        frame: &Value,
        workspace: Option<&std::path::Path>,
        model: &str,
        effects: &mut Vec<NativeEffect>,
    ) -> Result<()> {
        let kind = text(frame, "type").ok_or_else(invalid)?;
        if text(frame, "session_id") != Some(&self.session) {
            return Err(invalid());
        }
        if kind == "system" {
            return self.system(frame, workspace, model);
        }
        if kind == "command_lifecycle" && has_sdk_catalog(self.version) {
            let active = self
                .active
                .as_mut()
                .filter(|turn| text(frame, "command_uuid") == Some(&turn.input_id))
                .ok_or_else(invalid)?;
            let lifecycle = match text(frame, "state") {
                Some("queued" | "started")
                    if !active.admitted
                        && active.lifecycle.is_none()
                        && active.terminal.is_none() =>
                {
                    return Ok(())
                }
                Some("completed") => LifecycleEnd::Complete,
                Some("cancelled") => LifecycleEnd::Cancelled,
                _ => return Err(invalid()),
            };
            if active.lifecycle.is_some()
                || active.terminal.is_some_and(|end| !lifecycle.agrees(end))
            {
                return Err(invalid());
            }
            active.lifecycle = Some(lifecycle);
            active.lifecycle_due = active
                .terminal
                .is_none()
                .then(|| Instant::now() + CONTROL_LIMIT);
            return Ok(());
        }
        let active = self
            .active
            .as_mut()
            .filter(|a| a.initialized && a.terminal.is_none())
            .ok_or_else(invalid)?;
        if !frame["parent_tool_use_id"].is_null() {
            let parent = text(frame, "parent_tool_use_id").ok_or_else(invalid)?;
            if self.allowed != "default"
                || !active
                    .tools
                    .get(parent)
                    .is_some_and(|t| matches!(t.name.as_str(), "Agent" | "Task") && !t.finished)
            {
                return Err(invalid());
            }
            match kind {
                "stream_event" | "tool_progress" => return Ok(()),
                "user" if !frame["message"]["content"].is_array() || frame["isReplay"] == true => {
                    return Ok(())
                }
                "assistant" | "user" => (),
                _ => return Err(invalid()),
            }
        }
        match kind {
            "tool_progress" | "tool_use_summary" if self.allowed == "default" => Ok(()),
            "rate_limit_event" => match text(&frame["rate_limit_info"], "status") {
                Some("allowed" | "allowed_warning" | "rejected") => Ok(()),
                _ => Err(invalid()),
            },
            "user" if frame.get("isReplay").and_then(Value::as_bool) == Some(true) => {
                if text(frame, "uuid") != Some(&active.input_id)
                    || active.admitted
                    || text(&frame["message"], "role") != Some("user")
                    || text(&frame["message"], "content") != Some(&active.input)
                {
                    return Err(invalid());
                }
                active.admitted = true;
                effects.push(NativeEffect::event(timeline_event(
                    TimelineFact::UserMessage {
                        text: active.input.clone(),
                        source_kind: Some("user".into()),
                        content: Vec::new(),
                        source: MessageSource::default(),
                    },
                )));
                effects.push(NativeEffect::event(AgentEvent::Interaction(
                    InteractionEvent::PromptAdmission {
                        request_id: active.input_id.clone(),
                        session_id: self.session.clone(),
                        expects_run: true,
                    },
                )));
                Ok(())
            }
            "user" => self.tool_results(frame, effects),
            "stream_event" => stream(effects, active, &frame["event"]),
            "assistant" => assistant(
                effects,
                active,
                frame,
                self.allowed,
                &self.application,
                &self.cwd,
            ),
            "result" => {
                if has_sdk_catalog(self.version)
                    && frame
                        .get("user_message_uuid")
                        .is_some_and(|id| id != &active.input_id)
                {
                    return Err(invalid());
                }
                let end = match (
                    text(frame, "subtype"),
                    frame["is_error"].as_bool(),
                    text(frame, "terminal_reason"),
                ) {
                    (Some("success"), Some(false), Some("completed")) => End::Complete,
                    (
                        Some("success" | "error_during_execution"),
                        Some(_),
                        Some("aborted_streaming" | "aborted_tools"),
                    ) if active.interrupted.is_some() => End::Aborted,
                    (
                        Some(
                            "success"
                            | "error_during_execution"
                            | "error_max_turns"
                            | "error_max_budget_usd",
                        ),
                        Some(true),
                        _,
                    ) => End::Error,
                    _ => return Err(invalid()),
                };
                active.auth_error |= matches!(frame["api_error_status"].as_u64(), Some(401 | 403));
                active.rate_limited |= frame["api_error_status"].as_u64() == Some(429);
                active.terminal = Some(end);
                if has_sdk_catalog(self.version) {
                    if active
                        .lifecycle
                        .is_some_and(|lifecycle| !lifecycle.agrees(end))
                    {
                        return Err(invalid());
                    }
                    active.lifecycle_due = active
                        .lifecycle
                        .is_none()
                        .then(|| Instant::now() + CONTROL_LIMIT);
                }
                Ok(())
            }
            _ => Err(invalid()),
        }
    }

    fn system(
        &mut self,
        frame: &Value,
        workspace: Option<&std::path::Path>,
        model: &str,
    ) -> Result<()> {
        match text(frame, "subtype") {
            Some("init") => {
                let active = self
                    .active
                    .as_mut()
                    .filter(|a| !a.initialized)
                    .ok_or_else(invalid)?;
                let tools = frame["tools"].as_array().ok_or_else(invalid)?;
                if text(frame, "model") != Some(model)
                    || text(frame, "claude_code_version") != Some(self.version)
                    || workspace != Some(self.cwd.as_path())
                {
                    return Err(invalid());
                }
                let servers = frame["mcp_servers"].as_array().ok_or_else(invalid)?;
                let native = self.allowed == "default";
                if !tools.iter().all(|tool| {
                    tool.as_str().is_some_and(|name| {
                        native || self.allowed.split(',').any(|allowed| name == allowed)
                    })
                }) || (!native && !servers.is_empty())
                    || (!self.application.is_empty()
                        && !servers
                            .iter()
                            .any(|s| s["name"] == "e-agent" && s["status"] == "connected"))
                {
                    return Err(error(
                        RuntimeErrorKind::Transport,
                        "Claude Code exposed tools outside the requested profile; native work was not retried",
                    ));
                }
                active.initialized = true;
            }
            Some(
                "status"
                | "compact_boundary"
                | "task_started"
                | "task_progress"
                | "task_notification"
                | "files_persisted"
                | "local_command_output"
                | "ui_invalidate",
            ) => {}
            Some("api_retry") => {
                if let Some(active) = self
                    .active
                    .as_mut()
                    .filter(|a| a.initialized && a.terminal.is_none())
                {
                    active
                        .activity
                        .observe(Instant::now().into_std(), Some(Phase::Retrying));
                }
            }
            Some("thinking_tokens")
                if frame.get("parent_tool_use_id").is_none_or(Value::is_null) =>
            {
                let active = self
                    .active
                    .as_mut()
                    .filter(|a| a.initialized && a.terminal.is_none())
                    .ok_or_else(invalid)?;
                if frame["tokens"].as_u64().is_some_and(|n| n > 0) {
                    active
                        .activity
                        .observe(Instant::now().into_std(), Some(Phase::Thinking));
                }
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }

    fn tool_results(&mut self, frame: &Value, effects: &mut Vec<NativeEffect>) -> Result<()> {
        let blocks = frame["message"]["content"].as_array().ok_or_else(invalid)?;
        for block in blocks {
            if text(block, "type") != Some("tool_result") {
                continue;
            }
            let active = self.active.as_mut().ok_or_else(invalid)?;
            let id = text(block, "tool_use_id").ok_or_else(invalid)?;
            let tool = active
                .tools
                .get_mut(id)
                .filter(|tool| !tool.finished)
                .ok_or_else(invalid)?;
            active
                .activity
                .observe(Instant::now().into_std(), Some(Phase::Waiting));
            if matches!(
                tool.authorization,
                ToolAuthorization::AwaitingNonExecution(_)
            ) {
                let unavailable = match (self.version, frame.get("tool_result_meta")) {
                    ("2.1.330", None) => {
                        let name = &tool.name;
                        block["content"] == format!("<tool_use_error>Error: No such tool available: {name}. {name} is disabled for this session, in subagents as well as here.</tool_use_error>")
                    }
                    (_, Some(Value::Array(entries))) => {
                        let mut metadata =
                            entries.iter().filter(|meta| text(meta, "id") == Some(id));
                        metadata.next().and_then(|meta| text(meta, "call_ended"))
                            == Some("target_unavailable")
                            && metadata.next().is_none()
                    }
                    _ => false,
                };
                if block["is_error"] != true || !unavailable {
                    return Err(invalid());
                }
                tool.finished = true;
                continue;
            }
            tool.finished = true;
            let state = match block.get("is_error").map(Value::as_bool) {
                Some(Some(true)) => ActivityState::Failure,
                None | Some(Some(false)) => ActivityState::Success,
                _ => return Err(invalid()),
            };
            effects.push(NativeEffect {
                event: timeline_event(tool_result(id, state)),
                closed_tool: Some(id.into()),
            });
        }
        Ok(())
    }

    fn prepare_review(
        &mut self,
        frame: &Value,
        binding: e_runtime::Binding,
        stopping: bool,
    ) -> std::result::Result<Pending, &'static str> {
        let id = text(frame, "request_id").ok_or("Claude Code did not identify the request")?;
        let request = &frame["request"];
        let pending = self
            .active
            .as_mut()
            .filter(|a| {
                !stopping
                    && frame.get("session_id").is_none_or(|id| id == &self.session)
                    && self.allowed == "default"
                    && a.admitted
                    && a.interrupted.is_none()
                    && a.terminal.is_none()
                    && a.reviews.len() < 32
            })
            .ok_or("Claude Code requested an interaction outside the active turn")
            .and_then(|active| {
                let tool_id = text(request, "tool_use_id")
                    .ok_or("Claude Code requested an unsupported interaction")?;
                let tool = active
                    .tools
                    .get_mut(tool_id)
                    .filter(|tool| !tool.finished && !tool.reviewed)
                    .ok_or(
                        "Claude Code requested an unknown, expired or already reviewed tool call",
                    )?;
                let ToolAuthorization::Available(expected) = &tool.authorization else {
                    return Err("Claude Code requested a disabled tool");
                };
                if text(request, "subtype") != Some("can_use_tool")
                    || text(request, "tool_name") != Some(&tool.name)
                {
                    return Err("Claude Code requested a different tool or interaction type");
                }
                if tool.name == "AskUserQuestion" {
                    return Err("Claude Code requested a user answer, not tool permission");
                }
                expected.verify(&self.cwd, &tool.name, &request["input"])?;
                Ok((tool_id, tool))
            });
        let (tool_id, owned_tool) = pending?;
        let key = ApprovalKey {
            binding,
            request_id: id.into(),
        };
        let tool = owned_tool.name.as_str();
        let review = tools::review(key, request, tool)?;
        owned_tool.reviewed = true;
        let application = self.application.contains(tool);
        let capability = if !matches!(tool, "Write" | "Edit") {
            e_runtime::agent::ToolCapability::Generic
        } else if tool == "Edit" {
            e_runtime::agent::ToolCapability::Edit
        } else {
            e_runtime::agent::ToolCapability::Create
        };
        let label = format!("Claude Code: {tool}");
        Ok(Pending {
            id: id.into(),
            tool_id: tool_id.into(),
            request: request.clone(),
            event: InteractionEvent::Approval {
                id: id.into(),
                capability,
                label,
                reason: if application {
                    "One-time application tool permission"
                } else {
                    "One-time native tool permission"
                }
                .into(),
                review: Some(review),
            },
        })
    }
}

impl Session {
    async fn review(&mut self, pipe: &mut Transport, frame: Value) -> Result<()> {
        let id = text(&frame, "request_id")
            .filter(|id| valid_id(id))
            .ok_or_else(invalid)?;
        if self.approvals.len() >= 4096 || !self.approvals.insert(id.into()) {
            return Err(invalid());
        }
        let pending = match self
            .stream
            .prepare_review(&frame, self.events.binding(), false)
        {
            Ok(pending) => pending,
            Err(reason) => {
                decision_reply(pipe, id, None).await?;
                if let Some(active) = self.active.as_ref().filter(|a| a.interrupted.is_none()) {
                    self.emit(
                        Some(active.op),
                        AgentEvent::Interaction(e_agent_adapter::permission::review_declined(
                            reason,
                        )),
                    )
                    .await?;
                }
                return Ok(());
            }
        };
        let active = self.active.as_mut().expect("active review turn");
        active.reviews.push_back(pending);
        if active.reviews.len() == 1 {
            self.publish_front().await?;
        }
        Ok(())
    }

    async fn publish_front(&self) -> Result<()> {
        if let Some(active) = &self.active {
            if let Some(pending) = active.reviews.front() {
                self.emit(
                    Some(active.op),
                    AgentEvent::Interaction(pending.event.clone()),
                )
                .await?;
            }
        }
        Ok(())
    }

    async fn withdraw(&mut self) -> Result<()> {
        self.remove_reviews(|_| true).await
    }

    async fn remove_reviews(&mut self, matches: impl Fn(&Pending) -> bool) -> Result<()> {
        let Some(active) = self.active.as_mut() else {
            return Ok(());
        };
        let visible = active
            .reviews
            .front()
            .filter(|p| matches(p))
            .map(|p| p.id.clone());
        active.reviews.retain(|p| !matches(p));
        if let Some(request_id) = visible {
            let key = ApprovalKey {
                binding: self.events.binding(),
                request_id,
            };
            self.emit(
                None,
                AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key }),
            )
            .await?;
            self.publish_front().await?;
        }
        Ok(())
    }

    async fn settle(&mut self) -> Result<()> {
        let Some(active) = self.active.as_ref() else {
            return Ok(());
        };
        let Some(end) = active.terminal else {
            return Ok(());
        };
        if active.interrupted.as_ref().is_some_and(|i| !i.acknowledged) {
            return Ok(());
        }
        if active.lifecycle_due.is_some() {
            return Ok(());
        }
        let auth = active.auth_error;
        if !active.admitted || active.tools.values().any(|tool| !tool.finished) {
            return Err(if auth {
                auth_error()
            } else {
                error(
                    RuntimeErrorKind::Uncertain,
                    "Claude Code returned without confirming native input or outstanding tool settlement; native work was not retried",
                )
            });
        }
        self.withdraw().await?;
        let active = self.active.take().expect("owned terminal result");
        let failed = matches!(end, End::Error) || active.native_error;
        timeline(
            &self.events,
            active.op,
            TimelineFact::TurnEnd {
                reason: Some(
                    match end {
                        End::Aborted => "cancelled",
                        _ if failed => "error",
                        _ => "end_turn",
                    }
                    .into(),
                ),
                error_message: (!auth && failed).then(|| {
                    if active.rate_limited {
                        "Claude Code reported a rate limit; check your usage before sending again"
                            .into()
                    } else {
                        "Claude Code reported a model or execution error".into()
                    }
                }),
                error_code: None,
            },
        )
        .await?;
        timeline(&self.events, active.op, TimelineFact::RunFinished).await?;
        self.emit(
            Some(active.op),
            AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                request_id: active.input_id,
                session_id: self.session.clone(),
                confirmed: true,
            }),
        )
        .await?;
        if auth {
            return Err(auth_error());
        }
        self.status(AgentStatus::Idle).await
    }
}

fn auth_error() -> RuntimeError {
    error(
        RuntimeErrorKind::Rejected,
        "Claude Code authentication failed; sign in using the native CLI or configure authorized gateway authentication in the service environment, then restart e-server if it changed",
    )
}

async fn decision_reply(pipe: &mut Transport, id: &str, input: Option<Value>) -> Result<()> {
    pipe.send(&decision_frame(id, input)).await
}

fn decision_frame(id: &str, input: Option<Value>) -> Value {
    let response = match input {
        Some(input) => json!({"behavior":"allow", "updatedInput":input}),
        None => {
            json!({"behavior":"deny", "message":"A one-time permission was not granted."})
        }
    };
    json!({"type":"control_response", "response":{"subtype":"success","request_id":id,"response":response}})
}

struct NativeEffect {
    event: AgentEvent,
    closed_tool: Option<String>,
}

impl NativeEffect {
    fn event(event: AgentEvent) -> Self {
        Self {
            event,
            closed_tool: None,
        }
    }
}

async fn reported_workspace(frame: &Value) -> Option<PathBuf> {
    if text(frame, "type") == Some("system") && text(frame, "subtype") == Some("init") {
        tokio::fs::canonicalize(text(frame, "cwd")?).await.ok()
    } else {
        None
    }
}

fn stream(effects: &mut Vec<NativeEffect>, active: &mut Active, event: &Value) -> Result<()> {
    match text(event, "type") {
        Some("message_start") => {
            active.message(text(&event["message"], "id").ok_or_else(invalid)?)?;
            active
                .activity
                .observe(Instant::now().into_std(), Some(Phase::Waiting));
        }
        Some("message_stop") => {
            active.message.as_mut().ok_or_else(invalid)?.stopped = true;
        }
        Some("content_block_delta") if text(&event["delta"], "type") == Some("text_delta") => {
            if active.interrupted.is_some() {
                return Ok(());
            }
            let index = event["index"]
                .as_u64()
                .filter(|i| *i < MAX_BLOCKS)
                .ok_or_else(invalid)?;
            let message = active
                .message
                .as_mut()
                .filter(|m| !m.stopped)
                .ok_or_else(invalid)?;
            if index < message.next_final {
                return Err(invalid());
            }
            let value = text(&event["delta"], "text").ok_or_else(invalid)?;
            *message.streamed.entry(index).or_default() += value.len();
            active.count_text(value, 0)?;
            active.activity.observe(Instant::now().into_std(), None);
            effects.push(NativeEffect::event(timeline_event(
                TimelineFact::AssistantChunk {
                    text: value.into(),
                    reasoning: String::new(),
                    turn: Some(active.turn),
                    step: Some(active.step_base + index),
                    usage: None,
                },
            )));
        }
        Some("content_block_start" | "content_block_delta") => {
            if active.message.as_ref().is_some_and(|m| !m.stopped) {
                match (
                    text(&event["content_block"], "type"),
                    text(&event["delta"], "type"),
                ) {
                    (Some("thinking"), _) | (_, Some("thinking_delta")) => active
                        .activity
                        .observe(Instant::now().into_std(), Some(Phase::Thinking)),
                    (Some("tool_use"), _) | (_, Some("input_json_delta")) => active
                        .activity
                        .observe(Instant::now().into_std(), Some(Phase::PreparingTool)),
                    _ => {}
                }
            }
        }
        Some("content_block_stop" | "message_delta" | "ping") => {}
        _ => return Err(invalid()),
    }
    Ok(())
}

fn assistant(
    effects: &mut Vec<NativeEffect>,
    active: &mut Active,
    frame: &Value,
    allowed: &str,
    application: &HashSet<String>,
    cwd: &std::path::Path,
) -> Result<()> {
    if let Some(err) = text(frame, "error") {
        active.auth_error |= err == "authentication_failed";
        active.rate_limited |= err == "rate_limit";
        active.native_error = true;
        return Ok(());
    }
    let message = &frame["message"];
    let mid = text(message, "id").ok_or_else(invalid)?;
    let content = message["content"].as_array().ok_or_else(invalid)?;
    for block in content {
        if !frame["parent_tool_use_id"].is_null() && text(block, "type") != Some("tool_use") {
            continue;
        }
        let message = active.message(mid)?;
        let index = message.next_final;
        if index >= MAX_BLOCKS {
            return Err(invalid());
        }
        message.next_final += 1;
        let streamed = message.streamed.remove(&index).unwrap_or_default();
        match text(block, "type") {
            Some("text")
                if active.interrupted.is_none() && frame["aborted"].as_bool() != Some(true) =>
            {
                let value = text(block, "text").ok_or_else(invalid)?;
                active.count_text(value, streamed)?;
                effects.push(NativeEffect::event(timeline_event(
                    TimelineFact::AssistantMessage {
                        saved_sequence: None,
                        text: value.into(),
                        reasoning: String::new(),
                        content: Vec::new(),
                        turn: Some(active.turn),
                        step: Some(active.step_base + index),
                        usage: None,
                    },
                )));
            }
            Some("tool_use") => {
                let id = text(block, "id")
                    .filter(|id| valid_id(id))
                    .ok_or_else(invalid)?;
                let name = text(block, "name")
                    .filter(|name| valid_id(name))
                    .ok_or_else(invalid)?;
                let input = block
                    .get("input")
                    .filter(|v| v.is_object())
                    .ok_or_else(invalid)?;
                // A model can request a disabled tool. Only the CLI can attest it never ran.
                let available = allowed == "default"
                    || allowed.split(',').any(|tool| tool == name)
                    || application.contains(name);
                let authorization = if available {
                    ToolAuthorization::Available(
                        tools::ToolInput::capture(cwd, name, input).ok_or_else(invalid)?,
                    )
                } else {
                    ToolAuthorization::AwaitingNonExecution(Instant::now() + CONTROL_LIMIT)
                };
                if active.tools.len() >= MAX_TOOLS
                    || active
                        .tools
                        .insert(
                            id.into(),
                            Tool {
                                name: name.into(),
                                authorization,
                                reviewed: false,
                                finished: false,
                            },
                        )
                        .is_some()
                {
                    return Err(invalid());
                }
                if available {
                    let activity = tools::activity(id.into(), name, input).ok_or_else(invalid)?;
                    effects.push(NativeEffect::event(timeline_event(TimelineFact::ToolCall(
                        activity,
                    ))));
                }
            }
            Some("text" | "thinking" | "redacted_thinking") => {}
            _ => return Err(invalid()),
        }
    }
    Ok(())
}

fn tool_result(id: &str, state: ActivityState) -> TimelineFact {
    e_runtime::tool_observation::ToolResult::default().project(id.into(), state, false)
}

async fn timeline(events: &RuntimeEventSender, op: OperationId, fact: TimelineFact) -> Result<()> {
    events
        .send(Some(op), RuntimeEventKind::Agent(timeline_event(fact)))
        .await
}

fn timeline_event(fact: TimelineFact) -> AgentEvent {
    AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
        sequence: None,
        time_ms: None,
        surface: None,
        source_sequences: Vec::new(),
        fact,
    }))
}
