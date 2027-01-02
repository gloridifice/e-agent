use std::{
    collections::{HashMap, HashSet, VecDeque},
    fmt::Write as _,
    path::PathBuf,
    time::Duration,
};

use base64::{engine::general_purpose::STANDARD, Engine};
use e_agent_adapter::path::{self, equivalent};
use e_agent_kernel::timing::startup_budget;
use e_runtime::{
    agent::{
        ActivityState, AgentStatus, AttachedSession, ContentBlock, InteractionEvent,
        ModelSelection, Question, QuestionOption, SessionEvent, TimelineEvent, TimelineFact,
        TimelineRecord, ToolCapability,
    },
    delegation_guidance::acp_prompt_with_instructions,
    tool_observation::{ToolCall, ToolInvocation, ToolResult},
    AgentEvent, ApprovalAction, ApprovalDecision, ApprovalField, ApprovalKey, ApprovalReview,
    ApprovalScope, BackendId, Capabilities, LaunchRequest, NativeContinuation, OperationId,
    ParentContinuity, PromptInput, PromptPart, RuntimeError, RuntimeErrorKind, RuntimeEventKind,
    Support,
};
use serde_json::{json, Value};
use tokio::time::{timeout_at, Instant};

use e_agent_acp::{rpc_error, session as acp, Frame, RpcError, Transport, MAX_OUTBOUND_FRAME};

use super::{
    catalog::{Catalog, Field, PROVIDER},
    error, transport,
    wire::{self, bounded, AntigravityUpdates, NativeCapabilities, Permission, PermissionOption},
};

pub(super) mod dispatch;

pub(super) enum Continuity {
    Standalone,
    Shared(Option<ParentContinuity>),
}

const CONTROL_LIMIT: Duration = e_agent_kernel::timing::CONTROL_TIMEOUT;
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
    incomplete: bool,
    permission_requested: bool,
    pending: HashSet<String>,
}

fn advance(head: [u8; 32], text: &str) -> [u8; 32] {
    ParentContinuity::digest(&[head.as_slice(), text.as_bytes()].concat())
}

impl Replay {
    fn verify(&self, mut head: [u8; 32], expected: [u8; 32]) -> Result<(), RuntimeError> {
        if self.permission_requested {
            return Err(error(
                RuntimeErrorKind::Uncertain,
                "Antigravity issued a permission request during restore; no new input was sent",
            ));
        }
        let mut user = true;
        let mut text = String::new();
        for (role, chunk) in &self.messages {
            if *role != user {
                if text.is_empty() {
                    return Err(replay_error());
                }
                head = advance(head, &text);
                text.clear();
                user = *role;
            }
            text.push_str(chunk);
        }
        if self.incomplete
            || !self.pending.is_empty()
            || user
            || text.is_empty()
            || advance(head, &text) != expected
        {
            return Err(replay_error());
        }
        Ok(())
    }

    fn push(&mut self, update: &Value) {
        let user = match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("user_message_chunk") => true,
            Some("agent_message_chunk") => false,
            Some(kind @ ("tool_call" | "tool_call_update")) => {
                self.split |= kind == "tool_call";
                if let Some(id) = update["toolCallId"].as_str() {
                    match update["status"].as_str() {
                        Some("completed" | "failed" | "cancelled") => {
                            self.pending.remove(id);
                        }
                        Some("pending" | "in_progress")
                            if self.pending.len() < MAX_OPEN_TOOLS && id.len() <= 512 =>
                        {
                            self.pending.insert(id.to_owned());
                        }
                        Some("pending" | "in_progress") => self.incomplete = true,
                        _ => {}
                    }
                }
                return;
            }
            _ => return,
        };
        let Some(text) = update.get("content").and_then(acp::text) else {
            return;
        };
        if self.used >= MAX_TEXT || self.messages.len() >= 512 {
            self.incomplete = true;
            return;
        }
        self.incomplete |= text.len() > MAX_TEXT - self.used;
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

fn replay_error() -> RuntimeError {
    error(RuntimeErrorKind::Uncertain, "Antigravity replay does not confirm the saved conversation or contains pending work; nothing was sent")
}

struct Session {
    head: Option<[u8; 32]>,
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
    // Standalone loads have no previously settled e boundary.
    uncertain: bool,
    prompt: Option<Prompt>,
    next_turn: u32,
    tools: HashMap<String, OpenTool>,
    background: HashMap<String, e_agent_acp::tool::Evidence>,
    evidence: HashMap<String, e_agent_acp::tool::Evidence>,
    settled: HashSet<String>,
    permissions: VecDeque<PendingPermission>,
    permission_ids: std::collections::HashSet<Value>,
    next_permission: u64,
}

struct OpenTool {
    invocation: ToolInvocation,
    result: ToolResult,
    daemon: bool,
}

struct Prompt {
    id: u64,
    turn: u64,
    step: u64,
    operation: OperationId,
    user_text: Option<String>,
    head: Option<[u8; 32]>,
    reply: String,
    carries_guidance: bool,
    unanswered_decline: bool,
    text_question: Option<QuestionHandoff>,
    text: String,
    thought: String,
    turn_thought_bytes: usize,
    question: Option<PendingQuestion>,
}

struct PendingQuestion {
    id: String,
    questions: Vec<Question>,
    phase: QuestionPhase,
    echo: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuestionPhase {
    Running,
    Pending,
    PendingOnly,
}

impl PendingQuestion {
    fn parse(id: &str, update: &Value, phase: QuestionPhase) -> Option<Self> {
        let input = update
            .get("rawInput")
            .filter(|value| !value.is_null())
            .unwrap_or(&update["args"]);
        let entries = input["questions"]
            .as_array()
            .filter(|entries| !entries.is_empty())?;
        let questions = entries
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let text = entry["question"]
                    .as_str()
                    .filter(|text| !text.trim().is_empty())?;
                Some(Question {
                    id: format!("q{}", i + 1),
                    question: text.into(),
                    header: entry["header"].as_str().map(str::to_owned),
                    options: entry["options"].as_array().map(|options| {
                        options
                            .iter()
                            .filter_map(Value::as_str)
                            .map(|label| {
                                let recommended = label
                                    .strip_prefix("(Recommended) ")
                                    .or_else(|| label.strip_prefix("（推荐）"));
                                QuestionOption {
                                    label: recommended.unwrap_or(label).trim().into(),
                                    description: None,
                                    recommended: recommended.is_some(),
                                }
                            })
                            .collect()
                    }),
                    multi_select: entry["is_multi_select"] == true,
                    allow_other: true,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            id: id.into(),
            questions,
            phase,
            echo: Self::native_echo(entries),
        })
    }

    // ACP also emits this exact rendering as assistant text. Never parse prose into a request.
    fn native_echo(entries: &[Value]) -> Option<String> {
        let mut echo = String::new();
        for entry in entries {
            writeln!(echo, "\n{}", entry["question"].as_str()?).ok()?;
            let options = entry["options"].as_array().filter(|o| !o.is_empty())?;
            for (i, option) in options.iter().enumerate() {
                let label = option.as_str().filter(|s| !s.trim().is_empty())?;
                writeln!(echo, "- [{}] {label}", i + 1).ok()?;
                if echo.len() > MAX_TEXT {
                    return None;
                }
            }
        }
        Some(echo)
    }
}

fn native_daemon(update: &Value) -> bool {
    let input = &update["rawInput"];
    update["sessionUpdate"] == "tool_call"
        && update["name"] == "run_command"
        && update["kind"] == "execute"
        && update["_meta"].is_null()
        && matches!(update["status"].as_str(), Some("in_progress" | "pending"))
        && input["IsDaemon"] == true
        && input["CommandLine"]
            .as_str()
            .is_some_and(|line| !line.trim().is_empty())
}

fn daemon_update(update: &Value) -> bool {
    update["sessionUpdate"] == "tool_call_update"
        && update["_meta"].is_null()
        && (update["kind"].is_null() || update["kind"] == "execute")
        && (update["name"].is_null() || update["name"] == "run_command")
}

fn native_question_entries(update: &Value) -> Option<&[Value]> {
    let input = &update["rawInput"];
    if update["name"] != "ask_question"
        || update["kind"] != "other"
        || !update["_meta"].is_null()
        || input.as_object()?.len() != 1
    {
        return None;
    }
    input["questions"].as_array().map(Vec::as_slice)
}

struct QuestionHandoff {
    id: String,
    questions: Vec<String>,
    pending: bool,
}

impl QuestionHandoff {
    fn presented_in(&self, text: &str) -> bool {
        self.pending
            && self
                .questions
                .iter()
                .try_fold(text, |rest, question| {
                    rest.split_once(question.as_str()).map(|(_, tail)| tail)
                })
                .is_some()
    }

    fn observe(previous: Option<Self>, id: &str, update: &Value) -> Option<Self> {
        let questions = native_question_entries(update)?;
        if questions.is_empty() {
            return None;
        }
        let questions = questions
            .iter()
            .map(|q| {
                q["question"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .collect::<Option<Vec<_>>>()?;
        match (
            update["sessionUpdate"].as_str()?,
            update["status"].as_str()?,
        ) {
            ("tool_call", "in_progress") => Some(Self {
                id: id.into(),
                questions: questions.into_iter().map(str::to_owned).collect(),
                pending: false,
            }),
            ("tool_call_update", "pending") => {
                let mut call = previous.filter(|c| c.id == id && c.questions == questions)?;
                call.pending = true;
                Some(call)
            }
            _ => None,
        }
    }
}

impl Prompt {
    fn finish_segment(&mut self) -> Option<TimelineFact> {
        if self.text.is_empty() && self.thought.is_empty() {
            return None;
        }
        let step = self.step;
        self.step += 1;
        Some(TimelineFact::AssistantMessage {
            saved_sequence: None,
            text: std::mem::take(&mut self.text),
            reasoning: std::mem::take(&mut self.thought),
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

async fn setup(
    transport: &mut Transport,
    mut launch: LaunchRequest,
    permission_review: bool,
    (authenticate, managed_mcp_stdio, prompts): (
        bool,
        Option<Value>,
        Option<e_agent_adapter::mcp::Guidance>,
    ),
    continuity: Continuity,
    events: &e_runtime::RuntimeEventSender,
) -> Result<Option<Session>, RuntimeError> {
    let shared = matches!(continuity, Continuity::Shared(Some(_)));
    let candidate = match &continuity {
        Continuity::Shared(Some(scope)) => scope.resume.as_ref(),
        _ => None,
    };
    let target = candidate.map(|(target, _)| target.resume_ref.as_str());
    let initialized = wire::Initialize::parse(if let Some(id) = target {
        probe_exchange(transport, "initialize", wire::initialize(), id).await?
    } else {
        exchange(transport, "initialize", wire::initialize(), None).await?
    })?;
    let native = initialized.agent_capabilities.unwrap_or_default();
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
    if let Some((reference, _)) = candidate {
        if !native.list()
            || !native.load_session
            || !lookup_workspace(transport, &launch.cwd, &reference.resume_ref, true).await?
        {
            return Ok(None);
        }
        launch.continuation = Some(reference.clone());
    }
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
    #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
    if let Some(server) = (native.advertises_http_mcp())
        .then(|| e_agent_adapter::acceptance::playwright_acp(&launch.cwd))
        .flatten()
    {
        params["mcpServers"]
            .as_array_mut()
            .expect("ACP MCP list")
            .push(server);
    }
    let append_guidance = native.append_system_prompt() && !launch.system_guidance.is_empty();
    if append_guidance {
        params["_meta"] = json!({"antigravity":{
            "systemPrompt":{"append":launch.system_guidance.join("\n\n")}
        }});
    }
    let mut replay = Replay::default();
    let method = if let Some(continuation) = &launch.continuation {
        let method = if native.resume() && !shared {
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
        if !shared {
            verify_workspace(transport, &launch.cwd, &continuation.resume_ref).await?;
        }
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
        if shared {
            if !lookup_workspace(transport, &launch.cwd, &continuation.resume_ref, true).await?
                || busy(&setup)
            {
                return Err(replay_error());
            }
        } else {
            verify_workspace(transport, &launch.cwd, &continuation.resume_ref).await?;
        }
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
    let mut head = (shared && native.list() && native.load_session).then(|| {
        ParentContinuity::digest(
            json!([
                "agy-text-v1",
                &id,
                personal_oauth,
                managed_mcp,
                append_guidance,
                &launch.system_guidance
            ])
            .to_string()
            .as_bytes(),
        )
    });
    if let Some((_, expected)) = candidate {
        // ACP does not advertise whole-session idle. Try the exact load after e
        // settlement and verify its private replay, without assuming exclusion.
        replay.verify(head.ok_or_else(replay_error)?, *expected)?;
        head = Some(*expected);
    }
    let mut session = Session {
        head,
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
        guidance_delivered: append_guidance || target.is_some(),
        uncertain: method != "session/new" && !shared,
        prompt: None,
        next_turn: 0,
        tools: HashMap::new(),
        background: HashMap::new(),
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
        session.set_route(transport, &route).await?;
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
    if method == "session/load" && !shared {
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
    if !matches!(continuity, Continuity::Shared(None))
        && session.native.list()
        && (session.native.resume() || session.native.load_session)
    {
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
        .send(
            None,
            RuntimeEventKind::Ready(
                session.capabilities(matches!(continuity, Continuity::Standalone)),
            ),
        )
        .await?;

    Ok(Some(session))
}

fn same_workspace(requested: &std::path::Path, reported: &str) -> bool {
    path::same_workspace(requested, reported.as_ref())
}

async fn verify_workspace(
    transport: &mut Transport,
    cwd: &std::path::Path,
    id: &str,
) -> Result<(), RuntimeError> {
    if lookup_workspace(transport, cwd, id, false).await? {
        Ok(())
    } else {
        Err(error(
            RuntimeErrorKind::Rejected,
            "Antigravity could not verify the continuation workspace",
        ))
    }
}

fn busy(value: &Value) -> bool {
    value["busy"] == true
        || matches!(
            value["status"].as_str(),
            Some("running" | "busy" | "in_progress" | "pending")
        )
}

async fn lookup_workspace(
    transport: &mut Transport,
    cwd: &std::path::Path,
    id: &str,
    checking_parent: bool,
) -> Result<bool, RuntimeError> {
    let mut cursor = None;
    let mut matched = None;
    let mut seen = std::collections::HashSet::new();
    for _ in 0..4 {
        let mut params = json!({"cwd":cwd});
        if let Some(next) = cursor {
            params["cursor"] = Value::String(next);
        }
        let page = if checking_parent {
            probe_exchange(transport, "session/list", params, id).await?
        } else {
            exchange(transport, "session/list", params, None).await?
        };
        let sessions = page["sessions"]
            .as_array()
            .filter(|page| page.len() <= 256)
            .ok_or_else(|| {
                error(
                    RuntimeErrorKind::Transport,
                    "Malformed or oversized ACP session list",
                )
            })?;
        for session in sessions {
            let listed = session["sessionId"]
                .as_str()
                .filter(|id| wire::valid_id(id))
                .ok_or_else(|| {
                    error(RuntimeErrorKind::Transport, "Malformed ACP session list ID")
                })?;
            if listed != id {
                continue;
            }
            if checking_parent && busy(session) {
                return Err(replay_error());
            }
            let reported = session["cwd"]
                .as_str()
                .filter(|cwd| !cwd.chars().any(char::is_control) && path::is_absolute(cwd))
                .ok_or_else(|| {
                    error(
                        RuntimeErrorKind::Transport,
                        "Malformed ACP session workspace",
                    )
                })?;
            if matched.replace(same_workspace(cwd, reported)).is_some() {
                return Err(error(
                    RuntimeErrorKind::Uncertain,
                    "Antigravity continuation has ambiguous workspace scope",
                ));
            }
        }
        match page.get("nextCursor") {
            None | Some(Value::Null) => return Ok(matched.unwrap_or(false)),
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
        RuntimeErrorKind::Uncertain,
        "Antigravity session lookup exceeded its page limit",
    ))
}

async fn probe_exchange(
    transport: &mut Transport,
    method: &str,
    params: Value,
    target: &str,
) -> Result<Value, RuntimeError> {
    let hold = || {
        error(
            RuntimeErrorKind::Uncertain,
            "Antigravity continuation probe was interrupted by unowned traffic; nothing was sent",
        )
    };
    tokio::time::timeout(CONTROL_LIMIT, async {
        let expected = transport.request(method, params).await?;
        loop {
            match transport.recv().await? {
                Frame::Reply { id, result } if id == expected => {
                    return result.map_err(|err| wire::report_rpc_error(err, method));
                }
                Frame::Notification { method, params }
                    if method == acp::UPDATE
                        && params["sessionId"].as_str().is_some_and(|id| id != target) => {}
                Frame::Notification { method, .. } if method == "extension/ready" => {}
                _ => return Err(hold()),
            }
        }
    })
    .await
    .unwrap_or_else(|_| Err(hold()))
}

async fn exchange(
    transport: &mut Transport,
    method: &str,
    params: Value,
    mut replay: Option<(&str, &mut Replay)>,
) -> Result<Value, RuntimeError> {
    let mut permission_requested = false;
    let result = transport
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
            |id, method, _| {
                permission_requested |= method == "session/request_permission";
                refusal(id, method)
            },
        )
        .await?
        .map_err(|err| wire::report_rpc_error(err, method))?;
    if let Some((_, buffer)) = replay {
        buffer.permission_requested |= permission_requested;
    }
    Ok(result)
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

impl Session {
    fn capabilities(&self, allow_held_load: bool) -> Capabilities {
        Capabilities {
            resume: if !allow_held_load {
                Support::Unavailable("Antigravity shared continuation requires an independent native idle fence".into())
            } else if self.native.list() && (self.native.resume() || self.native.load_session) {
                Support::Available { constraints: vec!["Exact session, workspace verified through session/list; loaded sessions remain held without an idle fence".into()] }
            } else {
                Support::Unavailable("Antigravity continuation requires session/load or session/resume and session/list".into())
            },
            history_export: Support::Unavailable("No qualified Antigravity export with finalized branch coverage".into()),
            handoff: Support::Unavailable("No qualified Antigravity history/artifact read channel".into()),
            steering: Support::Unavailable("Overlapping ACP prompts are not qualified; cancel is not steering".into()),
            approvals: if self.permission_review { Support::Available { constraints: vec!["One allow_once option on an owned active prompt; complete details required for manual review".into()] } } else { Support::Unavailable("Complete permission review disabled".into()) },
            questions: Support::Available {
                constraints: vec!["Native ask_question submits answers as the next user message".into()],
            },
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
        self.mutate(transport, Field::Model, &route.model).await?;
        if let Some(effort) = &route.reasoning_effort {
            if let Err(failure) = self.mutate(transport, Field::Effort, effort).await {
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
        let value = exchange(transport, method, params, None)
            .await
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

    fn detach_daemons(&mut self) {
        if self.uncertain
            || self.background.len() + self.tools.len() > MAX_OPEN_TOOLS
            || !self
                .tools
                .values()
                .all(|tool| tool.daemon && tool.invocation.state == ActivityState::Running)
        {
            return;
        }
        // Keep only correlation evidence, not the command output or the prompt's authority.
        for (id, _) in self.tools.drain() {
            let evidence = self.evidence.remove(&id).expect("open tool evidence");
            self.background.insert(id, evidence);
        }
    }

    fn background_update(&mut self, update: &Value) -> Result<bool, RuntimeError> {
        let Some(id) = update["toolCallId"].as_str() else {
            return Ok(false);
        };
        let Some(evidence) = self.background.get_mut(id) else {
            return Ok(false);
        };
        if !daemon_update(update) || !evidence.observe(update) || update["status"] == "pending" {
            return Err(error(
                RuntimeErrorKind::Uncertain,
                "Conflicting Antigravity background command update",
            ));
        }
        if matches!(
            update["status"].as_str(),
            Some("completed" | "failed" | "cancelled")
        ) {
            if self.settled.len() == MAX_SETTLED_TOOLS {
                return Err(error(
                    RuntimeErrorKind::Uncertain,
                    "Antigravity exceeded the tool identity limit for this turn",
                ));
            }
            self.background.remove(id);
            self.settled.insert(id.into());
        }
        Ok(true)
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
        let status = update["status"].as_str();
        let terminal = match status {
            Some("completed") => Some(ActivityState::Success),
            Some("failed") => Some(ActivityState::Failure),
            Some("cancelled") => Some(ActivityState::Cancelled),
            _ => None,
        };
        if !self.tools.contains_key(id) {
            if !foreground && !matches!(status, Some("in_progress" | "pending")) {
                return Ok(None);
            }
            if terminal.is_none() && self.tools.len() >= MAX_OPEN_TOOLS {
                self.uncertain = true;
                return Err(error(
                    RuntimeErrorKind::Uncertain,
                    "Too many unresolved Antigravity tool calls to track safely",
                ));
            }
        }
        if terminal.is_some() && self.settled.len() >= MAX_SETTLED_TOOLS {
            self.uncertain = true;
            return Err(error(
                RuntimeErrorKind::Uncertain,
                "Antigravity exceeded the tool identity limit for this turn",
            ));
        }
        self.uncertain |= !foreground;
        let mut facts = Vec::new();
        if let Some(prompt) = self.prompt.as_mut().filter(|_| foreground) {
            match status {
                Some("in_progress") if update["name"] == "ask_question" => {
                    prompt.question = PendingQuestion::parse(id, update, QuestionPhase::Running);
                }
                Some("pending") => {
                    if let Some(question) = prompt.question.as_mut().filter(|q| q.id == id) {
                        if question.phase == QuestionPhase::Running {
                            question.phase = QuestionPhase::Pending;
                        }
                    } else if update["name"] == "ask_question" {
                        let phase = match self.tools.get(id) {
                            Some(tool) if tool.invocation.state == ActivityState::Running => {
                                Some(QuestionPhase::Pending)
                            }
                            None if prompt.question.is_none()
                                && native_question_entries(update).is_some() =>
                            {
                                Some(QuestionPhase::PendingOnly)
                            }
                            _ => None,
                        };
                        if let Some(phase) = phase {
                            prompt.question = PendingQuestion::parse(id, update, phase);
                        }
                    }
                }
                Some("in_progress" | "completed" | "failed" | "cancelled")
                    if prompt.question.as_ref().is_some_and(|q| q.id == id) =>
                {
                    prompt.question = None;
                }
                _ => (),
            }
        }
        let conflict = !self.evidence.entry(id.into()).or_default().observe(update);
        if terminal.is_some() {
            self.evidence.remove(id);
        }
        let withdraw = (terminal.is_some() || conflict).then_some(id);
        let prior = self.tools.remove(id);
        let daemon = prior.as_ref().map_or_else(
            || native_daemon(update),
            |tool| tool.daemon && daemon_update(update),
        ) && !conflict;
        if !daemon
            && (update["rawInput"]["IsDaemon"] == true || prior.as_ref().is_some_and(|t| t.daemon))
        {
            self.uncertain = true;
        }
        let (previous, mut result) = prior
            .map(|tool| (Some(tool.invocation), tool.result))
            .unwrap_or_default();
        if let Some(prompt) = self.prompt.as_mut().filter(|_| foreground) {
            prompt.text_question = if previous.is_some() && update["sessionUpdate"] == "tool_call" {
                None
            } else {
                QuestionHandoff::observe(prompt.text_question.take(), id, update)
            };
        }
        if foreground && (previous.is_none() || terminal.is_some()) {
            if let Some(fact) = self.prompt.as_mut().and_then(Prompt::finish_segment) {
                facts.push((fact, None));
            }
        }
        let state = match status {
            Some("pending") => ActivityState::Waiting,
            Some("in_progress") => ActivityState::Running,
            _ => previous
                .as_ref()
                .map_or(ActivityState::Waiting, |p| p.state),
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
        e_agent_acp::tool::observe_result(&mut result, update, 8192);
        if let Some(state) = terminal {
            self.settled.insert(id.to_owned());
            facts.push((
                result.project(id.into(), state, false),
                update
                    .get("rawOutput")
                    .filter(|v| !v.is_null())
                    .or_else(|| update.get("content")),
            ));
        } else {
            self.tools.insert(
                id.into(),
                OpenTool {
                    invocation,
                    result,
                    daemon,
                },
            );
        }
        Ok(Some(ToolProjection { withdraw, facts }))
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

    fn access_full(&self) -> bool {
        self.standalone_full_access
            || self
                .permissions_source
                .as_ref()
                .is_some_and(|p| p.level() == e_runtime::PermissionLevel::Full)
    }

    fn classify_permission<'a>(
        &self,
        request: &'a Permission,
        key: &ApprovalKey,
        context: PermissionContext,
    ) -> Result<(ApprovalReview, &'a PermissionOption), &'static str> {
        let allowed = self.one_time_option(request)?;
        let tool = &request.tool_call;
        let display = approval_review(request, key.clone()).filter(|r| {
            reviewable(&allowed.name, 512)
                && r.is_reviewable(tool.title.as_deref().unwrap_or_default())
        });
        let Some(mut review) = display else {
            if self.access_full() {
                return Ok((
                    e_agent_adapter::permission::full_only(key.clone(), ApprovalAction::Permission),
                    allowed,
                ));
            }
            return Err(
                "Antigravity review is incomplete, unsafe or contains conflicting evidence",
            );
        };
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
                .is_some_and(|tool| matches!(tool.invocation.call, ToolCall::Custom { .. }))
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

    fn one_time_option<'a>(
        &self,
        request: &'a Permission,
    ) -> Result<&'a PermissionOption, &'static str> {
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
            || tool.raw_input.as_ref().is_some_and(|v| !v.is_object())
            || self
                .evidence
                .get(&tool.tool_call_id)
                .is_some_and(|seen| seen.consent)
            || self.permissions.len() == MAX_PERMISSIONS
        {
            return Err("unsupported Antigravity interaction or permission queue full");
        }
        single_option(request, "allow_once")
            .filter(|_| request.valid_options())
            .ok_or("Antigravity did not offer an unambiguous one-time permission")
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
            label: if review.automation == Some(e_runtime::ToolOperation::CurrentRequestOnly) {
                "Antigravity native tool".into()
            } else {
                request.tool_call.title.clone().unwrap_or_default()
            },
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
    choices.next().is_none().then_some(first)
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
            let path = consistent_path(input, e_agent_acp::tool::TARGET)?;
            let body = consistent_text(input, &["Content", "content", "newText", "FileContent"])?;
            if path.is_some_and(|p| p.trim().is_empty()) {
                return None;
            }
            let mut diff = false;
            for change in tool.content.iter().filter(|c| c["type"] == "diff") {
                let target = change["path"].as_str().filter(|p| !p.trim().is_empty())?;
                let after = change["newText"].as_str()?;
                if kind != "edit"
                    || path.is_some_and(|p| !equivalent(p, target))
                    || body.is_some_and(|b| b != after)
                {
                    return None;
                }
                diff = true;
            }
            repeated_body = diff && path.is_some() && body.is_some();
            let to = consistent_path(input, e_agent_acp::tool::DESTINATION)?;
            for location in &tool.locations {
                let affected = location["path"].as_str()?;
                if !path.is_some_and(|p| equivalent(p, affected))
                    && !to.is_some_and(|p| equivalent(p, affected))
                    && !tool.content.iter().any(|entry| {
                        entry["type"] == "diff"
                            && entry["path"]
                                .as_str()
                                .is_some_and(|p| equivalent(p, affected))
                    })
                {
                    return None;
                }
            }
            let complete = match kind {
                "edit" => to.is_none() && (diff || (path.is_some() && body.is_some())),
                "delete" => to.is_none() && path.is_some() && body.is_none(),
                "move" => {
                    let destination = to?;
                    body.is_none()
                        && !destination.trim().is_empty()
                        && !equivalent(destination, path?)
                }
                _ => false,
            };
            if !complete {
                return None;
            }
            ApprovalAction::FileChange
        }
        "read" => {
            if let Some(path) = consistent_path(input, e_agent_acp::tool::TARGET)? {
                if path.trim().is_empty()
                    || tool
                        .locations
                        .iter()
                        .any(|l| l["path"].as_str().is_none_or(|p| !equivalent(p, path)))
                {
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
    consistent(input, keys, |a, b| a == b)
}

fn consistent_path<'a>(input: &'a Value, keys: &[&str]) -> Option<Option<&'a str>> {
    consistent(input, keys, equivalent)
}

fn consistent<'a>(
    input: &'a Value,
    keys: &[&str],
    same: fn(&str, &str) -> bool,
) -> Option<Option<&'a str>> {
    let mut value = None;
    for field in keys.iter().filter_map(|key| input.get(key)) {
        let text = field.as_str()?;
        if value.is_some_and(|v| !same(v, text)) {
            return None;
        }
        value = Some(text);
    }
    Some(value)
}

fn working_directory(input: &Value) -> Option<Option<&str>> {
    Some(consistent_path(input, e_agent_acp::tool::CWD)?.filter(|cwd| path::is_absolute(cwd)))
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
