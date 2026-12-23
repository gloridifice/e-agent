pub(super) mod live;

use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use e_agent_kernel::timing::{startup_budget, startup_stage, Budget, PromptClock, StartupStage};
use e_runtime::{
    agent::{
        ActivityState, AgentStatus, AttachedSession, InteractionEvent, MessageSource,
        ModelProvider, ModelSelection, SessionEvent, TimelineEvent, TimelineFact, TimelineRecord,
    },
    delegation_guidance::acp_prompt_with_instructions,
    tool_observation::{ToolCall, ToolInvocation},
    AgentEvent, AgentRequest, ApprovalDecision, ApprovalKey, BackendId, Capabilities,
    LaunchRequest, OperationId, RuntimeCommand, RuntimeEndpoint, RuntimeError,
    RuntimeErrorKind as Kind, RuntimeEventKind, RuntimeEventSender, Support,
};
use serde_json::{json, Value};
use tokio::{
    sync::oneshot,
    time::{timeout_at, Instant},
};

use e_agent_acp::{
    permission::Acp, session as acp, Frame, RpcError, Transport, MAX_OUTBOUND_FRAME,
};

use super::{
    catalog::Catalog,
    close, error, identity, setup, spawn, tools, trust,
    wire::{self, refuse, setup_error, CONTROL},
    Profile, Retry, AUTH, PROVIDER,
};

const BACKEND: BackendId = BackendId::Cursor;
pub const MAX_PROMPT_TEXT: usize = 1024 * 1024;
const SEGMENT_BYTES: usize = 256 * 1024;
const MAX_TURN_TEXT: usize = 8 * SEGMENT_BYTES;
const TOOL_LIMIT: usize = 256;

pub(super) enum Endpoint {
    Legacy(RuntimeEndpoint),
    Dispatch(
        e_runtime::DispatchEndpoint,
        Arc<e_agent_adapter::dispatch::Features<live::Cursor>>,
    ),
}

pub(super) async fn run<T>(
    executable: Option<PathBuf>,
    mut launch: LaunchRequest,
    review: oneshot::Sender<Retry>,
    endpoint: Endpoint,
    parent: Option<e_agent_adapter::mcp::ParentMcp<T>>,
) -> Result<(), RuntimeError> {
    let (events, mut shutdown) = match &endpoint {
        Endpoint::Legacy(ep) => (ep.events.clone(), ep.shutdown.clone()),
        Endpoint::Dispatch(ep, _) => (ep.events.clone(), ep.shutdown.clone()),
    };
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
    let mut transport = spawn(launcher.command(&launch.cwd, false, &profile))?;
    let workspace = launch.cwd.to_str().expect("validated workspace");
    let wire_workspace = trust::native_path(workspace);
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
        Ok((result, bridge)) => tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => Ok(None),
            result = async {
                let managed = bridge.is_some();
                if let Some(parent) = parent {
                    launch.system_guidance = parent.guidance(managed)?;
                    parent.confirm(bridge)?;
                }
                connected(&mut transport, &launch, &events, result, managed, budget).await.map(Some)
            } => result,
        },
        Err(error) => Err(error),
    };
    match (result, endpoint) {
        (Ok(Some(session)), Endpoint::Dispatch(endpoint, table)) => {
            live::drive(session, transport, profile, launch, endpoint, table, proof).await
        }
        (Ok(Some(mut session)), Endpoint::Legacy(mut endpoint)) => {
            drop(proof);
            let result = tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => Ok(()),
                result = session.events(&mut transport, &mut endpoint, &launch.system_guidance) => result,
            };
            close(transport).await?;
            result
        }
        (result, _) => {
            close(transport).await?;
            result.map(drop)
        }
    }
}

type Created<T> = Result<(Value, Option<e_agent_adapter::mcp::McpCandidate<T>>), RpcError>;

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
    let bridge = match parent {
        Some(parent) if result["agentCapabilities"]["mcpCapabilities"]["http"] == true => {
            Some(parent.candidate().await?)
        }
        _ => None,
    };
    let servers: Vec<_> = bridge
        .iter()
        .map(|b| e_agent_acp::http_mcp(&b.host_mcp()))
        .collect();
    let created = transport
        .exchange(
            "session/new",
            json!({"cwd":wire_workspace,"mcpServers":servers}),
            startup_limit(budget, StartupStage::Session),
            |_, _| Ok(()),
            refuse,
        )
        .await?;
    // An accepted ACP session alone is not proof Cursor used the server.
    Ok(created.map(|result| (result, bridge.filter(|b| b.listed()))))
}

async fn connected(
    transport: &mut Transport,
    launch: &LaunchRequest,
    events: &RuntimeEventSender,
    result: Value,
    managed: bool,
    budget: Budget,
) -> Result<Session, RuntimeError> {
    let id = result["sessionId"]
        .as_str()
        .filter(|s| identity(s))
        .ok_or_else(|| {
            error(
                Kind::Transport,
                "Cursor returned an invalid fresh ACP session ID",
            )
        })?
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
        turn: None,
        decisions: Default::default(),
        requests: Default::default(),
        decision_seq: 0,
        guidance: !launch.system_guidance.is_empty(),
    };
    if let Some(route) = &launch.initial_route {
        session.route(transport, route, Some(budget)).await?;
    }
    session.metadata = match wire::read_metadata(
        transport,
        startup_limit(budget, StartupStage::Control),
        |method, params| {
            if method == acp::UPDATE {
                if let Some(update) =
                    acp::owned_update::<acp::TolerantUpdates>(&params, &session.id)?
                        .filter(|update| update["sessionUpdate"] == "config_option_update")
                {
                    session.config_update(update)?;
                }
            }
            Ok(())
        },
    )
    .await
    {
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
    turn: Option<Prompt>,
    decisions: std::collections::VecDeque<Decision>,
    requests: std::collections::HashSet<Value>,
    decision_seq: u64,
    guidance: bool,
}

struct Decision {
    request: Value,
    review: tools::Review,
}

struct Prompt {
    id: u64,
    operation: OperationId,
    clock: PromptClock,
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
    async fn events(
        &mut self,
        transport: &mut Transport,
        endpoint: &mut RuntimeEndpoint,
        guidance: &[String],
    ) -> Result<(), RuntimeError> {
        let out = &endpoint.events;
        loop {
            let deadline = self.turn.as_ref().and_then(|p| p.clock.deadline());
            tokio::select! {
                _ = e_runtime::wait_for_deadline(deadline) => {
                    let message = self.turn.as_ref().and_then(|turn| turn.diagnostic)
                        .unwrap_or("Cursor did not confirm prompt settlement before the deadline; the input was not replayed");
                    return Err(error(Kind::Uncertain, message));
                }
                frame = transport.recv() => match frame? {
                    Frame::Reply { id, result } => self.reply(transport, out, id, result).await?,
                    Frame::Notification { method, params } => self.notification(transport, out, &method, params).await?,
                    Frame::Call { id, method, params } => self.call(transport, out, id, &method, params).await?,
                },
                command = endpoint.commands.recv() => {
                    let Some(command) = command else { return Ok(()) };
                    let op = command.operation;
                    let result = match command.command {
                        RuntimeCommand::Agent(AgentRequest::Input { prompt }) if self.turn.is_none() => {
                            match prompt.plain_text().filter(|s| !s.trim().is_empty() && s.len() <= MAX_PROMPT_TEXT) {
                                Some(text) => self.prompt(transport, out, op, text, guidance).await,
                                None => Err(error(Kind::Rejected, "Cursor requires one nonempty bounded text prompt")),
                            }
                        }
                        RuntimeCommand::Agent(AgentRequest::Interrupt) => self.cancel(transport, out).await,
                        RuntimeCommand::Agent(AgentRequest::DecideApproval { key, decision }) => self.decide(transport, out, &key, decision).await,
                        RuntimeCommand::Agent(AgentRequest::ModelGet) => self.models(out, Some(op)).await,
                        RuntimeCommand::Agent(AgentRequest::ModelSet { provider, model, reasoning_effort }) if self.turn.is_none() => {
                            match self.route(transport, &ModelSelection { provider, model, reasoning_effort }, None).await {
                                Ok(()) => self.models(out, Some(op)).await,
                                Err(err) => Err(err),
                            }
                        }
                        _ => Err(error(Kind::Unsupported, "This operation is not supported on the current Cursor binding")),
                    };
                    if let Err(err) = result {
                        if matches!(err.kind, Kind::Transport | Kind::Uncertain | Kind::Cancelled) { return Err(err); }
                        out.send(Some(op), RuntimeEventKind::Error(err)).await?;
                    }
                }
            }
        }
    }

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
        let result = wire::exchange(
            transport,
            "session/set_config_option",
            json!({"sessionId": self.id, "configId":option, "value":value}),
            budget.map_or(CONTROL, |budget| {
                startup_limit(budget, StartupStage::Control)
            }),
        )
        .await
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

    async fn prompt(
        &mut self,
        transport: &mut Transport,
        out: &RuntimeEventSender,
        operation: OperationId,
        text: &str,
        guidance: &[String],
    ) -> Result<(), RuntimeError> {
        let wire = if self.guidance {
            acp_prompt_with_instructions(text, guidance, false).0
        } else {
            text.to_owned()
        };
        let id = transport
            .prompt(&self.id, vec![acp::text_block(wire)])
            .await?;
        self.requests.clear();
        self.turn = Some(Prompt::new(id, operation, text.into()));
        interaction(
            out,
            operation,
            InteractionEvent::PromptDispatched {
                record_id: None,
                request_id: id.to_string(),
                session_id: self.id.clone(),
            },
        )
        .await?;
        status(out, Some(operation), AgentStatus::Running).await
    }

    async fn admit(&mut self, out: &RuntimeEventSender) -> Result<(), RuntimeError> {
        let Some(p) = self.turn.as_mut() else {
            return Ok(());
        };
        let Some(text) = p.original.take() else {
            return Ok(());
        };
        self.guidance = false;
        interaction(
            out,
            p.operation,
            InteractionEvent::PromptAdmission {
                request_id: p.id.to_string(),
                session_id: self.id.clone(),
                expects_run: true,
            },
        )
        .await?;
        timeline(
            out,
            p.operation,
            TimelineFact::UserMessage {
                text,
                source_kind: Some("user".into()),
                content: Vec::new(),
                source: MessageSource::default(),
            },
        )
        .await?;
        timeline(out, p.operation, TimelineFact::RunStarted).await?;
        timeline(out, p.operation, TimelineFact::TurnStart).await
    }

    async fn reply(
        &mut self,
        transport: &mut Transport,
        out: &RuntimeEventSender,
        id: u64,
        reply: Result<Value, RpcError>,
    ) -> Result<(), RuntimeError> {
        let p = self
            .turn
            .as_ref()
            .filter(|p| p.id == id)
            .ok_or_else(|| error(Kind::Transport, "Unexpected Cursor ACP reply ID"))?;
        let op = p.operation;
        let reason = match reply {
            Ok(value) => value["stopReason"].as_str().map(str::to_owned),
            Err(rpc)
                if matches!(rpc.code, -32000 | -32601 | -32602)
                    && p.original.is_some()
                    && !p.clock.stopping() =>
            {
                let err = if rpc.code == -32000 {
                    error(Kind::Rejected, AUTH)
                } else {
                    error(Kind::Rejected, "Cursor refused the ACP prompt")
                };
                self.turn = None;
                out.send(Some(op), RuntimeEventKind::Error(err)).await?;
                return status(out, Some(op), AgentStatus::Idle).await;
            }
            Err(_) => None,
        };
        if reason.as_deref() == Some("cancelled") && p.original.is_some() {
            return Err(error(
                Kind::Uncertain,
                "Cursor cancelled before confirming prompt admission; input was not replayed",
            ));
        }
        let settled = self.decisions.is_empty()
            && p.tools.values().all(|(tool, _)| {
                !matches!(tool.state, ActivityState::Running | ActivityState::Waiting)
            })
            && match reason.as_deref() {
                Some("cancelled") => true,
                Some("end_turn" | "max_tokens" | "max_turn_requests" | "refusal") => {
                    !p.clock.stopping()
                }
                _ => false,
            };
        self.withdraw(transport, out, None).await?;
        if !settled {
            if let Some(p) = self.turn.as_mut().filter(|p| p.original.is_none()) {
                p.finish_segment(out).await?;
            }
            return Err(error(Kind::Uncertain, "Cursor returned without confirming settlement of the prompt, cancellation, or its tools; the input was not replayed"));
        }
        self.admit(out).await?;
        let mut p = self.turn.take().expect("correlated prompt");
        p.finish_segment(out).await?;
        let failure = p
            .diagnostic
            .filter(|_| reason.as_deref() != Some("cancelled"));
        timeline(
            out,
            op,
            TimelineFact::TurnEnd {
                reason: if failure.is_some() {
                    Some("error".into())
                } else {
                    reason
                },
                error_message: failure.map(str::to_owned),
                error_code: None,
            },
        )
        .await?;
        timeline(out, op, TimelineFact::RunFinished).await?;
        interaction(
            out,
            op,
            InteractionEvent::PromptSettlement {
                request_id: id.to_string(),
                session_id: self.id.clone(),
                confirmed: true,
            },
        )
        .await?;
        status(out, Some(op), AgentStatus::Idle).await
    }

    async fn cancel(
        &mut self,
        transport: &mut Transport,
        out: &RuntimeEventSender,
    ) -> Result<(), RuntimeError> {
        let p = self
            .turn
            .as_mut()
            .ok_or_else(|| error(Kind::Rejected, "No uncancelled Cursor prompt is pending"))?;
        if !p.clock.request_stop(BACKEND, Instant::now().into_std()) {
            return Err(error(
                Kind::Rejected,
                "No uncancelled Cursor prompt is pending",
            ));
        }
        transport.cancel_prompt(&self.id).await?;
        self.withdraw(transport, out, None).await
    }

    async fn call(
        &mut self,
        transport: &mut Transport,
        out: &RuntimeEventSender,
        id: Value,
        method: &str,
        params: Value,
    ) -> Result<(), RuntimeError> {
        if self.decisions.iter().any(|d| d.request == id) {
            return Err(error(
                Kind::Uncertain,
                "Cursor repeated a pending ACP callback identity",
            ));
        }
        if method == "session/request_permission"
            && (self.requests.len() >= 4096 || !self.requests.insert(id.clone()))
        {
            return Err(error(
                Kind::Uncertain,
                "Repeated or excessive Cursor permission identity",
            ));
        }
        if method != "session/request_permission"
            || params["sessionId"].as_str() != Some(&self.id)
            || self
                .turn
                .as_ref()
                .is_none_or(|p| p.clock.stopping() || p.diagnostic.is_some())
        {
            return transport.send(&refuse(id, method, params)).await;
        }
        self.admit(out).await?;
        let tool = &params["toolCall"];
        let conflict = if let Some(tool_id) = tools::call_id(&tool["toolCallId"]) {
            if self.decisions.iter().any(|d| d.review.tool_id == tool_id) {
                return transport.send(&tools::permission(id, None)).await;
            }
            let p = self.turn.as_mut().expect("owned permission");
            if !p.evidence.contains_key(tool_id) && p.evidence.len() >= TOOL_LIMIT {
                return transport.send(&tools::permission(id, None)).await;
            }
            !tools::observe(p.evidence.entry(tool_id.into()).or_default(), tool)
        } else {
            false
        };
        let key = self.approval_key(out)?;
        let p = self.turn.as_ref().expect("owned permission");
        let review = if self.decisions.len() >= 32 {
            Err("the Cursor permission queue is full")
        } else {
            match tools::review(key, &params, conflict) {
                Ok(review) if p.closed(&review.tool_id) => Err("the Cursor tool already ended"),
                Ok(review)
                    if p.evidence
                        .get(&review.tool_id)
                        .is_some_and(|seen| seen.consent) =>
                {
                    Err("unsupported Cursor interaction")
                }
                result => result,
            }
        };
        let mut review = match review {
            Ok(review) => review,
            Err(reason) => {
                transport.send(&tools::permission(id, None)).await?;
                return interaction(
                    out,
                    p.operation,
                    e_agent_adapter::permission::review_declined(reason),
                )
                .await;
            }
        };
        use e_agent_acp::permission::{AcpCall, Handler};
        if review.full_only.is_none() {
            let exact = tool["rawInput"]["cwd"]
                .as_str()
                .is_some_and(|cwd| std::path::Path::new(cwd).is_absolute())
                && tool["rawInput"]["command"].is_string()
                && tool["_meta"].is_null()
                && tool["name"].is_null()
                && params["_meta"].is_null()
                && !p
                    .tools
                    .get(&review.tool_id)
                    .is_some_and(|(t, _)| matches!(t.call, ToolCall::Custom { .. }));
            let operation = Acp.operation(AcpCall {
                kind: tool["kind"].as_str(),
                command: tool["rawInput"]["command"]
                    .as_str()
                    .or_else(|| tool["title"].as_str().and_then(tools::unquote)),
                mcp: Acp::mcp(tool),
                exact,
            });
            review.fields.automation = Some(operation.unwrap_or(e_runtime::ToolOperation::Native));
        }
        self.decisions.push_back(Decision {
            request: id,
            review,
        });
        if self.decisions.len() == 1 {
            self.publish_front(out).await?;
        }
        Ok(())
    }

    fn approval_key(&mut self, out: &RuntimeEventSender) -> Result<ApprovalKey, RuntimeError> {
        self.decision_seq = self
            .decision_seq
            .checked_add(1)
            .ok_or_else(|| error(Kind::Transport, "Cursor decision identity limit"))?;
        Ok(ApprovalKey {
            binding: out.binding(),
            request_id: format!("cursor-{}", self.decision_seq),
        })
    }

    async fn publish_front(&self, out: &RuntimeEventSender) -> Result<(), RuntimeError> {
        if let (Some(p), Some(d)) = (&self.turn, self.decisions.front()) {
            let review = &d.review;
            interaction(
                out,
                p.operation,
                InteractionEvent::Approval {
                    id: review.fields.key.request_id.clone(),
                    capability: review.capability.clone(),
                    label: review.label.into(),
                    reason: "Cursor requests one-time permission".into(),
                    review: Some(review.fields.clone()),
                },
            )
            .await?;
        }
        Ok(())
    }

    async fn restrict_review(
        &mut self,
        out: &RuntimeEventSender,
        tool: &str,
    ) -> Result<(), RuntimeError> {
        let Some(index) = self.decisions.iter().position(|decision| {
            decision.review.tool_id == tool && decision.review.full_only.is_none()
        }) else {
            return Ok(());
        };
        let key = self.approval_key(out)?;
        let old_key = self.decisions[index].review.restrict_to_full(key);
        if index == 0 {
            self.withdrawn(out, old_key).await?;
            self.publish_front(out).await?;
        }
        Ok(())
    }

    async fn withdraw(
        &mut self,
        transport: &mut Transport,
        out: &RuntimeEventSender,
        native_id: Option<&Value>,
    ) -> Result<(), RuntimeError> {
        self.withdraw_matching(transport, out, |d| {
            native_id.is_none_or(|id| id == &d.request)
        })
        .await
    }

    async fn withdraw_matching(
        &mut self,
        transport: &mut Transport,
        out: &RuntimeEventSender,
        matches: impl Fn(&Decision) -> bool,
    ) -> Result<(), RuntimeError> {
        let visible = self
            .decisions
            .front()
            .filter(|d| matches(d))
            .map(|d| d.review.fields.key.clone());
        while let Some(index) = self.decisions.iter().position(&matches) {
            let d = self.decisions.remove(index).expect("matched decision");
            transport.send(&tools::permission(d.request, None)).await?;
        }
        if let Some(key) = visible {
            self.withdrawn(out, key).await?;
            self.publish_front(out).await?;
        }
        Ok(())
    }

    async fn withdrawn(
        &self,
        out: &RuntimeEventSender,
        key: ApprovalKey,
    ) -> Result<(), RuntimeError> {
        let op = self.turn.as_ref().map(|p| p.operation);
        emit(
            out,
            op,
            AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key }),
        )
        .await
    }

    async fn decide(
        &mut self,
        transport: &mut Transport,
        out: &RuntimeEventSender,
        key: &ApprovalKey,
        decision: ApprovalDecision,
    ) -> Result<(), RuntimeError> {
        if self.decisions.front().is_none_or(|d| {
            d.review.fields.key != *key
                || self
                    .turn
                    .as_ref()
                    .is_none_or(|p| p.clock.stopping() || p.closed(&d.review.tool_id))
        }) {
            return Err(error(
                Kind::Rejected,
                "Cursor approval request is no longer active",
            ));
        }
        let d = self.decisions.pop_front().expect("matched decision");
        let declined = d
            .review
            .full_only
            .filter(|_| decision == ApprovalDecision::Deny);
        let choice = match decision {
            ApprovalDecision::Approve => Some(d.review.allow.as_str()),
            ApprovalDecision::Deny if declined.is_some() => None,
            ApprovalDecision::Deny => d.review.deny.as_deref(),
        };
        transport
            .send(&tools::permission(d.request, choice))
            .await?;
        self.withdrawn(out, d.review.fields.key).await?;
        if let Some(reason) = declined {
            interaction(
                out,
                self.turn.as_ref().unwrap().operation,
                e_agent_adapter::permission::review_declined(reason),
            )
            .await?;
        }
        self.publish_front(out).await
    }

    fn config_update(&mut self, update: &Value) -> Result<(), RuntimeError> {
        self.catalog = Catalog::parse(update).filter(|next| {
            self.catalog.current == next.current
                && self.catalog.current_effort() == next.current_effort()
        }).ok_or_else(|| error(Kind::Uncertain, "Cursor changed its confirmed model or reasoning outside an owned route request; the binding was retired"))?;
        Ok(())
    }

    async fn notification(
        &mut self,
        transport: &mut Transport,
        out: &RuntimeEventSender,
        method: &str,
        params: Value,
    ) -> Result<(), RuntimeError> {
        if method == "$/cancelRequest" {
            if let Some(id) = params.get("id") {
                self.withdraw(transport, out, Some(id)).await?;
            }
            return Ok(());
        }
        if method != acp::UPDATE {
            return Ok(());
        }
        let Some(update) = acp::owned_update::<acp::TolerantUpdates>(&params, &self.id)? else {
            return Ok(());
        };
        match update["sessionUpdate"].as_str() {
            Some("config_option_update") => {
                self.config_update(update)?;
                self.models(out, None).await?;
            }
            Some(
                "agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update",
            ) => {
                if self.turn.is_none() {
                    return Err(error(
                        Kind::Uncertain,
                        "Cursor emitted prompt work outside the owned turn",
                    ));
                }
                let thinking = update["sessionUpdate"] == "agent_thought_chunk";
                if thinking || update["sessionUpdate"] == "agent_message_chunk" {
                    if let Some(text) = acp::text(&update["content"]) {
                        if text.is_empty()
                            || (thinking && self.turn.as_ref().is_some_and(|p| p.clock.stopping()))
                        {
                            return Ok(());
                        }
                        if let Some(failure) = in_band_failure(text).filter(|_| !thinking) {
                            let turn = self.turn.as_mut().expect("owned update");
                            turn.finish_segment(out).await?;
                            turn.diagnostic.get_or_insert(failure);
                            turn.clock
                                .expedite_settlement(BACKEND, Instant::now().into_std());
                            self.withdraw(transport, out, None).await?;
                            return Ok(());
                        }
                        if self.turn.as_ref().is_some_and(|p| p.diagnostic.is_some()) {
                            return Ok(());
                        }
                        self.admit(out).await?;
                        self.turn
                            .as_mut()
                            .expect("owned update")
                            .chunk(out, text, thinking)
                            .await?;
                    }
                } else {
                    if let Some(id) = tools::call_id(&update["toolCallId"]) {
                        let turn = self.turn.as_mut().expect("owned update");
                        let evidence = turn.evidence.entry(id.into()).or_default();
                        let consistent = tools::observe(evidence, update);
                        if evidence.consent
                            || matches!(
                                update["status"].as_str(),
                                Some("completed" | "failed" | "cancelled")
                            )
                        {
                            self.withdraw_matching(transport, out, |d| d.review.tool_id == id)
                                .await?;
                        } else if !consistent {
                            self.restrict_review(out, id).await?;
                        }
                    }
                    self.admit(out).await?;
                    self.turn
                        .as_mut()
                        .expect("owned update")
                        .tool(out, update)
                        .await?;
                }
            }
            _ => (),
        }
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
    fn new(id: u64, operation: OperationId, text: String) -> Self {
        Self {
            id,
            operation,
            clock: PromptClock::new(BACKEND, Instant::now().into_std()),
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

    fn closed(&self, id: &str) -> bool {
        self.tools.get(id).is_some_and(|(tool, _)| {
            !matches!(tool.state, ActivityState::Running | ActivityState::Waiting)
        })
    }

    async fn chunk(
        &mut self,
        out: &RuntimeEventSender,
        text: &str,
        thinking: bool,
    ) -> Result<(), RuntimeError> {
        let mut facts = Vec::new();
        self.push_chunk(&mut facts, text, thinking)?;
        self.publish(out, facts).await
    }

    async fn publish(
        &self,
        out: &RuntimeEventSender,
        facts: Vec<TimelineFact>,
    ) -> Result<(), RuntimeError> {
        for fact in facts {
            timeline(out, self.operation, fact).await?;
        }
        Ok(())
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

    async fn finish_segment(&mut self, out: &RuntimeEventSender) -> Result<(), RuntimeError> {
        let mut facts = Vec::new();
        self.close_segment(&mut facts);
        self.publish(out, facts).await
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

    async fn tool(&mut self, out: &RuntimeEventSender, update: &Value) -> Result<(), RuntimeError> {
        let mut facts = Vec::new();
        self.push_tool(&mut facts, update)?;
        self.publish(out, facts).await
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
        if update["rawOutput"]["isBackground"] == true || update["status"] == "disconnected" {
            return Err(error(
                Kind::Uncertain,
                "Cursor reported detached tool work; settlement cannot be confirmed",
            ));
        }
        let previous = self.tools.get(native_id);
        let exit_code = e_agent_acp::tool::exit_code(update, previous.and_then(|(_, code)| *code));
        let state = match update["status"].as_str() {
            Some("completed") if exit_code.is_some_and(|code| code != 0) => ActivityState::Failure,
            Some("completed") => ActivityState::Success,
            Some("failed") => ActivityState::Failure,
            Some("cancelled") => ActivityState::Cancelled,
            Some("pending") => ActivityState::Waiting,
            Some("in_progress") => ActivityState::Running,
            None => previous.map_or(ActivityState::Waiting, |(tool, _)| tool.state),
            Some(_) => {
                return Err(error(
                    Kind::Uncertain,
                    "Cursor returned an unrecognized tool state",
                ))
            }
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
            tool.state = ActivityState::Running;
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
async fn interaction(
    out: &RuntimeEventSender,
    op: OperationId,
    event: InteractionEvent,
) -> Result<(), RuntimeError> {
    emit(out, Some(op), AgentEvent::Interaction(event)).await
}
async fn timeline(
    out: &RuntimeEventSender,
    op: OperationId,
    fact: TimelineFact,
) -> Result<(), RuntimeError> {
    emit(out, Some(op), timeline_event(fact)).await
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
async fn status(
    out: &RuntimeEventSender,
    op: Option<OperationId>,
    status: AgentStatus,
) -> Result<(), RuntimeError> {
    emit(out, op, AgentEvent::Session(SessionEvent::Status(status))).await
}
