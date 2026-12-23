use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
};

use e_agent_kernel::steering::SteeringLease;
use e_agent_kernel::timing::{startup_budget, Budget, StopClock, CODEX_RETRY_LIMIT};
use e_runtime::{
    agent::*, delegation_guidance::codex_additional_context, AgentRequest, ApprovalField,
    ApprovalKey, BackendId, Capabilities, CommandEnvelope, HistoryExportRequest, LaunchRequest,
    NativeCompaction, NativeContinuation, OperationId, PromptInput, PromptPart, RuntimeCommand,
    RuntimeEndpoint, RuntimeError, RuntimeErrorKind::*, RuntimeEventKind, RuntimeEventSender,
    Support,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::time::{timeout, timeout_at, Duration, Instant};

use super::{
    catalog, history,
    interaction::{self, Kind, Pending},
    policy::Sandbox,
    process,
    protocol::{
        self, Delta, Page, ScopedItem, ScopedTurn, Thread, ThreadReply, ThreadStatus, Turn,
        TurnReply, TurnStatus,
    },
    same_workspace,
    wire::{decode_value, fault, rejection, Frame, Id, Wire, MAX_OUTBOUND_FRAME, RPC_TIMEOUT},
};

pub(super) mod dispatch;
mod steering;

fn compaction_item(item: &Value) -> Option<&str> {
    (item["type"] == "contextCompaction")
        .then(|| item["id"].as_str())
        .flatten()
        .filter(|id| protocol::valid_id(id))
}

const MAX_ITEMS: usize = 512;
const RETIRED_TURNS: usize = 32;
const MAX_BUFFERED_TOOLS: usize = 16;
const TOOL_TAIL_BYTES: usize = 32 * 1024;

pub(crate) async fn run(
    executable: Option<PathBuf>,
    command_approvals: bool,
    shared_steering: bool,
    delegated_child: bool,
    launch: LaunchRequest,
    mut endpoint: RuntimeEndpoint,
    main_stop: e_runtime::MainStopReceiver,
) -> Result<(), RuntimeError> {
    if *endpoint.shutdown.borrow() {
        return Ok(());
    }
    let executable = executable.or_else(process::discover).ok_or_else(|| {
        RuntimeError::new(
            Unsupported,
            "Native Codex CLI was not found; configure an absolute executable path",
        )
    })?;
    let mut wire = Wire::spawn(&executable, &launch.cwd)?;
    let mut actor = Actor::new(endpoint.events.clone(), command_approvals, shared_steering);
    let result = tokio::select! {
        biased;
        _ = endpoint.shutdown.wait_for(|stop| *stop) => Ok(()),
        result = actor.run(&mut wire, &launch, delegated_child, &mut endpoint.commands, main_stop) => result,
    };
    let unsettled = actor
        .active
        .as_ref()
        .is_some_and(|active| active.completed.is_none());
    let result = match result {
        Ok(()) if unsettled => Err(uncertain(
            "Codex shut down before the active turn could be resolved",
        )),
        Err(e) if unsettled && e.kind != Uncertain => Err(uncertain(
            "Codex stopped before the admitted or pending turn could be reconciled",
        )),
        Err(e) if e.kind == Cancelled => Ok(()),
        result => result,
    };
    let cleanup = wire.shutdown().await;
    cleanup.and(result)
}

struct Actor {
    output: RuntimeEventSender,
    thread: String,
    cwd: String,
    current: Option<ModelSelection>,
    models: Vec<ModelProvider>,
    active: Option<Active>,
    interrupt: Option<InterruptRpc>,
    steer: Option<SteerRpc>,
    shared_steering: bool,
    pending: Option<Pending>,
    waiting: VecDeque<(Pending, InteractionEvent)>,
    managed_full: bool,
    native_auto: bool,
    local_environment: bool,
    sandbox: Option<Sandbox>,
    system_guidance: Vec<String>,
    requests: std::collections::HashSet<Id>,
    managed: Option<(e_runtime::LivePermissions, bool)>,
    next_interaction: u64,
    command_approvals: bool,
    retired_turns: VecDeque<String>,
    next_turn: u32,
}

struct Active {
    operation: OperationId,
    turn: u64,
    rpc: Option<(Id, Instant)>,
    id: Option<String>,
    started: bool,
    steering_available: bool,
    deferred_interrupt: Option<OperationId>,
    completed: Option<TurnStatus>,
    retry: RetryState,
    items: HashMap<String, Item>,
    output: HashMap<String, (String, bool)>,
    file_reviews: HashMap<String, Vec<ApprovalField>>,
}

#[derive(Default)]
struct RetryState {
    episode: u64,
    attempt: u64,
    active: bool,
    budget: Option<Budget>,
    final_reason: Option<String>,
}

struct Item {
    step: u64,
    state: ItemState,
    tool: Option<e_runtime::tool_observation::ToolInvocation>,
    compaction: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemState {
    Observed,
    Started,
    Completed,
}

impl Active {
    fn retry_id(&self) -> String {
        format!("model-retry:{}:{}", self.turn, self.retry.episode)
    }

    fn item(&mut self, id: &str) -> Result<&mut Item, RuntimeError> {
        item_entry(&mut self.items, id)
    }
}

struct SteerRpc {
    id: Id,
    lease: SteeringLease,
    write: e_agent_adapter::writer::WriteLease,
    text: String,
    deadline: Instant,
}

struct InterruptRpc {
    id: Option<Id>,
    operation: OperationId,
    clock: StopClock,
}

#[derive(Deserialize)]
struct ThreadRead {
    thread: Thread,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resolved {
    thread_id: String,
    request_id: Id,
}

impl Actor {
    fn new(output: RuntimeEventSender, command_approvals: bool, shared_steering: bool) -> Self {
        Self {
            output,
            thread: String::new(),
            cwd: String::new(),
            current: None,
            models: Vec::new(),
            active: None,
            interrupt: None,
            steer: None,
            shared_steering,
            pending: None,
            waiting: VecDeque::new(),
            managed_full: false,
            native_auto: false,
            local_environment: false,
            sandbox: None,
            system_guidance: Vec::new(),
            requests: Default::default(),
            managed: None,
            next_interaction: 0,
            command_approvals,
            retired_turns: VecDeque::new(),
            next_turn: 0,
        }
    }

    async fn run(
        &mut self,
        wire: &mut Wire,
        launch: &LaunchRequest,
        delegated_child: bool,
        commands: &mut tokio::sync::mpsc::Receiver<CommandEnvelope>,
        mut main_stop: e_runtime::MainStopReceiver,
    ) -> Result<(), RuntimeError> {
        let budget = startup_budget(BackendId::Codex, Instant::now().into_std());
        timeout_at(budget.deadline().into(), async {
            self.start(wire, launch, delegated_child).await?;
            self.output
                .send(None, RuntimeEventKind::Ready(self.capabilities()))
                .await
        })
        .await
        .map_err(|_| {
            uncertain("Codex initialization timed out; attachment could not be confirmed")
        })??;
        wire.enable_legacy_staging();
        loop {
            let deadline = self
                .active
                .as_ref()
                .and_then(|a| a.rpc.as_ref().map(|r| r.1.into_std()))
                .into_iter()
                .chain(self.interrupt.as_ref().map(|i| i.clock.deadline()))
                .chain(self.steer.as_ref().map(|steer| steer.deadline.into_std()))
                .chain(
                    self.active
                        .as_ref()
                        .filter(|turn| turn.completed.is_none())
                        .and_then(|turn| turn.retry.budget.map(Budget::deadline)),
                )
                .min();
            tokio::select! {
                _ = e_runtime::wait_for_deadline(deadline) => return Err(uncertain("Codex did not confirm input, steering, retry progress or interruption before its deadline; do not replay the input")),
                frame = wire.read() => self.frame(wire, frame?).await?,
                command = main_stop.recv(commands, self.active.as_ref().map(|turn| turn.operation)) => {
                    let command = match command {
                        Ok(Some(command)) => command,
                        Ok(None) => return Ok(()),
                        Err(operation) => {
                            self.output.send(Some(operation), RuntimeEventKind::Error(RuntimeError::new(Rejected, "The targeted Codex turn has ended"))).await?;
                            continue;
                        }
                    };
                    let op = command.operation;
                    if let Err(error) = self.command(wire, command).await {
                        if matches!(error.kind, Transport | Uncertain | Cancelled) {
                            // Report the causal operation as well as the worker-level failure.
                            if error.kind != Cancelled {
                                self.output.send(Some(op), RuntimeEventKind::Error(error.clone())).await?;
                            }
                            return Err(error);
                        }
                        self.output.send(Some(op), RuntimeEventKind::Error(error)).await?;
                    }
                }
            }
        }
    }

    async fn start(
        &mut self,
        wire: &mut Wire,
        launch: &LaunchRequest,
        delegated_child: bool,
    ) -> Result<(), RuntimeError> {
        use e_runtime::LaunchPolicy;

        let full_access = launch.policy == LaunchPolicy::FullAccess;
        // Both thread/settings/update and additionalContext require experimentalApi.
        wire.initialize(self.shared_steering || !launch.system_guidance.is_empty())
            .await?;
        let cwd = launch.cwd.to_str().ok_or_else(|| {
            RuntimeError::new(Rejected, "Codex requires a Unicode workspace path")
        })?;
        let mut params = json!({});
        let managed = if launch.execution != e_runtime::ExecutionBoundary::Native {
            let config = wire
                .exchange("config/read", json!({"cwd":cwd,"includeLayers":false}))
                .await?;
            self.sandbox = Some(Sandbox::configure_thread(
                launch.execution,
                cwd,
                &config,
                &mut params,
            )?);
            None
        } else if let LaunchPolicy::Managed(source) = &launch.policy {
            let config = wire
                .exchange("config/read", json!({"cwd":cwd,"includeLayers":false}))
                .await?;
            let requirements = wire
                .exchange("configRequirements/read", Value::Null)
                .await?;
            let eligible =
                super::policy::ManagedPolicy::from_config(&config, &requirements, true)?.full;
            self.managed = Some((source.clone(), eligible));
            Some(super::policy::ManagedPolicy::from_config(
                &config,
                &requirements,
                source.level() == e_runtime::PermissionLevel::Full,
            )?)
        } else {
            None
        };
        if self.sandbox.is_none() {
            if let Some(policy) = &managed {
                policy.configure(&mut params);
            } else if full_access {
                params["sandbox"] = json!("danger-full-access");
                params["approvalPolicy"] = json!("never");
            }
            self.system_guidance.clone_from(&launch.system_guidance);
            if delegated_child || launch.host_mcp.is_some() {
                params["config"]["agents.enabled"] = json!(false);
                params["config"]["features.multi_agent"] = json!(false);
                params["config"]["features.multi_agent_v2"] = json!(false);
            }
            if let Some(mcp) = &launch.host_mcp {
                params["config"]["mcp_servers.e-agent"] = json!({
                    "url": mcp.url,
                    "tool_timeout_sec": 30,
                    "http_headers": {"Authorization": format!("Bearer {}", mcp.bearer_token)},
                    "omit_tools_from": ["code_mode", "deferred"]
                });
            }
        }
        if let Some(route) = &launch.initial_route {
            params["model"] = json!(route.model);
            params["modelProvider"] = json!(route.provider);
            if launch.continuation.is_none() {
                params["allowProviderModelFallback"] = json!(false);
            }
            if let Some(effort) = &route.reasoning_effort {
                params["config"]["model_reasoning_effort"] = json!(effort);
            }
        }
        let method = if let Some(continuation) = &launch.continuation {
            let candidate = read_thread(wire, &continuation.resume_ref).await?;
            if !same_workspace(&launch.cwd, std::path::Path::new(&candidate.cwd)).await {
                return Err(RuntimeError::new(
                    Rejected,
                    "Codex continuation belongs to a different workspace",
                ));
            }
            if !matches!(
                candidate.status,
                ThreadStatus::Idle | ThreadStatus::NotLoaded
            ) {
                return Err(RuntimeError::new(
                    Rejected,
                    "Codex continuation is not idle",
                ));
            }
            params["threadId"] = json!(continuation.resume_ref);
            params["excludeTurns"] = json!(true);
            "thread/resume"
        } else {
            params["cwd"] = json!(cwd);
            "thread/start"
        };
        let reply = wire.exchange(method, params).await.map_err(|error| {
            if error.kind == Transport {
                uncertain("Codex could not confirm the new or resumed thread")
            } else {
                error
            }
        })?;
        if let Some(policy) = &mut self.sandbox {
            policy.confirm_thread(&reply).await?;
        } else if let Some(policy) = managed {
            policy.confirm(&reply)?;
            self.managed_full = policy.full;
            self.command_approvals &= policy.reviews_allowed();
        } else if full_access
            && (reply["sandbox"]["type"] != "dangerFullAccess"
                || reply["approvalPolicy"] != "never")
        {
            return Err(RuntimeError::new(
                Rejected,
                "Codex did not confirm full access and no approval prompts",
            ));
        }
        let environments = &reply["thread"]["environments"];
        self.local_environment = match environments.as_array().map(Vec::as_slice) {
            Some([env]) if env["environmentId"] == "local" => match env["cwd"].as_str() {
                Some(cwd) => same_workspace(&launch.cwd, cwd.as_ref()).await,
                None => false,
            },
            _ => false,
        };
        if !self.local_environment && !environments.is_null() {
            if self.sandbox.is_some() {
                return Err(RuntimeError::new(
                    Rejected,
                    "Bounded Codex execution requires a single local workspace",
                ));
            }
            self.command_approvals = false;
        }
        let reply: ThreadReply = decode_value(reply)?;
        if launch
            .continuation
            .as_ref()
            .is_some_and(|c| c.resume_ref != reply.thread.id)
            || !protocol::valid_id(&reply.thread.id)
        {
            return Err(fault("Codex attached an unexpected native thread"));
        }
        if !same_workspace(&launch.cwd, std::path::Path::new(&reply.cwd)).await
            || !same_workspace(&launch.cwd, std::path::Path::new(&reply.thread.cwd)).await
        {
            return Err(RuntimeError::new(
                Rejected,
                "Codex attached a thread in a different workspace",
            ));
        }
        if self.sandbox.is_some() {
            let servers = wire
                .exchange(
                    "mcpServerStatus/list",
                    json!({"threadId":reply.thread.id,"limit":1,"detail":"toolsAndAuthOnly"}),
                )
                .await?;
            if !servers["data"].as_array().is_some_and(Vec::is_empty)
                || !servers["nextCursor"].is_null()
            {
                return Err(RuntimeError::new(
                    Rejected,
                    "Bounded Codex execution requires a thread without MCP servers",
                ));
            }
        }
        let current = reply.current();
        if !protocol::valid_id(&current.provider) || !protocol::valid_id(&current.model) {
            return Err(fault("Codex reported an invalid native model route"));
        }
        if launch.initial_route.as_ref().is_some_and(|requested| {
            requested.provider != current.provider
                || requested.model != current.model
                || (requested.reasoning_effort.is_some()
                    && requested.reasoning_effort != current.reasoning_effort)
        }) {
            return Err(RuntimeError::new(
                Rejected,
                "Codex did not confirm the requested provider, model and effort",
            ));
        }
        let models = catalog::live_models(wire, &current.provider).await?;
        if let Some(effort) = launch
            .initial_route
            .as_ref()
            .and_then(|route| route.reasoning_effort.as_ref())
        {
            let qualified = models.models.iter().any(|model| {
                model.id == current.model
                    && model.reasoning.as_ref().is_some_and(|reasoning| {
                        reasoning.efforts.iter().any(|choice| &choice.id == effort)
                    })
            });
            if !qualified {
                return Err(RuntimeError::new(
                    Rejected,
                    "Codex does not advertise that effort for the requested route",
                ));
            }
        }
        self.thread = reply.thread.id.clone();
        self.cwd.clone_from(&reply.thread.cwd);
        self.models = vec![models];
        self.current = Some(current);
        let (records, truncated) = if launch.continuation.is_some() {
            match history::snapshot(wire, &self.thread).await {
                Ok(snapshot) => snapshot,
                Err(error) if error.kind == Rejected => (Vec::new(), true),
                Err(error) => return Err(error),
            }
        } else {
            (Vec::new(), false)
        };
        // Empty newly-created threads may not yet have a persisted rollout for thread/read.
        let status = if launch.continuation.is_some() {
            let thread = read_thread(wire, &self.thread).await?;
            if !same_workspace(&launch.cwd, std::path::Path::new(&thread.cwd)).await {
                return Err(RuntimeError::new(
                    Rejected,
                    "Codex continuation no longer belongs to the requested workspace",
                ));
            }
            thread.status
        } else {
            reply.thread.status
        };
        if !matches!(status, ThreadStatus::Idle | ThreadStatus::NotLoaded) {
            return Err(RuntimeError::new(
                Rejected,
                "Codex thread did not reach an idle attachment",
            ));
        }
        self.send(
            None,
            AgentEvent::Session(SessionEvent::Attached(reply.attached(MAX_OUTBOUND_FRAME))),
        )
        .await?;
        self.send(
            None,
            AgentEvent::Timeline(TimelineEvent::Snapshot { records, truncated }),
        )
        .await?;
        self.catalog(None).await?;
        if self.sandbox.is_none() {
            self.output
                .send(
                    None,
                    RuntimeEventKind::Continuation(NativeContinuation {
                        backend: BackendId::Codex,
                        resume_ref: self.thread.clone(),
                        source_id: self.thread.clone(),
                    }),
                )
                .await?;
        }
        Ok(())
    }

    fn capabilities(&self) -> Capabilities {
        let persistent = self.sandbox.is_none();
        Capabilities {
            execution: self
                .sandbox
                .as_ref()
                .map(|s| s.execution)
                .unwrap_or_default(),
            full_access: self.managed_full,
            resume: if persistent {
                available("Exact thread and verified workspace; persisted native thread required")
            } else {
                Support::Unsupported
            },
            history_export: if persistent {
                available("Idle persisted branch; bounded finalized text only")
            } else {
                Support::Unsupported
            },
            approvals: if self.command_approvals && persistent {
                available("Explicit one-time commands and patches; supported permissions for this turn only")
            } else {
                unqualified("Complete review is disabled for this binding")
            },
            questions: if persistent {
                available("Non-secret questions only")
            } else {
                Support::Unsupported
            },
            steering: if self.shared_steering && persistent {
                available("Only on a correlated active turn after SteeringAvailable")
            } else {
                Support::Unsupported
            },
            host_tools: unqualified("Dynamic registration and callbacks are unqualified"),
            native_child_observation: unqualified(
                "Native-child liveness and identity have not been qualified",
            ),
            ..Capabilities::default()
        }
    }

    async fn command(
        &mut self,
        wire: &mut Wire,
        envelope: CommandEnvelope,
    ) -> Result<(), RuntimeError> {
        let operation = envelope.operation;
        let command = match envelope.command {
            RuntimeCommand::Agent(command) => command,
            RuntimeCommand::CancelSteer { target } => {
                return steering::FEATURES
                    .withdraw(self.steering_context(target), operation, target)
                    .await
                    .map(|never| match never {});
            }
            RuntimeCommand::ExportHistory(request) => {
                return self.export_history(wire, operation, request).await
            }
            RuntimeCommand::NativeControl(_) => {
                return Err(unsupported("Typed control dispatch is inactive"))
            }
            RuntimeCommand::PrepareBranch { .. } => {
                return Err(unsupported(
                    "Codex branches use a separate app-server exchange",
                ))
            }
            RuntimeCommand::HostToolResponse(_) => {
                return Err(unsupported("Codex host tools are not registered"))
            }
        };
        match command {
            AgentRequest::Input { prompt } => self.submit(wire, operation, prompt).await,
            AgentRequest::Command { line, images }
                if self.shared_steering && line == "/compact" && images.is_empty() =>
            {
                self.manual_compaction(wire, operation).await
            }
            AgentRequest::Interrupt => self.interrupt(wire, operation).await,
            AgentRequest::Ping => {
                self.interaction(Some(operation), InteractionEvent::Heartbeat)
                    .await
            }
            AgentRequest::ModelGet => self.catalog(Some(operation)).await,
            AgentRequest::Mcp(request) if self.sandbox.is_none() => {
                if self.active.is_some()
                    || self.pending.is_some()
                    || self.interrupt.is_some()
                    || self.steer.is_some()
                {
                    self.send(
                        Some(operation),
                        AgentEvent::Mcp(e_runtime::mcp::McpEvent::Finished {
                            id: request.id().to_owned(),
                            error: Some("Wait for Codex to become idle before managing MCP".into()),
                        }),
                    )
                    .await?;
                } else {
                    for event in super::mcp::request(wire, &self.thread, request).await? {
                        self.send(Some(operation), AgentEvent::Mcp(event)).await?;
                    }
                }
                Ok(())
            }
            AgentRequest::ListSessions if self.active.is_none() => {
                self.list_sessions(wire, operation).await
            }
            AgentRequest::DecideApproval { key, decision } => {
                let pending = self.pending.as_ref().filter(|p| {
                    key.binding == self.output.binding()
                        && p.local_id == key.request_id
                        && !p.answered
                        && self.interrupt.is_none()
                        && self
                            .active
                            .as_ref()
                            .is_some_and(|active| active.completed.is_none())
                });
                let Some((pending, Kind::Approval(grant))) = pending.map(|p| (p, &p.kind)) else {
                    return Err(RuntimeError::new(
                        Rejected,
                        "Codex approval is no longer pending for this binding",
                    ));
                };
                let wire_id = pending.wire_id.clone();
                let full_only = pending.full_only;
                let grant = grant.clone();
                wire.finish_write().await?;
                let decision = if full_only && !self.full_approval_level() {
                    e_runtime::ApprovalDecision::Deny
                } else {
                    decision
                };
                wire.reply(wire_id, interaction::approval_response(&grant, decision))
                    .await?;
                self.resolve_interaction("answered").await
            }
            AgentRequest::AnswerQuestions {
                request_id,
                answers,
            } => {
                let pending = self
                    .pending
                    .as_mut()
                    .filter(|p| p.local_id == request_id && !p.answered)
                    .ok_or_else(|| {
                        RuntimeError::new(Rejected, "Codex questions are no longer pending")
                    })?;
                let Kind::Questions(questions) = &pending.kind else {
                    return Err(RuntimeError::new(
                        Rejected,
                        "Codex request is not a question",
                    ));
                };
                let response = interaction::answers(questions, answers)?;
                wire.reply(pending.wire_id.clone(), response).await?;
                pending.answered = true;
                Ok(())
            }
            AgentRequest::CancelQuestions { request_id } => {
                let pending = self
                    .pending
                    .as_mut()
                    .filter(|p| {
                        p.local_id == request_id
                            && !p.answered
                            && matches!(p.kind, Kind::Questions(_))
                    })
                    .ok_or_else(|| {
                        RuntimeError::new(Rejected, "Codex questions are no longer pending")
                    })?;
                interaction::decline(wire, pending.wire_id.clone(), "item/tool/requestUserInput")
                    .await?;
                pending.answered = true;
                Ok(())
            }
            AgentRequest::ListSessions => Err(RuntimeError::new(
                Rejected,
                "Codex session discovery requires an idle binding",
            )),
            AgentRequest::Steer { prompt } if self.shared_steering => {
                self.submit_steer(wire, operation, prompt).await
            }
            AgentRequest::Steer { .. } | AgentRequest::ClearAsap => Err(unsupported(
                "This Codex binding does not support that steering control",
            )),
            AgentRequest::ModelSet {
                provider,
                model,
                reasoning_effort,
            } if self.shared_steering => {
                self.set_model(
                    wire,
                    operation,
                    ModelSelection {
                        provider,
                        model,
                        reasoning_effort,
                    },
                )
                .await
            }
            AgentRequest::ModelSet { .. }
            | AgentRequest::CapturePromptState { .. }
            | AgentRequest::Record { .. } => Err(unsupported(
                "Codex does not support confirmed live route changes or prompt Records",
            )),
            _ => Err(unsupported(
                "This command has no qualified Codex implementation",
            )),
        }
    }

    async fn manual_compaction(
        &mut self,
        wire: &mut Wire,
        op: OperationId,
    ) -> Result<(), RuntimeError> {
        if self.active.is_some()
            || self.pending.is_some()
            || self.interrupt.is_some()
            || self.steer.is_some()
        {
            return Err(rejection("thread/compact/start (not idle)", -32600));
        }
        let label = format!("codex-compact:{}", op.0);
        self.send(
            Some(op),
            AgentEvent::Timeline(TimelineEvent::Append(history::record(
                TimelineFact::CompactionStarted {
                    id: label.clone(),
                    model_name: None,
                },
            ))),
        )
        .await?;
        let result = timeout(Duration::from_secs(300), self.compact_exchange(wire))
            .await
            .map_err(|_| {
                uncertain(
                    "Codex did not confirm compaction settlement; the command was not replayed",
                )
            })??;
        self.send(
            Some(op),
            AgentEvent::Timeline(TimelineEvent::Append(history::record(
                TimelineFact::CompactionFinished {
                    id: label,
                    model_name: None,
                    error: result.as_ref().err().map(|message| (*message).into()),
                },
            ))),
        )
        .await?;
        if let Ok((turn, item)) = result {
            self.compaction_completed(&turn, &item).await?;
        }
        self.output
            .send(Some(op), RuntimeEventKind::NativeControlFinished)
            .await
    }

    async fn compact_exchange(
        &mut self,
        wire: &mut Wire,
    ) -> Result<Result<(String, String), &'static str>, RuntimeError> {
        let request = wire
            .request("thread/compact/start", json!({"threadId":self.thread}))
            .await?;
        let mut ack = false;
        let mut turn_id = None::<String>;
        let mut item_id = None::<String>;
        let mut terminal = None;
        loop {
            match wire.read().await? {
                Frame::Response { id, result } if id == request && !ack => match result {
                    Ok(_) => ack = true,
                    Err(-32602..=-32600) if turn_id.is_none() => {
                        return Ok(Err("Codex rejected native compaction"))
                    }
                    Err(_) => {
                        return Err(uncertain(
                            "Codex did not confirm rejection of native compaction",
                        ))
                    }
                },
                Frame::Notification { method, params } if params["threadId"] == self.thread => {
                    match method.as_str() {
                        "turn/started" | "turn/completed" => {
                            let scoped: ScopedTurn = decode_value(params)?;
                            let id = scoped.turn.id;
                            if !protocol::valid_id(&id) || self.retired_turns.contains(&id) {
                                continue;
                            }
                            if method == "turn/started"
                                && scoped.turn.status == TurnStatus::InProgress
                                && turn_id.is_none()
                            {
                                turn_id = Some(id);
                            } else if method == "turn/completed"
                                && turn_id.as_ref() == Some(&id)
                                && scoped.turn.status != TurnStatus::InProgress
                            {
                                for item in &scoped.turn.items {
                                    if let Some(id) = compaction_item(item) {
                                        match &item_id {
                                            Some(expected) if expected != id => {
                                                return Err(uncertain(
                                                    "Conflicting Codex compaction item identities",
                                                ))
                                            }
                                            _ => item_id = Some(id.into()),
                                        }
                                    }
                                }
                                terminal = Some(scoped.turn.status);
                            }
                        }
                        "item/completed"
                            if turn_id.as_deref() == params["turnId"].as_str()
                                && turn_id.is_some() =>
                        {
                            if let Some(id) = compaction_item(&params["item"]) {
                                match &item_id {
                                    Some(expected) if expected != id => {
                                        return Err(uncertain(
                                            "Conflicting Codex compaction item identities",
                                        ))
                                    }
                                    _ => item_id = Some(id.into()),
                                }
                            }
                        }
                        "thread/closed" => {
                            return Err(uncertain("Codex closed the compacting thread"))
                        }
                        _ => {}
                    }
                }
                Frame::Request { id, .. } => wire.refuse(id).await?,
                _ => {}
            }
            if let Some(status) = terminal.filter(|_| ack) {
                let turn = turn_id.take().expect("scoped terminal turn");
                self.remember_turn(turn.clone());
                return Ok(match (status, item_id) {
                    (TurnStatus::Completed, Some(item)) => Ok((turn, item)),
                    (TurnStatus::Completed, None) => {
                        Err("Codex did not report a completed compaction item")
                    }
                    _ => Err("Codex compaction failed or was cancelled"),
                });
            }
        }
    }

    async fn compaction_completed(&self, turn: &str, item: &str) -> Result<(), RuntimeError> {
        let key = Sha256::digest(format!("codex\0{}\0{turn}\0{item}", self.thread));
        self.output
            .send(
                None,
                RuntimeEventKind::NativeCompaction(NativeCompaction {
                    identity: Some(key.into()),
                    reusable: None,
                }),
            )
            .await
    }

    async fn set_model(
        &mut self,
        wire: &mut Wire,
        operation: OperationId,
        target: ModelSelection,
    ) -> Result<(), RuntimeError> {
        if self.active.is_some() || self.interrupt.is_some() || self.pending.is_some() {
            return Err(rejection("thread/settings/update (not idle)", -32600));
        }
        if self
            .current
            .as_ref()
            .is_none_or(|model| model.provider != target.provider)
        {
            return Err(unsupported(
                "Codex cannot change the provider of an active thread",
            ));
        }
        let qualified = self.models.iter().any(|provider| {
            provider.id == target.provider
                && provider.models.iter().any(|model| {
                    model.id == target.model
                        && target.reasoning_effort.as_ref().is_none_or(|effort| {
                            model.reasoning.as_ref().is_some_and(|reasoning| {
                                reasoning.efforts.iter().any(|level| &level.id == effort)
                            })
                        })
                })
        });
        if !qualified {
            return Err(rejection(
                "thread/settings/update (unadvertised model or effort)",
                -32602,
            ));
        }
        let mut params = json!({"threadId": self.thread, "model": target.model});
        if let Some(effort) = &target.reasoning_effort {
            params["effort"] = json!(effort);
        }
        let verified =
            timeout(RPC_TIMEOUT, async {
                let request = wire.request("thread/settings/update", params).await?;
                let mut acknowledged = false;
                let mut observed = None;
                loop {
                    match wire.read().await? {
                        Frame::Response { id, result } if id == request && !acknowledged => {
                            match result {
                                Ok(_) => acknowledged = true,
                                Err(code @ -32602..=-32600) if observed.is_none() => {
                                    return Err(rejection("thread/settings/update", code))
                                }
                                Err(_) => return Err(uncertain(
                                    "Codex did not confirm rejection of its thread settings change",
                                )),
                            }
                        }
                        Frame::Notification { method, params }
                            if method == "thread/settings/updated"
                                && params["threadId"] == self.thread =>
                        {
                            let settings = &params["threadSettings"];
                            if settings["modelProvider"] != target.provider
                                || settings["model"] != target.model
                                || target.reasoning_effort.as_ref().is_some_and(|effort| {
                                    settings["effort"].as_str() != Some(effort)
                                })
                            {
                                return Err(uncertain(
                                    "Codex did not confirm the selected thread route",
                                ));
                            }
                            observed = Some(ModelSelection {
                                reasoning_effort: settings["effort"].as_str().map(str::to_owned),
                                ..target.clone()
                            });
                        }
                        frame => self.frame(wire, frame).await?,
                    }
                    if acknowledged {
                        if let Some(observed) = observed.take() {
                            return Ok(observed);
                        }
                    }
                }
            })
            .await
            .map_err(|_| {
                uncertain("Codex did not confirm its thread settings before the deadline")
            })??;
        self.current = Some(verified);
        self.catalog(Some(operation)).await
    }

    async fn submit(
        &mut self,
        wire: &mut Wire,
        operation: OperationId,
        prompt: PromptInput,
    ) -> Result<(), RuntimeError> {
        if self.active.is_some() || self.interrupt.is_some() {
            return Err(RuntimeError::new(
                Rejected,
                "Codex has not settled its previous turn",
            ));
        }
        let parts = prompt_parts(prompt)?;
        self.next_turn = self
            .next_turn
            .checked_add(1)
            .ok_or_else(|| fault("Codex turn identity limit"))?;
        self.requests.clear();
        self.active = Some(Active {
            operation,
            turn: u64::from(self.next_turn),
            rpc: None,
            id: None,
            started: false,
            steering_available: false,
            deferred_interrupt: None,
            completed: None,
            retry: RetryState::default(),
            items: HashMap::new(),
            output: HashMap::new(),
            file_reviews: HashMap::new(),
        });
        let mut params = prompt_params(&self.thread, parts, &self.system_guidance);
        if self.shared_steering {
            params["clientUserMessageId"] = json!(self.client_input_id(operation));
        }
        let level = live_turn_level(self.managed.as_ref());
        let full = level == Some(e_runtime::PermissionLevel::Full);
        if self.managed_full != full {
            self.managed_full = full;
            self.output
                .send(
                    None,
                    RuntimeEventKind::CapabilitiesChanged(self.capabilities()),
                )
                .await?;
        }
        self.native_auto = level == Some(e_runtime::PermissionLevel::Automatic);
        configure_turn(&mut params, self.sandbox.as_ref(), level);
        let id = match wire.request("turn/start", params).await {
            Ok(id) => id,
            Err(e) if e.kind == Rejected => {
                self.active = None;
                return Err(e);
            }
            Err(_) => {
                return Err(uncertain(
                    "Could not confirm whether Codex received the prompt; do not replay it",
                ))
            }
        };
        if let Some(active) = self.active.as_mut() {
            active.rpc = Some((id, Instant::now() + RPC_TIMEOUT));
        }
        self.interaction(
            Some(operation),
            InteractionEvent::PromptDispatched {
                record_id: None,
                request_id: operation.0.to_string(),
                session_id: self.thread.clone(),
            },
        )
        .await
    }

    fn client_input_prefix(&self) -> String {
        let binding = self.output.binding();
        format!("e-{}-{}-", binding.instance, binding.epoch)
    }

    fn client_input_id(&self, operation: OperationId) -> String {
        format!("{}{}", self.client_input_prefix(), operation.0)
    }

    async fn submit_steer(
        &mut self,
        wire: &mut Wire,
        operation: OperationId,
        prompt: PromptInput,
    ) -> Result<(), RuntimeError> {
        let steering::Prepared { text, params } = steering::FEATURES
            .steer(self.steering_context(operation), operation, prompt)
            .await?;
        let (write, ticket) = e_agent_adapter::writer::WriteLease::pair();
        let id = wire
            .stage_request("turn/steer", params, Some(ticket))
            .await
            .map_err(|error| {
                if error.kind == Rejected {
                    error
                } else {
                    uncertain(
                        "Could not confirm whether Codex received the steer; do not replay it",
                    )
                }
            })?;
        self.steer = Some(SteerRpc {
            id,
            lease: SteeringLease::new(operation),
            write,
            text,
            deadline: Instant::now() + RPC_TIMEOUT,
        });
        Ok(())
    }

    async fn finish_steer(&mut self) -> Result<(), RuntimeError> {
        if self
            .steer
            .as_ref()
            .is_some_and(|steer| steer.lease.consumed())
        {
            let steer = self.steer.take().expect("confirmed steer");
            let fact = TimelineFact::UserMessage {
                text: steer.text.clone(),
                source_kind: Some("user".into()),
                content: vec![ContentBlock::Text(steer.text)],
                source: MessageSource::default(),
            };
            self.output
                .send(
                    Some(steer.lease.operation()),
                    RuntimeEventKind::SteerConsumed(history::record(fact)),
                )
                .await?;
        }
        Ok(())
    }

    async fn observe_client_input(&mut self, item: &Value) -> Result<(), RuntimeError> {
        let Some(client_id) = item["clientId"]
            .as_str()
            .filter(|_| item["type"] == "userMessage")
        else {
            return Ok(());
        };
        if let Some(steer) = self
            .steer
            .as_ref()
            .filter(|steer| client_id == self.client_input_id(steer.lease.operation()))
        {
            let exact = item["content"].as_array().is_some_and(|content| matches!(
                content.as_slice(), [part] if part["type"] == "text" && part["text"] == steer.text
            ));
            if !exact || steer.lease.echoed() {
                return Err(uncertain(
                    "Codex emitted conflicting evidence for a steering operation",
                ));
            }
            self.steer.as_mut().expect("owned steer").lease.echo();
            return self.finish_steer().await;
        }
        if let Some(active) = self.active.as_ref().filter(|active| {
            self.shared_steering
                && !active.steering_available
                && active.completed.is_none()
                && client_id == self.client_input_id(active.operation)
        }) {
            let operation = active.operation;
            self.active
                .as_mut()
                .expect("qualified turn")
                .steering_available = true;
            self.output
                .send(
                    Some(operation),
                    RuntimeEventKind::SteeringAvailable { clear_only: false },
                )
                .await?;
        }
        Ok(())
    }

    async fn interrupt(
        &mut self,
        wire: &mut Wire,
        operation: OperationId,
    ) -> Result<(), RuntimeError> {
        if self.interrupt.is_some() {
            return Err(RuntimeError::new(
                Rejected,
                "A Codex interrupt is already pending",
            ));
        }
        let Some(active) = self
            .active
            .as_mut()
            .filter(|active| active.completed.is_none())
        else {
            return Err(RuntimeError::new(Rejected, "No active native Codex turn"));
        };
        let Some(turn) = active.id.as_deref() else {
            if active.deferred_interrupt.is_some() {
                return Err(RuntimeError::new(
                    Rejected,
                    "A Codex interrupt is already pending",
                ));
            }
            active.deferred_interrupt = Some(operation);
            return Ok(());
        };
        let revoked = self.steer.take_if(|steer| steer.write.revoke());
        let clock = StopClock::start(BackendId::Codex, Instant::now().into_std());
        let id = wire
            .request(
                "turn/interrupt",
                json!({"threadId":self.thread,"turnId":turn}),
            )
            .await
            .map_err(|_| uncertain("Could not confirm whether Codex received the interrupt"))?;
        self.interrupt = Some(InterruptRpc {
            id: Some(id),
            operation,
            clock,
        });
        if let Some(steer) = revoked {
            self.output
                .send(
                    Some(steer.lease.operation()),
                    RuntimeEventKind::SteerDeferred,
                )
                .await?;
        }
        for pending in self
            .pending
            .iter()
            .chain(self.waiting.iter().map(|(p, _)| p))
            .filter(|p| !p.answered)
        {
            match &pending.kind {
                Kind::Approval(grant) => {
                    wire.reply(
                        pending.wire_id.clone(),
                        interaction::approval_response(grant, e_runtime::ApprovalDecision::Deny),
                    )
                    .await?
                }
                Kind::Questions(_) => {
                    interaction::decline(
                        wire,
                        pending.wire_id.clone(),
                        "item/tool/requestUserInput",
                    )
                    .await?
                }
            }
        }
        self.pause_retry(None).await?;
        self.resolve_interaction("interrupted").await
    }

    async fn frame(&mut self, wire: &mut Wire, frame: Frame) -> Result<(), RuntimeError> {
        match frame {
            Frame::Response { id, result } => self.response(id, result).await,
            Frame::Request { id, method, params } => self.request(wire, id, &method, params).await,
            Frame::Notification { method, params } => self.notification(&method, params).await,
        }?;
        if let Some(operation) = self
            .active
            .as_mut()
            .filter(|active| active.completed.is_none() && active.id.is_some())
            .and_then(|active| active.deferred_interrupt.take())
        {
            self.interrupt(wire, operation).await?;
        }
        Ok(())
    }

    async fn response(&mut self, id: Id, result: Result<Value, i64>) -> Result<(), RuntimeError> {
        if let Some(steer) = self
            .steer
            .as_mut()
            .filter(|steer| !steer.lease.admitted() && steer.id == id)
        {
            let turn = self.active.as_ref().and_then(|active| active.id.as_deref());
            match result {
                Ok(value) if turn.is_some() && value["turnId"].as_str() == turn => {
                    steer.lease.admit();
                    self.finish_steer().await?;
                }
                Err(code @ -32602..=-32600) if !steer.lease.echoed() => {
                    let operation = steer.lease.operation();
                    self.steer = None;
                    self.output
                        .send(
                            Some(operation),
                            RuntimeEventKind::Error(rejection("turn/steer", code)),
                        )
                        .await?;
                }
                _ => {
                    return Err(uncertain(
                        "Codex did not confirm steering for the targeted turn; do not replay it",
                    ))
                }
            }
            return self.settle().await;
        }
        if let Some(interrupt) = self
            .interrupt
            .as_mut()
            .filter(|rpc| rpc.id.as_ref() == Some(&id))
        {
            let operation = interrupt.operation;
            if let Err(code) = result {
                self.interrupt = None;
                self.output
                    .send(
                        Some(operation),
                        RuntimeEventKind::Error(rejection("turn/interrupt", code)),
                    )
                    .await?;
            } else {
                interrupt.id = None;
                interrupt.clock.acknowledge(Instant::now().into_std());
            }
            return self.settle().await;
        }
        let Some(active) = self
            .active
            .as_mut()
            .filter(|a| a.rpc.as_ref().is_some_and(|r| r.0 == id))
        else {
            return Err(fault("Unmatched Codex RPC response"));
        };
        let operation = active.operation;
        match result {
            Ok(value) => {
                let reply: TurnReply = decode_value(value)?;
                bind_turn(active, &reply.turn)?;
                active.rpc = None;
                if self.shared_steering {
                    self.output
                        .send(
                            Some(operation),
                            RuntimeEventKind::NativeInputAnchor(reply.turn.id.clone()),
                        )
                        .await?;
                }
                self.interaction(
                    Some(operation),
                    InteractionEvent::PromptAdmission {
                        request_id: operation.0.to_string(),
                        session_id: self.thread.clone(),
                        expects_run: true,
                    },
                )
                .await?;
                self.begin().await?;
                self.settle().await
            }
            Err(code @ -32602..=-32600) if active.id.is_none() => {
                self.active = None;
                let error = rejection("turn/start", code);
                self.output
                    .send(Some(operation), RuntimeEventKind::Error(error))
                    .await
            }
            Err(_) => Err(uncertain(
                "Codex did not confirm rejection before native admission; do not replay the prompt",
            )),
        }
    }

    async fn notification(&mut self, method: &str, params: Value) -> Result<(), RuntimeError> {
        match method {
            "turn/started" | "turn/completed" => {
                let scoped: ScopedTurn = decode_value(params)?;
                if scoped.thread_id != self.thread || self.retired_turns.contains(&scoped.turn.id) {
                    return Ok(());
                }
                let active = self.active.as_mut().ok_or_else(|| {
                    uncertain("Codex reported a turn with no owning host operation")
                })?;
                bind_turn(active, &scoped.turn)?;
                if method == "turn/completed" {
                    if scoped.turn.status == TurnStatus::InProgress
                        || active
                            .completed
                            .is_some_and(|status| status != scoped.turn.status)
                    {
                        return Err(fault(
                            "Codex reported a nonterminal or conflicting completion",
                        ));
                    }
                    if active.completed.is_some() {
                        return Ok(());
                    }
                    active.completed = Some(scoped.turn.status);
                    if let Some(reason) = timeline::retry_reason(
                        scoped
                            .turn
                            .error
                            .as_ref()
                            .map(|error| error.message.as_str()),
                    ) {
                        active.retry.final_reason = Some(reason);
                    }
                }
                self.begin().await?;
                if method == "turn/completed" {
                    self.finish_retry(scoped.turn.status).await?;
                    self.resolve_interaction("turn ended").await?;
                    for item in scoped.turn.items {
                        self.project_item(item, true).await?;
                    }
                    self.settle().await?;
                }
            }
            "error" => {
                let owned = params["threadId"]
                    .as_str()
                    .zip(params["turnId"].as_str())
                    .is_some_and(|(thread, turn)| self.owns(thread, turn));
                if let (Some(retrying), Some(active)) = (
                    params["willRetry"].as_bool(),
                    self.active
                        .as_mut()
                        .filter(|a| owned && a.completed.is_none()),
                ) {
                    self.output
                        .send(Some(active.operation), RuntimeEventKind::Retrying(retrying))
                        .await?;
                    let reason = timeline::retry_reason(params["error"]["message"].as_str());
                    if retrying && self.interrupt.is_none() && active.deferred_interrupt.is_none() {
                        // ErrorNotification has no event ID, attempt number, cap or delay.
                        active.retry.attempt = active.retry.attempt.saturating_add(1);
                        active.retry.active = true;
                        active.retry.budget.get_or_insert_with(|| {
                            Budget::new(Instant::now().into_std(), CODEX_RETRY_LIMIT)
                        });
                        active.retry.final_reason = None;
                        let fact = TimelineFact::RetryStarted {
                            id: active.retry_id(),
                            retry: active.retry.attempt,
                            step: None,
                            reason,
                        };
                        self.timeline(fact).await?;
                    } else if !retrying {
                        active.retry.final_reason = reason.clone();
                        self.pause_retry(reason).await?;
                    }
                }
            }
            "serverRequest/resolved" => {
                let resolved: Resolved = decode_value(params)?;
                if resolved.thread_id == self.thread {
                    self.remove_waiting(|p| p.wire_id == resolved.request_id);
                }
                if resolved.thread_id == self.thread
                    && self
                        .pending
                        .as_ref()
                        .is_some_and(|p| p.wire_id == resolved.request_id)
                {
                    self.resolve_interaction("resolved").await?;
                }
            }
            "item/started" | "item/completed" => {
                let scoped: ScopedItem = decode_value(params)?;
                if self.owns(&scoped.thread_id, &scoped.turn_id)
                    && self.active.as_ref().is_some_and(|a| a.completed.is_none())
                {
                    let completed = method == "item/completed";
                    if completed {
                        self.remove_waiting(|p| {
                            scoped.item.get("id").and_then(Value::as_str) == Some(&p.item_id)
                        });
                    }
                    if completed
                        && self.pending.as_ref().is_some_and(|p| {
                            scoped.item.get("id").and_then(Value::as_str) == Some(&p.item_id)
                        })
                    {
                        self.resolve_interaction("item ended").await?;
                    }
                    self.project_item(scoped.item, completed).await?;
                }
            }
            "item/agentMessage/delta"
            | "item/reasoning/summaryTextDelta"
            | "item/commandExecution/outputDelta"
            | "item/fileChange/outputDelta" => {
                let delta: Delta = decode_value(params)?;
                if self.owns(&delta.thread_id, &delta.turn_id)
                    && self.active.as_ref().is_some_and(|a| a.completed.is_none())
                {
                    match method {
                        "item/agentMessage/delta" | "item/reasoning/summaryTextDelta" => {
                            let active = self.active.as_mut().expect("owned turn");
                            let turn = active.turn;
                            let item = active.item(&delta.item_id)?;
                            if item.state != ItemState::Completed {
                                let step = item.step;
                                let (text, reasoning) = if method == "item/agentMessage/delta" {
                                    (delta.delta, String::new())
                                } else {
                                    (String::new(), delta.delta)
                                };
                                if !text.trim().is_empty() || !reasoning.trim().is_empty() {
                                    self.recover_retry().await?;
                                }
                                self.timeline(TimelineFact::AssistantChunk {
                                    text,
                                    reasoning,
                                    turn: Some(turn),
                                    step: Some(step),
                                    usage: None,
                                })
                                .await?;
                            }
                        }
                        _ => self.collect_output(delta),
                    }
                }
            }
            "item/reasoning/textDelta" | "item/plan/delta" => {
                // These streams prove resumption without surfacing their content.
                if let Ok(delta) = serde_json::from_value::<Delta>(params) {
                    if self.owns(&delta.thread_id, &delta.turn_id)
                        && !delta.delta.trim().is_empty()
                        && protocol::valid_id(&delta.item_id)
                        && self.active.as_ref().is_some_and(|active| {
                            !active
                                .items
                                .get(&delta.item_id)
                                .is_some_and(|item| item.state == ItemState::Completed)
                        })
                    {
                        self.recover_retry().await?;
                    }
                }
            }
            "thread/settings/updated" if params["threadId"] == self.thread => {
                let settings = &params["threadSettings"];
                if self.current.as_ref().is_some_and(|current| {
                    settings["modelProvider"] != current.provider
                        || settings["model"] != current.model
                        || settings["effort"].as_str() != current.reasoning_effort.as_deref()
                }) {
                    return Err(uncertain("Codex changed the confirmed route outside a model request; the binding was retired"));
                }
            }
            "thread/closed"
                if params.get("threadId").and_then(Value::as_str) == Some(&self.thread) =>
            {
                return Err(fault("Codex closed the attached thread"))
            }
            _ => {}
        }
        Ok(())
    }

    async fn request(
        &mut self,
        wire: &mut Wire,
        id: Id,
        method: &str,
        params: Value,
    ) -> Result<(), RuntimeError> {
        let item_id = params
            .get("itemId")
            .and_then(Value::as_str)
            .filter(|id| protocol::valid_id(id));
        let in_scope = params
            .get("threadId")
            .and_then(Value::as_str)
            .zip(params.get("turnId").and_then(Value::as_str))
            .is_some_and(|(thread, turn)| self.owns(thread, turn));
        if matches!(&id, Id::Text(s) if !protocol::valid_id(s))
            || self.requests.len() >= 4096
            || !self.requests.insert(id.clone())
        {
            return Err(fault(
                "Codex supplied an invalid, repeated or excessive request identity",
            ));
        }
        if let Some(item_id) = item_id.filter(|id| {
            in_scope
                && self.active.as_ref().is_some_and(|a| {
                    a.completed.is_none()
                        && !a
                            .items
                            .get(*id)
                            .is_some_and(|item| item.state == ItemState::Completed)
                })
                && self.waiting.len() < 32
                && self.interrupt.is_none()
                && self.sandbox.is_none()
                && (method == "item/tool/requestUserInput" || self.command_approvals)
        }) {
            self.next_interaction = self
                .next_interaction
                .checked_add(1)
                .ok_or_else(|| fault("Codex interaction ID space exhausted"))?;
            let local_id = format!("codex-{}", self.next_interaction);
            let file_fields = self
                .active
                .as_ref()
                .and_then(|a| a.file_reviews.get(item_id))
                .map(Vec::as_slice);
            let key = self.approval_key(local_id.clone());
            if let Some((kind, mut event)) = interaction::present(
                method,
                &params,
                &local_id,
                &self.thread,
                key.clone(),
                file_fields,
                self.local_environment,
            )
            .or_else(|| {
                self.full_approval_level()
                    .then(|| {
                        interaction::one_time_callback(
                            method,
                            &params,
                            &local_id,
                            key,
                            self.local_environment,
                        )
                    })
                    .flatten()
            }) {
                if self.native_auto {
                    if let InteractionEvent::Approval {
                        review: Some(review),
                        ..
                    } = &mut event
                    {
                        if let Some(e_runtime::ToolOperation::Command { exact, .. }) =
                            &mut review.automation
                        {
                            *exact = false;
                        }
                    }
                }
                let full_only = matches!(&event, InteractionEvent::Approval { review: Some(review), .. }
                    if review.automation == Some(e_runtime::ToolOperation::CurrentRequestOnly));
                let pending = Pending {
                    wire_id: id,
                    local_id,
                    item_id: item_id.into(),
                    kind,
                    answered: false,
                    full_only,
                };
                if self.pending.is_some() {
                    self.waiting.push_back((pending, event));
                    return Ok(());
                }
                self.pending = Some(pending);
                self.status(AgentStatus::Waiting).await?;
                return self
                    .interaction(self.active.as_ref().map(|a| a.operation), event)
                    .await;
            }
        }
        interaction::decline(wire, id, method).await?;
        let Some(active) = self.active.as_ref().filter(|_| in_scope) else {
            return Ok(());
        };
        let reason = if self.sandbox.is_some() || !self.command_approvals {
            "this Codex binding does not permit escalation"
        } else if self.interrupt.is_some() {
            "the Codex turn is being interrupted"
        } else if self.waiting.len() >= 32 {
            "Codex review queue is full"
        } else if item_id.is_none() {
            "Codex omitted the tool identity"
        } else if method == "item/commandExecution/requestApproval"
            && params["cwd"]
                .as_str()
                .is_none_or(|p| !std::path::Path::new(p).is_absolute())
        {
            "Codex did not supply an absolute working directory"
        } else {
            "incomplete, unsafe or unsupported Codex action or grant scope"
        };
        self.interaction(
            Some(active.operation),
            e_agent_adapter::permission::review_declined(reason),
        )
        .await
    }

    fn full_approval_level(&self) -> bool {
        self.managed
            .as_ref()
            .is_some_and(|(source, _)| source.level() == e_runtime::PermissionLevel::Full)
    }

    fn remove_waiting(&mut self, matches: impl Fn(&Pending) -> bool) {
        self.waiting.retain(|(p, _)| !matches(p));
    }

    async fn resolve_interaction(&mut self, outcome: &'static str) -> Result<(), RuntimeError> {
        if matches!(outcome, "turn ended" | "interrupted") {
            self.remove_waiting(|_| true);
        }
        if let Some(pending) = self.pending.take() {
            let event = match pending.kind {
                Kind::Questions(_) => InteractionEvent::QuestionResolved {
                    request_id: pending.local_id,
                    outcome: outcome.into(),
                },
                Kind::Approval(_) => InteractionEvent::ApprovalWithdrawn {
                    key: self.approval_key(pending.local_id),
                },
            };
            self.interaction(self.active.as_ref().map(|a| a.operation), event)
                .await?;
            if let Some((next, event)) = self.waiting.pop_front() {
                self.pending = Some(next);
                return self
                    .interaction(self.active.as_ref().map(|a| a.operation), event)
                    .await;
            }
            if self.active.as_ref().is_some_and(|a| a.completed.is_none()) {
                self.status(AgentStatus::Running).await?;
            }
        }
        Ok(())
    }

    fn approval_key(&self, request_id: String) -> ApprovalKey {
        ApprovalKey {
            binding: self.output.binding(),
            request_id,
        }
    }

    async fn export_history(
        &self,
        wire: &mut Wire,
        operation: OperationId,
        request: HistoryExportRequest,
    ) -> Result<(), RuntimeError> {
        if self.sandbox.is_some() {
            return Err(unsupported(
                "Ephemeral Codex threads have no history export",
            ));
        }
        if self.active.is_some() || self.interrupt.is_some() {
            return Err(RuntimeError::new(
                Rejected,
                "Wait for Codex settlement before exporting history",
            ));
        }
        let export = timeout(RPC_TIMEOUT, async {
            self.verify_export_scope(wire).await?;
            let export = history::export(wire, &self.thread, request).await?;
            self.verify_export_scope(wire).await?;
            Ok::<_, RuntimeError>(export)
        })
        .await
        .map_err(|_| uncertain("Codex history export deadline exceeded"))??;
        self.output
            .send(Some(operation), RuntimeEventKind::HistoryExport(export))
            .await
    }

    async fn verify_export_scope(&self, wire: &mut Wire) -> Result<(), RuntimeError> {
        let thread = read_thread(wire, &self.thread).await?;
        if !matches!(thread.status, ThreadStatus::Idle | ThreadStatus::NotLoaded)
            || !same_workspace(self.cwd.as_ref(), thread.cwd.as_ref()).await
        {
            return Err(RuntimeError::new(
                Rejected,
                "Codex history source is no longer idle in the attached workspace",
            ));
        }
        Ok(())
    }

    async fn begin(&mut self) -> Result<(), RuntimeError> {
        let Some(active) = self.active.as_mut().filter(|a| !a.started) else {
            return Ok(());
        };
        active.started = true;
        self.status(AgentStatus::Running).await?;
        self.timeline(TimelineFact::RunStarted).await?;
        self.timeline(TimelineFact::TurnStart).await
    }

    async fn recover_retry(&mut self) -> Result<(), RuntimeError> {
        let Some(active) = self
            .active
            .as_mut()
            .filter(|a| a.completed.is_none() && a.retry.active)
        else {
            return Ok(());
        };
        let id = active.retry_id();
        active.retry = RetryState {
            episode: active.retry.episode + 1,
            ..Default::default()
        };
        self.output
            .send(Some(active.operation), RuntimeEventKind::Retrying(false))
            .await?;
        self.timeline(TimelineFact::RetryFinished {
            id,
            outcome: timeline::LifecycleOutcome::Success,
            reason: None,
            covered_turn_end: None,
        })
        .await
    }

    async fn pause_retry(&mut self, reason: Option<String>) -> Result<(), RuntimeError> {
        let Some(active) = self
            .active
            .as_mut()
            .filter(|a| a.completed.is_none() && a.retry.attempt > 0)
        else {
            return Ok(());
        };
        active.retry.budget = None;
        if !std::mem::take(&mut active.retry.active) && reason.is_none() {
            return Ok(());
        }
        let fact = TimelineFact::RetryPaused {
            id: active.retry_id(),
            reason,
        };
        self.timeline(fact).await
    }

    async fn finish_retry(&self, status: TurnStatus) -> Result<(), RuntimeError> {
        let Some(active) = self.active.as_ref().filter(|a| a.retry.attempt > 0) else {
            return Ok(());
        };
        use timeline::LifecycleOutcome;
        let outcome = match status {
            TurnStatus::Completed => LifecycleOutcome::Success,
            TurnStatus::Interrupted => LifecycleOutcome::Cancelled,
            TurnStatus::Failed => LifecycleOutcome::Failure,
            TurnStatus::InProgress => return Ok(()),
        };
        self.timeline(TimelineFact::RetryFinished {
            id: active.retry_id(),
            outcome,
            reason: (status == TurnStatus::Failed)
                .then(|| active.retry.final_reason.clone())
                .flatten(),
            covered_turn_end: None,
        })
        .await
    }

    async fn settle(&mut self) -> Result<(), RuntimeError> {
        let Some(active) = self.active.as_ref().filter(|a| a.rpc.is_none()) else {
            return Ok(());
        };
        let Some(status) = active.completed else {
            return Ok(());
        };
        if self.interrupt.as_ref().is_some_and(|rpc| rpc.id.is_some())
            || self
                .steer
                .as_ref()
                .is_some_and(|steer| !steer.lease.admitted())
        {
            return Ok(());
        }
        let operation = active.operation;
        let error_message =
            (status == TurnStatus::Failed && active.retry.attempt == 0).then(|| {
                active
                    .retry
                    .final_reason
                    .clone()
                    .unwrap_or_else(|| "Codex reported a failed turn".into())
            });
        let incomplete_compactions = active
            .items
            .iter()
            .filter(|(_, item)| item.compaction && item.state != ItemState::Completed)
            .map(|(id, _)| format!("{}:{id}", active.id.as_deref().unwrap_or_default()))
            .collect::<Vec<_>>();
        self.resolve_interaction("turn ended").await?;
        for id in incomplete_compactions {
            self.timeline(TimelineFact::CompactionFinished {
                id,
                model_name: None,
                error: Some("Codex did not complete native compaction".into()),
            })
            .await?;
        }
        self.timeline(TimelineFact::TurnEnd {
            reason: Some(status.label().into()),
            error_message,
            error_code: None,
        })
        .await?;
        self.timeline(TimelineFact::RunFinished).await?;
        self.interaction(
            Some(operation),
            InteractionEvent::PromptSettlement {
                request_id: operation.0.to_string(),
                session_id: self.thread.clone(),
                confirmed: true,
            },
        )
        .await?;
        self.status(AgentStatus::Idle).await?;
        if let Some(id) = self.active.take().and_then(|active| active.id) {
            self.remember_turn(id);
        }
        let interrupted = self.interrupt.take().is_some();
        if let Some(steer) = self.steer.take() {
            if interrupted {
                return self
                    .output
                    .send(
                        Some(steer.lease.operation()),
                        RuntimeEventKind::SteerUnresolved,
                    )
                    .await;
            }
            return Err(uncertain(
                "Codex ended the turn without confirming steering consumption; do not replay it",
            ));
        }
        Ok(())
    }

    fn remember_turn(&mut self, id: String) {
        if self.retired_turns.len() == RETIRED_TURNS {
            self.retired_turns.pop_front();
        }
        self.retired_turns.push_back(id);
    }

    fn owns(&self, thread: &str, turn: &str) -> bool {
        thread == self.thread && self.active.as_ref().and_then(|a| a.id.as_deref()) == Some(turn)
    }

    fn collect_output(&mut self, delta: Delta) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        collect_tail(&active.items, &mut active.output, delta);
    }

    async fn project_item(&mut self, mut item: Value, completed: bool) -> Result<(), RuntimeError> {
        protocol::discard_image_result(&mut item);
        let Some(active) = self.active.as_mut() else {
            return Ok(());
        };
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| fault("Invalid Codex item identity"))?;
        let key = format!("{}:{id}", active.id.as_deref().unwrap_or_default());
        let turn = active.turn;
        let entry = active.item(id)?;
        let previous = entry.state;
        if previous == ItemState::Completed || (!completed && previous == ItemState::Started) {
            return Ok(());
        }
        let step = entry.step;
        entry.state = if completed {
            ItemState::Completed
        } else {
            ItemState::Started
        };
        if item["type"] == "subAgentActivity" {
            return self
                .output
                .send(
                    Some(active.operation),
                    RuntimeEventKind::NativeCollaboration,
                )
                .await;
        }
        if self.shared_steering && compaction_item(&item).is_some() {
            entry.compaction = true;
            let owner = active
                .id
                .clone()
                .ok_or_else(|| fault("Compaction item has no native turn"))?;
            if completed {
                self.compaction_completed(&owner, id).await?;
                self.timeline(TimelineFact::CompactionFinished {
                    id: key,
                    model_name: None,
                    error: None,
                })
                .await?;
            } else {
                self.timeline(TimelineFact::CompactionStarted {
                    id: key,
                    model_name: None,
                })
                .await?;
            }
            return Ok(());
        }
        let tool = protocol::tool_call(&item, key.clone(), entry.tool.as_ref());
        let changed = tool.as_ref() != entry.tool.as_ref();
        if completed {
            entry.tool = None;
            active.file_reviews.remove(id);
        } else {
            entry.tool = tool.clone();
        }
        if !completed && active.file_reviews.len() < 8 {
            if let Some(fields) = interaction::file_fields(&item) {
                active.file_reviews.insert(id.into(), fields);
            }
        }
        let call = tool.filter(|_| changed).map(|call| call.fact());
        let resumed = call.is_some()
            || match item["type"].as_str() {
                Some("agentMessage" | "plan") => {
                    item["text"].as_str().is_some_and(|s| !s.trim().is_empty())
                }
                Some("reasoning") => ["summary", "content"].iter().any(|key| {
                    item[*key].as_array().is_some_and(|parts| {
                        parts
                            .iter()
                            .any(|part| part.as_str().is_some_and(|s| !s.trim().is_empty()))
                    })
                }),
                _ => false,
            };
        let facts = if completed {
            let (tail, truncated) = active.output.remove(id).unwrap_or_default();
            [
                call,
                protocol::item_fact(&item, Some(turn), step)
                    .or_else(|| protocol::tool_result(&item, key, &tail, truncated)),
            ]
        } else {
            [call, None]
        };
        if resumed {
            self.recover_retry().await?;
        }
        if completed {
            self.observe_client_input(&item).await?;
            if self.shared_steering
                && item["type"] == "userMessage"
                && item["clientId"].as_str().is_some_and(|id| {
                    id.starts_with(&self.client_input_prefix())
                        && self
                            .active
                            .as_ref()
                            .is_some_and(|active| id != self.client_input_id(active.operation))
                })
            {
                return Ok(());
            }
        }
        for fact in facts.into_iter().flatten() {
            self.output
                .send(
                    self.active.as_ref().map(|active| active.operation),
                    project_fact(self.shared_steering, &item, fact),
                )
                .await?;
        }
        Ok(())
    }

    async fn list_sessions(
        &self,
        wire: &mut Wire,
        operation: OperationId,
    ) -> Result<(), RuntimeError> {
        let page: Page<Thread> = decode_value(
            wire.exchange(
                "thread/list",
                json!({"limit":100,"archived":false,"cwd":self.cwd}),
            )
            .await?,
        )?;
        if page.data.len() > 100 || page.next_cursor.is_some() {
            return Err(unsupported("Codex session list exceeds the current bounded discovery surface; use an exact thread ID"));
        }
        let sessions = page
            .data
            .into_iter()
            .filter(|thread| thread.cwd == self.cwd)
            .map(|thread| SessionSummary {
                id: thread.id,
                title: thread.name.unwrap_or(thread.preview),
                live: matches!(thread.status, ThreadStatus::Active),
                created_at: thread.created_at,
                modified_at: None,
            })
            .collect();
        self.send(
            Some(operation),
            AgentEvent::Session(SessionEvent::List {
                sessions,
                titles_pending: false,
            }),
        )
        .await
    }

    async fn send(
        &self,
        operation: Option<OperationId>,
        event: AgentEvent,
    ) -> Result<(), RuntimeError> {
        self.output
            .send(operation, RuntimeEventKind::Agent(event))
            .await
    }
    async fn interaction(
        &self,
        operation: Option<OperationId>,
        event: InteractionEvent,
    ) -> Result<(), RuntimeError> {
        self.send(operation, AgentEvent::Interaction(event)).await
    }
    async fn status(&self, status: AgentStatus) -> Result<(), RuntimeError> {
        self.send(
            self.active.as_ref().map(|a| a.operation),
            AgentEvent::Session(SessionEvent::Status(status)),
        )
        .await
    }
    async fn timeline(&self, fact: TimelineFact) -> Result<(), RuntimeError> {
        self.send(
            self.active.as_ref().map(|a| a.operation),
            AgentEvent::Timeline(TimelineEvent::Append(history::record(fact))),
        )
        .await
    }
    async fn catalog(&self, operation: Option<OperationId>) -> Result<(), RuntimeError> {
        self.send(
            operation,
            AgentEvent::Catalog(CatalogEvent::Models {
                providers: self.models.clone(),
                current: self.current.clone(),
            }),
        )
        .await
    }
}

fn item_entry<'a>(
    items: &'a mut HashMap<String, Item>,
    id: &str,
) -> Result<&'a mut Item, RuntimeError> {
    if !protocol::valid_id(id) {
        return Err(fault("Invalid Codex item identity"));
    }
    let step = items.len() as u64 + 1;
    match items.entry(id.into()) {
        std::collections::hash_map::Entry::Occupied(entry) => Ok(entry.into_mut()),
        std::collections::hash_map::Entry::Vacant(entry) if step <= MAX_ITEMS as u64 => Ok(entry
            .insert(Item {
                step,
                state: ItemState::Observed,
                tool: None,
                compaction: false,
            })),
        _ => Err(fault("Codex turn exceeded its item ledger bound")),
    }
}

fn collect_tail(
    items: &HashMap<String, Item>,
    output: &mut HashMap<String, (String, bool)>,
    delta: Delta,
) {
    if !items
        .get(&delta.item_id)
        .is_some_and(|item| item.state == ItemState::Started)
        || output.len() >= MAX_BUFFERED_TOOLS && !output.contains_key(&delta.item_id)
    {
        return;
    }
    let (tail, truncated) = output.entry(delta.item_id).or_default();
    let (text, dropped) = protocol::text_tail(&delta.delta, TOOL_TAIL_BYTES);
    let remove = tail.ceil_char_boundary((tail.len() + text.len()).saturating_sub(TOOL_TAIL_BYTES));
    tail.drain(..remove);
    tail.push_str(text);
    *truncated |= dropped || remove != 0;
}

fn project_fact(capture: bool, item: &Value, fact: TimelineFact) -> RuntimeEventKind {
    let payload = capture
        .then(|| match &fact {
            TimelineFact::ToolCall(_) => item.get("arguments").or_else(|| {
                (item["type"] == "commandExecution")
                    .then(|| item.get("command"))
                    .flatten()
            }),
            TimelineFact::ToolResult { .. } if item["type"] != "imageGeneration" => item
                .get("result")
                .filter(|v| !v.is_null())
                .or_else(|| item.get("aggregatedOutput"))
                .or_else(|| item.get("contentItems")),
            _ => None,
        })
        .flatten()
        .filter(|v| !v.is_null());
    let record = history::record(fact);
    match payload {
        Some(payload) => RuntimeEventKind::CapturedTool {
            record,
            payload: payload.clone(),
        },
        None => RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
    }
}

fn prompt_parts(prompt: PromptInput) -> Result<Vec<Value>, RuntimeError> {
    if prompt.is_empty() || prompt.parts.len() > 64 {
        return Err(RuntimeError::new(
            Rejected,
            "Codex requires a non-empty, bounded prompt",
        ));
    }
    let mut parts = Vec::new();
    let mut bytes = 0;
    for part in prompt.parts {
        let PromptPart::Text(text) = part else {
            return Err(unsupported("Codex image submission is not qualified"));
        };
        bytes += text.len();
        if bytes > MAX_OUTBOUND_FRAME / 2 {
            return Err(RuntimeError::new(
                Rejected,
                "Codex prompt exceeds its byte limit",
            ));
        }
        if parts.is_empty() && text.trim_start().starts_with('/') {
            return Err(unsupported(
                "Native slash commands are not supported by this Codex adapter",
            ));
        }
        parts.push(json!({"type":"text","text":text,"textElements":[]}));
    }
    Ok(parts)
}

fn prompt_params(thread: &str, parts: Vec<Value>, guidance: &[String]) -> Value {
    let mut params = json!({"threadId":thread,"input":parts});
    if !guidance.is_empty() {
        let context = codex_additional_context(guidance)
            .into_iter()
            .map(|(key, value)| (key, json!({"kind":"application", "value":value})))
            .collect::<serde_json::Map<_, _>>();
        params["additionalContext"] = Value::Object(context);
    }
    params
}

fn live_turn_level(
    managed: Option<&(e_runtime::LivePermissions, bool)>,
) -> Option<e_runtime::PermissionLevel> {
    managed
        .filter(|(_, eligible)| *eligible)
        .map(|(source, _)| source.level())
}

fn configure_turn(
    params: &mut Value,
    sandbox: Option<&Sandbox>,
    level: Option<e_runtime::PermissionLevel>,
) {
    use e_runtime::PermissionLevel::*;
    if let Some(sandbox) = sandbox {
        sandbox.configure_turn(params);
    } else if let Some(level) = level {
        params["approvalPolicy"] = json!(if level == Full { "never" } else { "on-request" });
        params["approvalsReviewer"] = json!(if level == Automatic {
            "auto_review"
        } else {
            "user"
        });
        params["sandboxPolicy"] = if level == Full {
            json!({"type":"dangerFullAccess"})
        } else {
            json!({"type":"readOnly","networkAccess":false})
        };
    }
}

fn bind_turn(active: &mut Active, turn: &Turn) -> Result<(), RuntimeError> {
    if turn.id.is_empty()
        || turn.id.len() > 256
        || active.id.as_ref().is_some_and(|id| id != &turn.id)
    {
        return Err(uncertain(
            "Codex returned conflicting native turn identities; do not replay the prompt",
        ));
    }
    if active.id.is_none() {
        active.id = Some(turn.id.clone());
    }
    Ok(())
}

async fn read_thread(
    wire: &mut impl super::wire::Exchange,
    thread: &str,
) -> Result<Thread, RuntimeError> {
    let result: ThreadRead = decode_value(
        wire.exchange(
            "thread/read",
            json!({"threadId":thread,"includeTurns":false}),
        )
        .await?,
    )?;
    if result.thread.id != thread {
        return Err(fault("Codex read returned a different thread"));
    }
    Ok(result.thread)
}

fn uncertain(message: &'static str) -> RuntimeError {
    RuntimeError::new(Uncertain, message)
}
fn unsupported(message: &'static str) -> RuntimeError {
    RuntimeError::new(Unsupported, message)
}
fn available(constraint: &str) -> Support {
    Support::Available {
        constraints: vec![constraint.into()],
    }
}
fn unqualified(message: &'static str) -> Support {
    Support::Unavailable(message.into())
}
