pub(super) mod live;
mod progress;
use e_agent_kernel::{progress::Activity, timing::startup_budget};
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
    wait_for_deadline, AgentEvent, ApprovalDecision, ApprovalKey, BackendId, Capabilities,
    LaunchRequest, OperationId, ParentContinuity, RuntimeError, RuntimeErrorKind, RuntimeEventKind,
    RuntimeEventSender, Support,
};
use serde_json::{json, Value};
use tokio::time::{timeout, timeout_at, Instant};

use super::{
    allowed_tools, continuation, error, has_sdk_catalog, invalid,
    models::Catalog,
    request_id, route_error, tools,
    transport::{self, control, text, Transport},
    valid_id, valid_route, CONTROL_LIMIT, PROVIDER,
};

const ADMISSION_LIMIT: std::time::Duration = CONTROL_LIMIT;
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
    let mut pipe = Transport::open(&exe, cwd, transport::Target::Ephemeral(&session), None, "")?;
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
    let mut pipe =
        Transport::open(&exe, cwd, transport::Target::Ephemeral(&session), None, "").ok()?;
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

pub(super) async fn run<T>(
    endpoint: e_runtime::DispatchEndpoint,
    table: std::sync::Arc<e_agent_adapter::dispatch::Features<live::Claude>>,
    launch: LaunchRequest,
    explicit: Option<PathBuf>,
    parent: Option<super::Parent<T>>,
    continuity: Option<ParentContinuity>,
) -> Result<()> {
    let budget = startup_budget(BackendId::Claude, Instant::now().into_std());
    let exe = transport::locate(explicit)?;
    let (events, mut shutdown) = (endpoint.events.clone(), endpoint.shutdown.clone());
    if *shutdown.borrow() {
        return Ok(());
    }
    let Some(version) = transport::check_version(&exe, &mut shutdown).await? else {
        return Ok(());
    };
    if *shutdown.borrow() {
        return Ok(());
    }
    let candidate = continuity.as_ref().and_then(|c| c.resume.as_ref());
    let session = match candidate {
        Some((id, _)) if version == continuation::VERSION && continuation::valid_reference(id) => {
            id.source_id.clone()
        }
        Some(_) => return events.send(None, RuntimeEventKind::StaleContinuation).await,
        None => request_id()?,
    };
    let layout = (continuity.is_some() && version == continuation::VERSION)
        .then(|| continuation::Layout::resolve(&launch.cwd, &session))
        .flatten();
    let resume = if let Some((_, seal)) = candidate {
        let Some(layout) = &layout else {
            return events.send(None, RuntimeEventKind::StaleContinuation).await;
        };
        let preflight = tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => return Ok(()),
            result = timeout_at(budget.deadline().into(), layout.before_resume()) => result,
        };
        match preflight {
            Ok(Ok(head)) => Some((head, *seal)),
            Ok(Err(continuation::Refusal::Stale)) => {
                return events.send(None, RuntimeEventKind::StaleContinuation).await;
            }
            _ => return Err(unverified_resume()),
        }
    } else {
        None
    };
    use transport::Target;
    let target = match (&continuity, &resume) {
        (_, Some(_)) => Target::Resume(&session),
        (Some(_), _) => Target::Saved(&session),
        _ => Target::Ephemeral(&session),
    };
    let saved = continuity.map(|_| Saved { layout, resume });
    // On the SDK catalog release, --model removes the user's custom default from initialize.
    let explicit_model = !has_sdk_catalog(version);
    #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
    let explicit_model = explicit_model
        || (launch.execution == e_runtime::ExecutionBoundary::Native
            && e_agent_adapter::acceptance::playwright_url(&launch.cwd).is_some());
    let mut pipe = Transport::open(
        &exe,
        &launch.cwd,
        target,
        launch
            .initial_route
            .as_ref()
            .filter(|_| explicit_model)
            .map(|m| m.model.as_str()),
        allowed_tools(launch.execution),
    )?;
    let outcome = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => Ok(None),
        outcome = async {
            timeout_at(budget.deadline().into(), ready(&mut pipe, &events, launch, session, version, parent, saved))
                .await.map_err(|_| error(RuntimeErrorKind::Uncertain, "Claude Code readiness deadline exceeded; no input was sent"))?
                .map(Some)
        } => outcome,
    };
    match outcome {
        Ok(Some(Some(state))) => live::drive(pipe, endpoint, state, table).await,
        outcome => {
            pipe.close().await?;
            if matches!(outcome, Ok(Some(None))) {
                events
                    .send(None, RuntimeEventKind::StaleContinuation)
                    .await?;
            }
            outcome.map(drop)
        }
    }
}

struct Saved {
    layout: Option<continuation::Layout>,
    resume: Option<(continuation::Head, [u8; 32])>,
}

fn unverified_resume() -> RuntimeError {
    error(
        RuntimeErrorKind::Uncertain,
        "Claude Code native context or writer could not be verified; no input was sent",
    )
}

async fn initialize(
    pipe: &mut Transport,
    session: &str,
    guidance: &str,
    version: &str,
) -> Result<Catalog> {
    let init = initialize_packet(pipe, session, guidance).await?;
    Catalog::read(&init, version)
}

async fn initialize_packet(pipe: &mut Transport, session: &str, guidance: &str) -> Result<Value> {
    control(
        pipe,
        session,
        json!({"subtype":"initialize", "appendSystemPrompt":guidance}),
    )
    .await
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
    _cwd: &std::path::Path,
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
    let servers = status["mcpServers"].as_array().ok_or_else(rejected)?;
    #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
    if e_agent_adapter::acceptance::playwright_url(_cwd).is_some()
        && !servers.iter().any(|s| {
            s["name"] == e_agent_adapter::acceptance::PLAYWRIGHT_SERVER
                && s["status"] == "connected"
                && s["tools"]
                    .as_array()
                    .is_some_and(|tools| tools.iter().any(|t| t["name"] == "browser_navigate"))
        })
    {
        return Err(error(
            RuntimeErrorKind::Rejected,
            "Claude Code did not confirm concurrent Playwright MCP",
        ));
    }
    let mut matches = servers.iter().filter(|s| s["name"] == host.name);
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
    saved: Option<Saved>,
) -> Result<Option<Session>> {
    let managed = parent.is_some()
        && launch.execution == e_runtime::ExecutionBoundary::Native
        && std::env::var_os("CLAUDE_CODE_DISABLE_MCP").is_none();
    let guidance = match &parent {
        Some((parent, _)) => parent.guidance(managed)?,
        None => launch.system_guidance,
    };
    let guidance = guidance.join("\n\n");
    let init = initialize_packet(pipe, &session, &guidance).await?;
    let catalog = Catalog::read(&init, version)?;
    let resume = saved.as_ref().and_then(|saved| saved.resume);
    let identity = saved.as_ref().and_then(|saved| {
        let layout = saved.layout.clone()?;
        let pid = u32::try_from(init["pid"].as_u64()?)
            .ok()
            .filter(|pid| *pid != 0)?;
        Some((layout, pid, continuation::account(&init)?))
    });
    if resume.is_some()
        && (identity.is_none() || text(&init, "session_state").is_some_and(|state| state != "idle"))
    {
        return Err(unverified_resume());
    }
    if launch.execution != e_runtime::ExecutionBoundary::Native && has_sdk_catalog(version) {
        require_empty_mcp(pipe, &session).await?;
    }
    let mut lineage = None;
    let route = if let Some((layout, pid, account)) = identity {
        // On a loaded 2.1.185 branch get_context_usage can contact the provider.
        let settings = control(pipe, &session, json!({"subtype":"get_settings"})).await?;
        let route = match catalog.read_settings(&settings, launch.initial_route.as_ref()) {
            Err(_) if resume.is_some() => return Ok(None),
            result => result?,
        };
        let profile = json!({
            "applied": settings["applied"],
            "agents": init["agents"],
            "commands": init["commands"],
            "output_style": init["output_style"],
        });
        let scope = continuation::Scope::new(layout.clone(), pid, &profile, &account, &guidance);
        let head = resume.map(|(head, _)| head);
        match layout.await_registration(pid, head).await {
            Ok(()) if pipe.clean_startup() => {
                if resume.is_some_and(|(head, expected)| scope.seal(head) != expected) {
                    return Ok(None);
                }
                lineage = Some(Lineage {
                    scope,
                    head,
                    model: route.model.clone(),
                });
            }
            Err(continuation::Refusal::Stale) if resume.is_some() => return Ok(None),
            _ if resume.is_some() => return Err(unverified_resume()),
            _ => (),
        }
        route
    } else if let Some(target) = launch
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
            application = register(pipe, &session, &bridge, descriptor, &launch.cwd).await?;
            Some(bridge)
        } else {
            None
        };
        parent.confirm(bridge)?;
    }
    if let Some((head, _)) = resume {
        if !pipe.clean_startup() {
            return Err(unverified_resume());
        }
        let scope = &lineage.as_ref().ok_or_else(unverified_resume)?.scope;
        match scope.check(head).await {
            Ok(()) => (),
            Err(continuation::Refusal::Stale) => return Ok(None),
            Err(continuation::Refusal::Unverified) => return Err(unverified_resume()),
        }
    }
    let state = Session {
        namespace: request_id()?[..24].to_owned(),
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
            read_settings: lineage.is_some() || has_sdk_catalog(version),
            lineage,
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
    if saved.is_some() {
        state
            .events
            .send(
                None,
                RuntimeEventKind::Continuation(continuation::reference(&state.session)),
            )
            .await?;
    }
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
    Ok(Some(state))
}

#[derive(Clone)]
struct Lineage {
    scope: continuation::Scope,
    head: Option<continuation::Head>,
    model: String,
}

struct Session {
    namespace: String,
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
    read_settings: bool,
    lineage: Option<Lineage>,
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
    proof: TurnProof,
    lineage: Option<Lineage>,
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

#[derive(Default)]
struct TurnProof {
    answer: Option<continuation::Answer>,
    assistant_frames: u32,
    witness: Option<continuation::Turn>,
    running: bool,
    idle: bool,
    pending: bool,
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
    ambiguous: bool,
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
    fn new(turn: u64, input_id: String, input: String, lineage: Option<Lineage>) -> Self {
        let now = Instant::now();
        Self {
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
            proof: TurnProof::default(),
            lineage,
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

    fn message(&mut self, id: &str) -> Result<&mut Message> {
        if !valid_id(id) {
            return Err(invalid());
        }
        if self.message.as_ref().is_none_or(|m| m.id != id) {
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
        let received = self.received_bytes.saturating_add(text.len());
        let display = self
            .display_bytes
            .saturating_sub(replaced)
            .saturating_add(text.len());
        if display > MAX_TURN_TEXT || received > 2 * MAX_TURN_TEXT {
            return Err(error(
                RuntimeErrorKind::Uncertain,
                "Claude Code turn output exceeded the display bound; native work was not retried",
            ));
        }
        self.display_bytes = display;
        self.received_bytes = received;
        Ok(())
    }
}

impl Session {
    async fn emit(&self, op: Option<OperationId>, event: AgentEvent) -> Result<()> {
        self.events.send(op, RuntimeEventKind::Agent(event)).await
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
        if kind == "command_lifecycle" {
            if !has_sdk_catalog(self.version) {
                return Ok(());
            }
            let Some(active) = self
                .active
                .as_mut()
                .filter(|turn| text(frame, "command_uuid") == Some(&turn.input_id))
            else {
                return Ok(());
            };
            let lifecycle = match text(frame, "state") {
                Some("queued" | "started") => return Ok(()),
                Some("completed") => LifecycleEnd::Complete,
                Some("cancelled") => LifecycleEnd::Cancelled,
                _ => return Err(invalid()),
            };
            if active.lifecycle.is_some()
                || active.terminal.is_some_and(|end| !lifecycle.agrees(end))
            {
                return Ok(());
            }
            active.lifecycle = Some(lifecycle);
            active.lifecycle_due = active
                .terminal
                .is_none()
                .then(|| Instant::now() + CONTROL_LIMIT);
            return Ok(());
        }
        let active = self.active.as_mut().ok_or_else(invalid)?;
        if !active.initialized || (active.terminal.is_some() && kind != "user") {
            return Ok(());
        }
        if matches!(kind, "assistant" | "user")
            && frame["message"]
                .get("role")
                .is_some_and(|role| role != kind)
        {
            return Ok(());
        }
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
                    return Ok(());
                }
                "assistant" | "user" => (),
                _ => return Err(invalid()),
            }
        }
        match kind {
            "tool_progress" | "tool_use_summary" if self.allowed == "default" => Ok(()),
            "rate_limit_event" => Ok(()),
            "user" if frame.get("isReplay").and_then(Value::as_bool) == Some(true) => {
                if text(frame, "uuid") != Some(&active.input_id)
                    || active.admitted
                    || text(&frame["message"], "role") != Some("user")
                    || text(&frame["message"], "content") != Some(&active.input)
                {
                    return Ok(());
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
            "assistant" if frame["isReplay"] == true => Ok(()),
            "assistant" => {
                if active.lineage.is_some() {
                    active.proof.assistant_frames = active.proof.assistant_frames.saturating_add(1);
                    active.proof.answer = continuation::Answer::read(frame);
                }
                assistant(
                    effects,
                    active,
                    frame,
                    self.allowed,
                    &self.application,
                    &self.cwd,
                )
            }
            "result" => {
                if frame
                    .get("user_message_uuid")
                    .is_some_and(|id| id != &active.input_id)
                    || (!active.admitted && frame.get("user_message_uuid").is_none())
                {
                    return Ok(());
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
                if active
                    .lifecycle
                    .is_some_and(|lifecycle| !lifecycle.agrees(end))
                {
                    return Ok(());
                }
                active.auth_error |= matches!(frame["api_error_status"].as_u64(), Some(401 | 403));
                active.rate_limited |= frame["api_error_status"].as_u64() == Some(429);
                active.terminal = Some(end);
                if matches!(end, End::Complete)
                    && active.proof.running
                    && active.admitted
                    && active.proof.assistant_frames == 1
                    && active.tools.is_empty()
                    && active.reviews.is_empty()
                    && active.interrupted.is_none()
                    && !active.native_error
                {
                    active.proof.witness =
                        active.proof.answer.as_ref().and_then(|answer| {
                            answer.finish(&active.input_id, &active.input, frame)
                        });
                }
                if has_sdk_catalog(self.version) {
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
            Some("session_state_changed") => {
                if let Some(active) = self.active.as_mut().filter(|a| a.lineage.is_some()) {
                    match text(frame, "state") {
                        Some("running") if active.terminal.is_none() => active.proof.running = true,
                        Some("idle") if active.proof.running && active.terminal.is_some() => {
                            active.proof.idle = true
                        }
                        _ => (),
                    }
                }
            }
            Some("init") => {
                let active = self.active.as_mut().ok_or_else(invalid)?;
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
            Some("thinking_tokens") => {
                if !frame["parent_tool_use_id"].is_null() {
                    return Err(invalid());
                }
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
            Some(kind) if !kind.trim().is_empty() => {}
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
            let Some(id) = text(block, "tool_use_id") else {
                continue;
            };
            let Some(tool) = active.tools.get_mut(id).filter(|tool| !tool.finished) else {
                continue;
            };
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
                        block["content"]
                            == format!(
                                "<tool_use_error>Error: No such tool available: {name}. {name} is disabled for this session, in subagents as well as here.</tool_use_error>"
                            )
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
            let state = match block.get("is_error").map(Value::as_bool) {
                Some(Some(true)) => ActivityState::Failure,
                None | Some(Some(false)) => ActivityState::Success,
                _ => continue,
            };
            tool.finished = true;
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
                    .filter(|tool| !tool.finished && !tool.ambiguous && !tool.reviewed)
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

fn auth_error() -> RuntimeError {
    error(
        RuntimeErrorKind::Rejected,
        "Claude Code authentication failed; sign in using the native CLI or configure authorized gateway authentication in the service environment, then restart e-server if it changed",
    )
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
        tokio::fs::canonicalize(e_agent_adapter::path::key(text(frame, "cwd")?).as_ref())
            .await
            .ok()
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
            if let Some(message) = active.message.as_mut() {
                message.stopped = true;
            }
        }
        Some("content_block_delta") if text(&event["delta"], "type") == Some("text_delta") => {
            if active.interrupted.is_some() {
                return Ok(());
            }
            let index = event["index"]
                .as_u64()
                .filter(|i| *i < MAX_BLOCKS)
                .ok_or_else(invalid)?;
            if active
                .message
                .as_ref()
                .is_none_or(|m| m.stopped || index < m.next_final)
            {
                return Ok(());
            }
            let value = text(&event["delta"], "text").ok_or_else(invalid)?;
            active.count_text(value, 0)?;
            *active
                .message
                .as_mut()
                .expect("stream owner")
                .streamed
                .entry(index)
                .or_default() += value.len();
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
        Some(kind) if !kind.trim().is_empty() => {}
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
                let Some(value) = text(block, "text") else {
                    continue;
                };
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
                if let Some(old) = active.tools.get_mut(id) {
                    if !old.finished {
                        old.ambiguous |= old.name != name
                            || match &old.authorization {
                                ToolAuthorization::Available(expected) => {
                                    expected.verify(cwd, name, input).is_err()
                                }
                                ToolAuthorization::AwaitingNonExecution(_) => false,
                            };
                    }
                    continue;
                }
                let authorization = if available {
                    ToolAuthorization::Available(
                        tools::ToolInput::capture(cwd, name, input).ok_or_else(invalid)?,
                    )
                } else {
                    ToolAuthorization::AwaitingNonExecution(Instant::now() + CONTROL_LIMIT)
                };
                if active.tools.len() >= MAX_TOOLS {
                    return Err(invalid());
                }
                active.tools.insert(
                    id.into(),
                    Tool {
                        name: name.into(),
                        authorization,
                        ambiguous: false,
                        reviewed: false,
                        finished: false,
                    },
                );
                if available {
                    let activity = tools::activity(id.into(), name, input).ok_or_else(invalid)?;
                    effects.push(NativeEffect::event(timeline_event(TimelineFact::ToolCall(
                        activity,
                    ))));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[test]
fn late_replay_and_tool_receipt_stay_scoped_to_the_owned_claude_input() {
    let mut stream = Stream {
        allowed: "default",
        application: HashSet::new(),
        cwd: PathBuf::new(),
        session: "owned".into(),
        version: "2.1.354",
        turn: 1,
        active: Some(Active::new(1, "input".into(), "hello".into(), None)),
        read_settings: false,
        lineage: None,
        approvals: HashSet::new(),
    };
    let mut events = vec![];
    let mut receive = |stream: &mut Stream, mut frame: Value| {
        frame["session_id"] = json!("owned");
        stream
            .reduce_native(&frame, Some(std::path::Path::new("")), "model", &mut events)
            .unwrap();
    };
    receive(
        &mut stream,
        json!({"type":"system","subtype":"init","claude_code_version":"2.1.354","model":"model","tools":[],"mcp_servers":[]}),
    );
    receive(
        &mut stream,
        json!({"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"future","private":"hidden"},{"type":"tool_use","id":"one","name":"custom","input":{}}]}}),
    );
    receive(
        &mut stream,
        json!({"type":"result","user_message_uuid":"prior","subtype":"success","is_error":false,"terminal_reason":"completed"}),
    );
    assert!(stream.active.as_ref().unwrap().terminal.is_none());
    receive(
        &mut stream,
        json!({"type":"result","user_message_uuid":"input","subtype":"success","is_error":false,"terminal_reason":"completed"}),
    );
    receive(
        &mut stream,
        json!({"type":"command_lifecycle","command_uuid":"input","state":"completed"}),
    );
    receive(
        &mut stream,
        json!({"type":"user","isReplay":true,"uuid":"prior","message":{"role":"user","content":"hello"}}),
    );
    let turn = stream.active.as_ref().unwrap();
    assert!(!turn.admitted && !turn.tools["one"].finished);
    receive(
        &mut stream,
        json!({"type":"user","isReplay":true,"uuid":"input","message":{"role":"user","content":"hello"}}),
    );
    receive(
        &mut stream,
        json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"other"},{"type":"tool_result","tool_use_id":"one","is_error":true}]}}),
    );
    let turn = stream.active.as_ref().unwrap();
    assert!(turn.admitted && turn.tools["one"].finished && turn.lifecycle_due.is_none());
    assert!(matches!(turn.terminal, Some(End::Complete)));
    assert_eq!(
        events
            .iter()
            .filter(|event| event.closed_tool.as_deref() == Some("one"))
            .count(),
        1
    );
}

fn tool_result(id: &str, state: ActivityState) -> TimelineFact {
    e_runtime::tool_observation::ToolResult::default().project(id.into(), state, false)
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
