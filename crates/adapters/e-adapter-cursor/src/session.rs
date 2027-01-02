pub(super) mod live;

use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use e_agent_kernel::timing::{startup_budget, startup_stage, Budget, StartupStage};
use e_runtime::{
    agent::{
        ActivityState, AgentStatus, AttachedSession, InteractionEvent, MessageSource,
        ModelProvider, ModelSelection, SessionEvent, TimelineEvent, TimelineFact, TimelineRecord,
    },
    delegation_guidance::acp_prompt_with_instructions,
    tool_observation::{ToolCall, ToolInvocation},
    AgentEvent, ApprovalDecision, ApprovalKey, BackendId, Capabilities, LaunchRequest, OperationId,
    ParentContinuity, RuntimeError, RuntimeErrorKind as Kind, RuntimeEventKind, RuntimeEventSender,
    Support,
};
use serde_json::{json, Value};
use tokio::{
    sync::oneshot,
    time::{timeout_at, Instant},
};

use e_agent_acp::{session as acp, Frame, RpcError, Transport, MAX_OUTBOUND_FRAME};

use super::{
    catalog::Catalog,
    close, continuation as reuse, error, identity, setup, spawn, tools, trust,
    wire::{self, refuse, setup_error, CONTROL},
    Profile, Retry, AUTH, PROVIDER,
};

const BACKEND: BackendId = BackendId::Cursor;
pub const MAX_PROMPT_TEXT: usize = 1024 * 1024;
const SEGMENT_BYTES: usize = 256 * 1024;
const MAX_TURN_TEXT: usize = 8 * SEGMENT_BYTES;
const TOOL_LIMIT: usize = 256;

pub(super) async fn run<T>(
    executable: Option<PathBuf>,
    mut launch: LaunchRequest,
    review: oneshot::Sender<Retry>,
    endpoint: e_runtime::DispatchEndpoint,
    table: std::sync::Arc<e_agent_adapter::dispatch::Features<live::Cursor>>,
    parent: Option<e_agent_adapter::mcp::ParentMcp<T>>,
    continuity: Option<(ParentContinuity, PathBuf)>,
) -> Result<(), RuntimeError> {
    let (events, mut shutdown) = (endpoint.events.clone(), endpoint.shutdown.clone());
    let mut budget = startup_budget(BACKEND, Instant::now().into_std());
    let (launcher, target) = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => return Ok(()),
        setup = setup(executable.clone(), launch.cwd.clone()) => setup?,
    };
    let mut profile = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => return Ok(()),
        profile = Profile::prepare() => profile?,
    };
    // Ask about the same canonical directory that a trust refusal must name.
    let wire_workspace = target.as_ref().map_or_else(
        || trust::native_path(launch.cwd.to_str().expect("validated workspace")),
        trust::Target::workspace,
    );
    let store = continuity
        .as_ref()
        .zip(target.as_ref())
        .map(|((_, root), target)| {
            reuse::Store::new(
                root.clone(),
                launcher.clone(),
                launch.cwd.clone(),
                wire_workspace.clone(),
                target.continuation_scope(),
            )
        });
    if let Some(selected) = continuity.as_ref().and_then(|(c, _)| c.resume.as_ref()) {
        let prepared = async {
            let Some(store) = store.as_ref() else {
                return Ok(None);
            };
            store.install(&profile, selected).await
        };
        let Some((id, digest)) = (tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => return Ok(()),
            installed = timeout_at(budget.deadline().into(), prepared) => installed
                .map_err(|_| error(Kind::Uncertain, "Cursor retained session preparation timed out; no input was sent"))??,
        }) else {
            return events.send(None, RuntimeEventKind::StaleContinuation).await;
        };
        let store = store.expect("installed Cursor store");
        let mut transport = spawn(launcher.command(&launch.cwd, false, &profile))?;
        let result = tokio::select! {
            biased;
            _ = async { let _ = shutdown.wait_for(|stop| *stop).await; } => { close(transport).await?; return Ok(()); }
            result = timeout_at(budget.deadline().into(), async {
                let init = reuse::initialize(&mut transport, startup_limit(budget, StartupStage::Initialize)).await?;
                if !reuse::advertised(&init) || (parent.is_some() && !http_mcp(&init)) { return Ok(None) }
                let bridge = candidate(parent.as_ref(), &init).await?;
                let Some((mut result, replay)) = store.load(&mut transport, &id, digest, servers(&bridge)).await? else {
                    return Ok(None)
                };
                if bridge.as_ref().is_some_and(|bridge| !bridge.listed()) {
                    return Ok(None);
                }
                result["sessionId"] = json!(id);
                let managed = bridge.is_some();
                if let Some(parent) = parent {
                    launch.system_guidance.clear();
                    parent.confirm(bridge)?;
                }
                connected(&mut transport, &launch, &events, result, managed, true, true, budget)
                    .await.map(|session| Some((session, replay)))
            }) => result.unwrap_or_else(|_| Err(error(Kind::Uncertain, "Cursor load deadline exceeded; no input was sent"))),
        };
        return match result {
            Ok(Some((session, replay))) => {
                live::drive(
                    session,
                    transport,
                    profile,
                    launch,
                    endpoint,
                    table,
                    None,
                    Some((store, replay)),
                )
                .await
            }
            result => {
                close(transport).await?;
                result?;
                events.send(None, RuntimeEventKind::StaleContinuation).await
            }
        };
    }
    let mut transport = spawn(launcher.command(&launch.cwd, false, &profile))?;
    let result = tokio::select! {
        biased;
        _ = async { let _ = shutdown.wait_for(|stop| *stop).await; } => { close(transport).await?; return Ok(()); }
        result = bounded_create_session(&mut transport, &wire_workspace, parent.as_ref(), budget) => result,
    };
    let mut proof = None;
    let result = match (result, target) {
        (Ok(Err(rpc)), Some(target)) if target.qualifies(&rpc) => {
            close(transport).await?;
            drop(profile);
            let retry_profile = tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => return Ok(()),
                profile = Profile::prepare() => profile?,
            };
            let (retry, start) = target.wait(executable, retry_profile);
            let interactive = review.send(retry).is_ok();
            events
                .send(None, RuntimeEventKind::WorkspaceTrustRequired)
                .await?;
            if !interactive {
                return Ok(());
            }
            // No process or handshake deadline runs while the controller reviews.
            let Ok(start) = (tokio::select! {
                biased;
                start = start => start,
                _ = shutdown.wait_for(|stop| *stop) => return Ok(()),
            }) else {
                return Ok(());
            };
            budget = startup_budget(BACKEND, Instant::now().into_std());
            transport = start.transport;
            profile = start.profile;
            proof = Some(start.proof);
            tokio::select! {
                biased;
                _ = async { let _ = shutdown.wait_for(|stop| *stop).await; } => { close(transport).await?; return Ok(()); }
                result = bounded_create_session(&mut transport, &wire_workspace, parent.as_ref(), budget) => result,
            }
        }
        (result, _) => result,
    };
    let result = match result.and_then(|result| result.map_err(setup_error)) {
        Ok((result, bridge, advertised)) => tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => Ok(None),
            result = async {
                let managed = bridge.is_some();
                if let Some(parent) = parent {
                    launch.system_guidance = parent.guidance(managed)?;
                    parent.confirm(bridge)?;
                }
                connected(&mut transport, &launch, &events, result, managed, continuity.is_some(), false, budget)
                    .await.map(|session| Some((session, advertised)))
            } => result,
        },
        Err(error) => Err(error),
    };
    match result {
        Ok(Some((session, advertised))) => {
            let recording = (advertised && proof.is_none())
                .then_some(store)
                .flatten()
                .map(|store| (store, reuse::Replay::default()));
            live::drive(
                session, transport, profile, launch, endpoint, table, proof, recording,
            )
            .await
        }
        result => {
            close(transport).await?;
            result.map(drop)
        }
    }
}

type Created<T> = Result<(Value, Option<e_agent_adapter::mcp::McpCandidate<T>>, bool), RpcError>;

async fn bounded_create_session<T>(
    transport: &mut Transport,
    workspace: &str,
    parent: Option<&e_agent_adapter::mcp::ParentMcp<T>>,
    budget: Budget,
) -> Result<Created<T>, RuntimeError> {
    timeout_at(
        budget.deadline().into(),
        create_session(transport, workspace, parent, budget),
    )
    .await
    .map_err(|_| {
        error(
            Kind::Uncertain,
            "Cursor startup deadline exceeded; no input was sent",
        )
    })?
}

fn startup_limit(budget: Budget, stage: StartupStage) -> Duration {
    startup_stage(BACKEND, stage, budget, Instant::now().into_std())
}

async fn create_session<T>(
    transport: &mut Transport,
    wire_workspace: &str,
    parent: Option<&e_agent_adapter::mcp::ParentMcp<T>>,
    budget: Budget,
) -> Result<Created<T>, RuntimeError> {
    let result =
        wire::initialize(transport, startup_limit(budget, StartupStage::Initialize)).await?;
    let bridge = candidate(parent, &result).await?;
    #[allow(unused_mut)]
    let mut params = json!({"cwd":wire_workspace,"mcpServers":servers(&bridge)});
    #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
    if let Some(server) = (result["agentCapabilities"]["mcpCapabilities"]["http"] == true)
        .then(|| e_agent_adapter::acceptance::playwright_acp(std::path::Path::new(wire_workspace)))
        .flatten()
    {
        params["mcpServers"]
            .as_array_mut()
            .expect("ACP MCP list")
            .push(server);
    }
    let created = transport
        .exchange(
            "session/new",
            params,
            startup_limit(budget, StartupStage::Session),
            |_, _| Ok(()),
            refuse,
        )
        .await?;
    // An accepted ACP session alone is not proof Cursor used the server.
    Ok(created.map(|created| {
        (
            created,
            bridge.filter(|b| b.listed()),
            reuse::advertised(&result),
        )
    }))
}

fn http_mcp(init: &Value) -> bool {
    init["agentCapabilities"]["mcpCapabilities"]["http"] == true
}

async fn candidate<T>(
    parent: Option<&e_agent_adapter::mcp::ParentMcp<T>>,
    init: &Value,
) -> Result<Option<e_agent_adapter::mcp::McpCandidate<T>>, RuntimeError> {
    match parent.filter(|_| http_mcp(init)) {
        Some(parent) => parent.candidate().await.map(Some),
        None => Ok(None),
    }
}

fn servers<T>(bridge: &Option<e_agent_adapter::mcp::McpCandidate<T>>) -> Vec<Value> {
    bridge
        .iter()
        .map(|b| e_agent_acp::http_mcp(&b.host_mcp()))
        .collect()
}

#[allow(clippy::too_many_arguments)]
async fn connected(
    transport: &mut Transport,
    launch: &LaunchRequest,
    events: &RuntimeEventSender,
    result: Value,
    managed: bool,
    continuity: bool,
    restored: bool,
    budget: Budget,
) -> Result<Session, RuntimeError> {
    let id = result["sessionId"]
        .as_str()
        .filter(|s| identity(s))
        .ok_or_else(|| error(Kind::Transport, "Cursor returned an invalid ACP session ID"))?
        .to_owned();
    let mut session = Session {
        id,
        catalog: Catalog::parse(&result).ok_or_else(|| {
            error(
                Kind::Unsupported,
                "Cursor did not provide a qualified live ACP model selection",
            )
        })?,
        metadata: None,
        restored,
    };
    if let Some(route) = &launch.initial_route {
        session.route(transport, route, Some(budget)).await?;
    }
    let metadata_limit = startup_limit(budget, StartupStage::Control);
    let id = session.id.clone();
    let mut metadata_update = |method: &str, params: Value| {
        if method == acp::UPDATE {
            if let Some(update) = acp::owned_update::<acp::TolerantUpdates>(&params, &session.id)?
                .filter(|update| update["sessionUpdate"] == "config_option_update")
            {
                session.config_update(update)?;
            }
        }
        Ok(())
    };
    let metadata = if restored {
        reuse::control_call(
            transport,
            &id,
            "cursor/list_available_models",
            json!({}),
            metadata_limit,
            |params| metadata_update(acp::UPDATE, params.clone()),
        )
        .await
        .and_then(wire::model_metadata)
    } else {
        wire::read_metadata(transport, metadata_limit, metadata_update).await
    };
    session.metadata = match metadata {
        Ok(metadata) => Some(metadata),
        Err(err) if err.kind == Kind::Unsupported => None,
        Err(err) => return Err(err),
    };
    let model = session.catalog.selection();
    emit(
        events,
        None,
        AgentEvent::Session(SessionEvent::Attached(AttachedSession {
            protocol_version: Some(1),
            max_frame_bytes: Some(MAX_OUTBOUND_FRAME),
            id: session.id.clone(),
            status: AgentStatus::Idle,
            provider: Some(model.provider),
            model: Some(model.model),
            mode: None,
            title: None,
            workspace: Some(launch.cwd.to_string_lossy().into_owned()),
        })),
    )
    .await?;
    session.models(events, None).await?;
    if continuity {
        events
            .send(
                None,
                RuntimeEventKind::Continuation(reuse::reference(&session.id)),
            )
            .await?;
    }
    events
        .send(
            None,
            RuntimeEventKind::Ready(Capabilities {
                host_tools: if managed {
                    Support::Available {
                        constraints: vec![],
                    }
                } else {
                    Support::Unsupported
                },
                approvals: Support::Available {
                    constraints: vec![
                        "Reviewable one-time command and file decisions during an owned turn"
                            .into(),
                    ],
                },
                ..Capabilities::default()
            }),
        )
        .await?;
    Ok(session)
}

struct Session {
    id: String,
    catalog: Catalog,
    metadata: Option<ModelProvider>,
    restored: bool,
}

struct Prompt {
    id: u64,
    stopping: bool,
    detached: bool,
    pending_end: Option<String>,
    diagnostic: Option<&'static str>,
    original: Option<String>,
    text: String,
    thinking: bool,
    received: usize,
    segment: u64,
    tools: HashMap<String, (ToolInvocation, Option<i64>)>,
    evidence: HashMap<String, e_agent_acp::tool::Evidence>,
}

impl Session {
    async fn route(
        &mut self,
        transport: &mut Transport,
        target: &ModelSelection,
        budget: Option<Budget>,
    ) -> Result<(), RuntimeError> {
        if target.provider != PROVIDER || !self.catalog.contains(&target.model) {
            return Err(error(Kind::Rejected, "Cursor did not advertise that exact model; choose a model from the current catalog"));
        }
        let model_changed = self.catalog.current != target.model;
        if model_changed {
            let next = self
                .set_config(transport, &self.catalog.option, &target.model, budget)
                .await?;
            self.catalog = next
                .filter(|catalog| catalog.current == target.model)
                .ok_or_else(|| {
                    error(
                        Kind::Uncertain,
                        "Cursor returned a different or unverified model; no input was sent",
                    )
                })?;
        }
        if let Some(wanted) = target.reasoning_effort.as_deref() {
            let effort = self.catalog.effort.as_ref().filter(|effort| effort.contains(wanted))
                .ok_or_else(|| error(
                    if model_changed { Kind::Uncertain } else { Kind::Rejected },
                    "Cursor did not advertise that exact reasoning value for the selected model; no input was sent",
                ))?;
            if effort.current != wanted {
                let next = self
                    .set_config(transport, &effort.option, wanted, budget)
                    .await?;
                self.catalog = next.filter(|catalog| {
                    catalog.current == target.model && catalog.current_effort() == Some(wanted)
                }).ok_or_else(|| error(Kind::Uncertain, "Cursor returned a different or unverified reasoning value or model; no input was sent"))?;
            }
        }
        Ok(())
    }

    async fn set_config(
        &self,
        transport: &mut Transport,
        option: &str,
        value: &str,
        budget: Option<Budget>,
    ) -> Result<Option<Catalog>, RuntimeError> {
        let method = "session/set_config_option";
        let params = json!({"sessionId": self.id, "configId":option, "value":value});
        let limit = budget.map_or(CONTROL, |budget| {
            startup_limit(budget, StartupStage::Control)
        });
        let result = if self.restored {
            reuse::control_call(transport, &self.id, method, params, limit, |_| Ok(())).await
        } else {
            wire::exchange(transport, method, params, limit).await
        }
        .map_err(|_| {
            error(
                Kind::Uncertain,
                "Cursor did not confirm the requested route change; no input was sent",
            )
        })?;
        Ok(Catalog::parse(&result))
    }

    async fn models(
        &self,
        out: &RuntimeEventSender,
        op: Option<OperationId>,
    ) -> Result<(), RuntimeError> {
        emit(
            out,
            op,
            AgentEvent::Catalog(self.catalog.event(self.metadata.as_ref())),
        )
        .await
    }

    fn config_update(&mut self, update: &Value) -> Result<(), RuntimeError> {
        self.catalog = Catalog::parse(update).filter(|next| {
            self.catalog.current == next.current
                && self.catalog.current_effort() == next.current_effort()
        }).ok_or_else(|| error(Kind::Uncertain, "Cursor changed its confirmed model or reasoning outside an owned route request; the binding was retired"))?;
        Ok(())
    }
}

fn in_band_failure(text: &str) -> Option<&'static str> {
    // Cursor emits request failures as a dedicated text chunk and can then
    // return end_turn. Never assemble a diagnostic from separate answer chunks.
    let body = text.strip_prefix("\n\n")?;
    if body == "Please sign in to continue" || body.starts_with("Error: [unauthenticated]") {
        return Some(AUTH);
    }
    match body {
        "Upgrade your plan to continue" | "Add a payment method to continue" => Some("Cursor requires a plan or billing change before continuing"),
        "Check your settings to continue" => Some("Cursor rejected the request; check native CLI settings"),
        _ if body.starts_with("Error: [resource_exhausted]") => Some("Cursor reported a quota or rate limit; check native account usage"),
        _ if body.starts_with("Error: ") => Some("Cursor reported a native request failure; check the native CLI's account access and settings"),
        _ => None,
    }
}

impl Prompt {
    fn new(id: u64, text: String) -> Self {
        Self {
            id,
            stopping: false,
            detached: false,
            pending_end: None,
            diagnostic: None,
            original: Some(text),
            text: String::new(),
            thinking: false,
            received: 0,
            segment: 0,
            tools: HashMap::new(),
            evidence: HashMap::new(),
        }
    }

    fn unresolved_tools(&self) -> bool {
        self.tools
            .values()
            .any(|(tool, _)| matches!(tool.state, ActivityState::Running | ActivityState::Waiting))
    }

    fn closed(&self, id: &str) -> bool {
        self.tools.get(id).is_some_and(|(tool, _)| {
            !matches!(tool.state, ActivityState::Running | ActivityState::Waiting)
        })
    }

    fn push_chunk(
        &mut self,
        facts: &mut Vec<TimelineFact>,
        mut text: &str,
        thinking: bool,
    ) -> Result<(), RuntimeError> {
        if self.thinking != thinking {
            self.close_segment(facts);
            self.thinking = thinking;
        }
        self.received = self.received.saturating_add(text.len());
        if self.received > MAX_TURN_TEXT {
            self.close_segment(facts);
            return Err(error(Kind::Uncertain, "Cursor turn output exceeded the display bound; the response is incomplete and was not retried"));
        }
        while !text.is_empty() {
            let end = text.floor_char_boundary((SEGMENT_BYTES - self.text.len()).min(text.len()));
            if end == 0 {
                self.close_segment(facts);
                continue;
            }
            let (part, rest) = text.split_at(end);
            self.text.push_str(part);
            let (answer, reasoning) = if thinking { ("", part) } else { (part, "") };
            facts.push(TimelineFact::AssistantChunk {
                text: answer.into(),
                reasoning: reasoning.into(),
                turn: Some(self.id),
                step: Some(self.segment),
                usage: None,
            });
            text = rest;
        }
        Ok(())
    }

    fn close_segment(&mut self, facts: &mut Vec<TimelineFact>) {
        if self.text.is_empty() {
            return;
        }
        let step = self.segment;
        self.segment += 1;
        let body = std::mem::take(&mut self.text);
        let (text, reasoning) = if self.thinking {
            (String::new(), body)
        } else {
            (body, String::new())
        };
        facts.push(TimelineFact::AssistantMessage {
            saved_sequence: None,
            text,
            reasoning,
            content: Vec::new(),
            turn: Some(self.id),
            step: Some(step),
            usage: None,
        });
    }

    fn push_tool(
        &mut self,
        facts: &mut Vec<TimelineFact>,
        update: &Value,
    ) -> Result<(), RuntimeError> {
        let native_id = tools::call_id(&update["toolCallId"]).ok_or_else(|| {
            error(
                Kind::Uncertain,
                "Cursor returned an invalid tool call identity",
            )
        })?;
        let previous = self.tools.get(native_id);
        let exit_code = e_agent_acp::tool::exit_code(update, previous.and_then(|(_, code)| *code));
        let state = match update["status"].as_str() {
            Some("completed") if exit_code.is_some_and(|code| code != 0) => ActivityState::Failure,
            Some("completed") => ActivityState::Success,
            Some("failed") => ActivityState::Failure,
            Some("cancelled") => ActivityState::Cancelled,
            Some("pending") => ActivityState::Waiting,
            Some("in_progress") => ActivityState::Running,
            _ => previous.map_or(ActivityState::Waiting, |(tool, _)| tool.state),
        };
        let in_flight = |state| matches!(state, ActivityState::Running | ActivityState::Waiting);
        if let Some((tool, code)) = self.tools.get_mut(native_id) {
            if in_flight(tool.state) {
                *code = exit_code;
                let next = e_agent_acp::tool::classification(update, Some(&tool.call));
                if tool.call != next {
                    tool.call = next;
                    facts.push(tool.clone().fact());
                }
            }
            if tool.state == state {
                return Ok(());
            }
            if !in_flight(tool.state) {
                return Err(error(
                    Kind::Uncertain,
                    "Cursor changed a finalized tool's state",
                ));
            }
            tool.state = state;
            let fact = if in_flight(state) {
                tool.clone().fact()
            } else {
                tools::result(tool.id.clone(), state, exit_code)
            };
            facts.push(fact);
            return Ok(());
        }
        if self.tools.len() == TOOL_LIMIT {
            return Err(error(
                Kind::Uncertain,
                "Cursor exceeded the bounded tool call ledger",
            ));
        }
        let id = format!("cursor-{}-tool-{}", self.id, self.tools.len() + 1);
        let mut tool = e_agent_acp::tool::classification(update, None).invoke(id.clone(), state);
        self.tools
            .insert(native_id.into(), (tool.clone(), exit_code));
        self.close_segment(facts);
        if !in_flight(state) {
            tool.state = ActivityState::Waiting;
        }
        facts.push(tool.fact());
        if !in_flight(state) {
            facts.push(tools::result(id, state, exit_code));
        }
        Ok(())
    }
}

async fn emit(
    out: &RuntimeEventSender,
    op: Option<OperationId>,
    event: AgentEvent,
) -> Result<(), RuntimeError> {
    out.send(op, RuntimeEventKind::Agent(event)).await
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
