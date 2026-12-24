//! Stage 2 endpoint. Do not feed operation batches to the ordered ingress actor.
mod controls;
mod reverse;
mod turn;

use std::{
    io,
    sync::{Arc, OnceLock},
};

use e_agent_adapter::dispatch as sdk;
use e_agent_adapter::dispatch::{
    Effect, Feature, FeatureSlots, Features, Incoming, McpSlots, Protocol, Slot,
};
use e_runtime::{
    operation::{Attempt, Fact, HoldReason, Refusal, Scope, Target},
    DispatchEndpoint,
};
use serde::Serialize;

use super::*;

struct Codex;

type Lease<Q> = sdk::OpLease<Codex, Q>;
type Context = sdk::Context<Codex>;
type View<'a> = sdk::View<'a, Codex>;
type Hooks = sdk::Hooks<Codex>;
type FrameOut = sdk::Frame<Codex>;
type Result<T> = sdk::Result<T>;

struct State {
    session: Session,
    runs: turn::Runs,
    route: controls::Route,
    read: controls::Readback,
}

struct Session {
    thread: Arc<str>,
    cwd: String,
    shared: bool,
    sandbox: Option<Sandbox>,
    guidance: Vec<String>,
    permissions: Option<crate::CodexPermissions>,
    live_turn_policy: bool,
    local_environment: bool,
    command_approvals: bool,
}

impl Session {
    fn level(&self) -> Option<e_runtime::PermissionLevel> {
        self.permissions
            .as_ref()
            .map(crate::CodexPermissions::level)
    }

    fn turn_level(&self) -> Option<e_runtime::PermissionLevel> {
        self.live_turn_policy.then(|| self.level()).flatten()
    }
}

enum Domain<'a> {
    Run(&'a Session, &'a mut turn::Runs),
    Route(&'a Session, &'a mut controls::Route),
    Read(&'a mut controls::Readback),
    Compact(&'a Session, &'a mut turn::Runs),
    Local,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Selector {
    Turn,
    Settings,
    Closed,
    Reverse,
}

#[derive(Clone, Eq, PartialEq, Hash)]
struct Rpc {
    thread: Arc<str>,
    id: Id,
}

enum Message {
    Reply(ValueOrError),
    Notice(String, Value),
    Reverse {
        id: Id,
        method: String,
        params: Value,
    },
}

type ValueOrError = std::result::Result<Value, i64>;

impl Protocol for Codex {
    type State = State;
    type Domain<'a> = Domain<'a>;
    type Selector = Selector;
    type Rpc = Rpc;
    type Message = Message;
    type Baseline = ();
    const MAX_FRAME: usize = MAX_OUTBOUND_FRAME;
    const MAX_RECEIPT: usize = 8 * 1024 * 1024;

    fn domain(s: &mut State, slot: Slot) -> Domain<'_> {
        match slot {
            Slot::Prompt
            | Slot::Steer
            | Slot::Interrupt
            | Slot::ToolDecision
            | Slot::Answers
            | Slot::CancelQuestions => Domain::Run(&s.session, &mut s.runs),
            Slot::ModelSet => Domain::Route(&s.session, &mut s.route),
            Slot::Compact => Domain::Compact(&s.session, &mut s.runs),
            Slot::ListSessions | Slot::McpGet | Slot::McpReload | Slot::ExportHistory => {
                Domain::Read(&mut s.read)
            }
            _ => Domain::Local,
        }
    }

    fn validate(
        s: &State,
        slot: Slot,
        target: Target,
        scope: Option<&Scope>,
    ) -> std::result::Result<(), Refusal> {
        if slot == Slot::Interrupt
            && s.runs
                .compact
                .as_ref()
                .and_then(|op| op.key.run)
                .is_some_and(|run| target == Target::Run(run))
        {
            return Err(Refusal::Unavailable {
                reason: HoldReason::NoForeground,
                observed_revision: 0,
            });
        }
        if !allowed(&s.session, slot) {
            return Err(Refusal::Failed(RuntimeError::new(
                Rejected,
                "Operation is not available on this Codex binding",
            )));
        }
        if matches!(
            slot,
            Slot::ToolDecision | Slot::Answers | Slot::CancelQuestions
        ) && !s.runs.reviews.validate(target, scope)
        {
            return Err(Refusal::Failed(blocked(
                "Codex decision is no longer pending for this binding",
            )));
        }
        Ok(())
    }

    fn permitted(s: &State, key: Attempt, slot: Slot, _: u64) -> bool {
        allowed(&s.session, slot)
            && match slot {
                Slot::Prompt | Slot::Steer | Slot::Interrupt => {
                    s.runs.permitted(&s.session, key, slot)
                }
                Slot::ToolDecision | Slot::Answers | Slot::CancelQuestions => {
                    s.runs.reviews.permitted(&s.session, key)
                }
                Slot::ModelSet => s.route.target.as_ref().is_some_and(|p| p.key == key),
                _ => true,
            }
    }

    fn take_refusal(s: &mut State, token: u64) -> Result<Option<Vec<u8>>> {
        s.runs.reviews.take_refusal(token)
    }

    fn reply_written(
        domain: Domain<'_>,
        decision: &e_runtime::operation::DecisionKey,
    ) -> Result<Vec<InteractionEvent>> {
        let Domain::Run(_, runs) = domain else {
            unreachable!()
        };
        let stopping = runs.stopping(decision.owner);
        Ok(runs.reviews.reply_written(decision, stopping))
    }

    fn bytes(fact: &Fact) -> usize {
        const BASE: usize = 2048;
        BASE.saturating_add(match fact {
            Fact::Evidence(kind) => match &**kind {
                RuntimeEventKind::Agent(event) => encoded_size(event),
                RuntimeEventKind::SteerConsumed(record) => encoded_size(record),
                RuntimeEventKind::CapturedTool { record, payload } => {
                    encoded_size(record).saturating_add(value_size(payload))
                }
                RuntimeEventKind::HistoryExport(export) => {
                    export.source_id.capacity()
                        + export.head_turn.as_ref().map_or(0, String::capacity)
                        + export.items.capacity() * size_of::<e_runtime::HistoryItem>()
                        + export.omissions.capacity() * size_of::<e_runtime::HistoryOmission>()
                        + export
                            .items
                            .iter()
                            .map(|item| {
                                item.item_id.capacity()
                                    + item.turn_id.capacity()
                                    + match &item.content {
                                        e_runtime::HistoryContent::Assistant(text)
                                        | e_runtime::HistoryContent::User(text) => text.capacity(),
                                    }
                            })
                            .sum::<usize>()
                }
                RuntimeEventKind::NativeInputAnchor(id) => id.capacity(),
                RuntimeEventKind::Error(error) => error.message.capacity(),

                RuntimeEventKind::NativeCompaction(NativeCompaction { reusable: None, .. })
                | RuntimeEventKind::NativeCollaboration
                | RuntimeEventKind::Retrying(_)
                | RuntimeEventKind::NativeControlFinished
                | RuntimeEventKind::SteerUnresolved => 0,
                _ => usize::MAX,
            },
            Fact::RouteConfirmed(model) => encoded_size(model),
            Fact::Refused(Refusal::Failed(error) | Refusal::Uncertain(error)) => {
                error.message.capacity()
            }
            _ => 0,
        })
    }
}

fn encoded_size(value: &impl Serialize) -> usize {
    struct Count(usize);
    impl io::Write for Count {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0 = self.0.saturating_add(buf.len());
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value).map_or(usize::MAX, |()| count.0.saturating_mul(3))
}

fn value_size(value: &Value) -> usize {
    // Account for container allocations as well as payload text (small JSON
    // values can take much more space in memory than their serialized size).
    match value {
        Value::Array(values) => {
            values.capacity() * size_of::<Value>() + values.iter().map(value_size).sum::<usize>()
        }
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| {
                8 * (size_of::<String>() + size_of::<Value>()) + key.capacity() + value_size(value)
            })
            .sum(),
        Value::String(text) => text.capacity(),
        _ => 0,
    }
}

fn allowed(session: &Session, slot: Slot) -> bool {
    match slot {
        Slot::Steer | Slot::Compact => session.shared && session.sandbox.is_none(),
        Slot::ModelSet => session.shared,
        Slot::ToolDecision => session.command_approvals && session.sandbox.is_none(),
        Slot::Answers | Slot::CancelQuestions => session.sandbox.is_none(),
        Slot::ExportHistory | Slot::ListSessions | Slot::McpGet | Slot::McpReload => {
            session.sandbox.is_none()
        }
        _ => true,
    }
}

fn handler<Q>(
    start: fn(Context, Lease<Q>, Q) -> sdk::Workflow,
    register: fn(&mut Hooks),
) -> sdk::Handler<Codex, Q> {
    sdk::Handler { start, register }
}

fn table() -> Result<Arc<Features<Codex>>> {
    use Feature::{Supported, Unsupported};
    static TABLE: OnceLock<Result<Arc<Features<Codex>>>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            Features::try_new(FeatureSlots {
                prompt: handler(turn::prompt, turn::register_prompt),
                interrupt: handler(turn::interrupt, turn::register_interrupt),
                steering: Supported(handler(turn::steer, turn::register_steer)),
                withdrawal: Unsupported,
                clear_asap: Unsupported,
                model_get: Supported(sdk::Handler::snapshot()),
                model_set: Supported(handler(controls::model_set, controls::register_route)),
                ping: Supported(sdk::Handler::snapshot()),
                capture_prompt_state: Unsupported,
                record: Unsupported,
                command: Unsupported,
                compact: Supported(handler(controls::compact, controls::register_compact)),
                compaction_route: Unsupported,
                reload: Unsupported,
                decide_approval: Supported(handler(reverse::decide, |_| {})),
                approval_answer: Unsupported,
                answer_questions: Supported(handler(reverse::answer, |_| {})),
                cancel_questions: Supported(handler(reverse::cancel, |_| {})),
                mcp: McpSlots {
                    get: Supported(handler(controls::mcp_get, controls::register_read)),
                    save: Unsupported,
                    action: Unsupported,
                    reload: Supported(handler(controls::mcp_reload, controls::register_read)),
                    continuation: Unsupported,
                },
                generate_text: Unsupported,
                history: Unsupported,
                export_history: Supported(handler(controls::export, controls::register_read)),
                prepare_branch: Unsupported,
                attach: Unsupported,
                list_sessions: Supported(handler(controls::list, controls::register_read)),
                new_input: Unsupported,
                host_tool_response: Unsupported,
            })
            .map(Arc::new)
        })
        .clone()
}

pub(crate) fn spawn(
    factory: crate::CodexFactory,
    mut launch: LaunchRequest,
    permissions: Option<crate::CodexPermissions>,
) -> Result<e_runtime::RuntimeHandle> {
    use e_runtime::{ExecutionBoundary, LaunchPolicy};
    if let Some(source) = &permissions {
        if launch.execution != ExecutionBoundary::Native
            || launch.policy != LaunchPolicy::NativeDefault
        {
            return Err(blocked(
                "Managed Codex requires a native launch and one I/O-free permission source",
            ));
        }
        let source = source.clone();
        launch.policy =
            LaunchPolicy::Managed(e_runtime::LivePermissions::new(move || source.level()));
    } else if launch.execution == ExecutionBoundary::Native
        && matches!(launch.policy, LaunchPolicy::Managed(_))
    {
        return Err(blocked(
            "Staged Codex dispatch requires an I/O-free live permission source",
        ));
    }
    let table = table()?;
    Ok(e_runtime::spawn_dispatch_runtime(
        launch.binding,
        move |endpoint| run(table, factory, launch, permissions, endpoint),
    ))
}

async fn run(
    table: Arc<Features<Codex>>,
    factory: crate::CodexFactory,
    launch: LaunchRequest,
    permissions: Option<crate::CodexPermissions>,
    mut endpoint: DispatchEndpoint,
) -> Result<()> {
    if *endpoint.shutdown.borrow() {
        return Ok(());
    }
    let budget = startup_budget(BackendId::Codex, Instant::now().into_std());
    let executable = tokio::select! {
        biased;
        _ = endpoint.shutdown.wait_for(|b| *b) => return Ok(()),
        result = factory.probe_executable(&launch.cwd) => result?,
    };
    let mut wire = Wire::spawn(&executable, &launch.cwd)?;
    let shared_steering = factory.shared_steering;
    let mut startup = Actor::new(
        endpoint.events.clone(),
        factory.command_approvals,
        shared_steering,
    );
    let ready = tokio::select! {
        biased;
        _ = endpoint.shutdown.wait_for(|b| *b) => None,
        result = timeout_at(budget.deadline().into(), async {
            startup.start(&mut wire, &launch, factory.delegated_child).await?;
            startup.output.send(None, RuntimeEventKind::Ready(startup.capabilities())).await
        }) => {
            Some(result.map_err(|_| uncertain("Codex startup deadline elapsed")).and_then(|r| r))
        },
    };
    match ready {
        Some(Ok(())) => {}
        Some(Err(error)) => return wire.shutdown().await.and(Err(error)),
        None => return wire.shutdown().await,
    }
    let thread: Arc<str> = startup.thread.into();
    let state = State {
        session: Session {
            thread: thread.clone(),
            cwd: startup.cwd,
            shared: shared_steering,
            sandbox: startup.sandbox,
            guidance: startup.system_guidance,
            permissions,
            live_turn_policy: startup.live_turn_policy,
            local_environment: startup.local_environment,
            command_approvals: startup.command_approvals,
        },
        route: controls::Route {
            current: startup.current,
            models: startup.models,
            target: None,
        },
        read: controls::Readback::default(),
        runs: turn::Runs::default(),
    };
    let (writer, mut reader, process, startup_last_id) = wire.into_dispatch();
    let shutdown = endpoint.shutdown.clone();
    let trace = crate::policy::trace_enabled();
    let binding = launch.binding;
    sdk::Driver::new(BackendId::Codex, endpoint, table, state)
        .run(
            writer,
            move |tx| async move {
                loop {
                    let incoming = match reader.read().await? {
                        Frame::Response {
                            id: Id::Number(n), ..
                        } if (1..=startup_last_id).contains(&n) => continue,
                        Frame::Response { id, result } => Incoming::Response(
                            Rpc {
                                thread: thread.clone(),
                                id,
                            },
                            Message::Reply(result),
                        ),
                        Frame::Request { id, method, params } => {
                            if trace {
                                let kind = match method.as_str() {
                                    "item/commandExecution/requestApproval" => "command",
                                    "item/fileChange/requestApproval" => "file",
                                    "item/permissions/requestApproval" => "permissions",
                                    interaction::mcp::METHOD => "elicitation",
                                    _ => "other",
                                };
                                eprintln!(
                                    "codex policy binding={}:{} reverse={kind}",
                                    binding.instance, binding.epoch
                                );
                            }
                            Incoming::Reverse(
                                vec![Selector::Reverse],
                                Message::Reverse { id, method, params },
                            )
                        }
                        Frame::Notification { method, mut params } => {
                            match method.as_str() {
                                "item/started" | "item/completed" => {
                                    if let Some(item) = params.get_mut("item") {
                                        protocol::discard_image_result(item);
                                    }
                                }
                                "turn/started" | "turn/completed" => {
                                    if let Some(items) = params
                                        .pointer_mut("/turn/items")
                                        .and_then(Value::as_array_mut)
                                    {
                                        for item in items {
                                            protocol::discard_image_result(item);
                                        }
                                    }
                                }
                                _ => {}
                            }
                            let selector = match method.as_str() {
                                "thread/settings/updated" => Selector::Settings,
                                "thread/closed" => Selector::Closed,
                                "turn/started"
                                | "turn/completed"
                                | "serverRequest/resolved"
                                | "item/started"
                                | "item/completed"
                                | "error"
                                | "item/agentMessage/delta"
                                | "item/reasoning/summaryTextDelta"
                                | "item/reasoning/textDelta"
                                | "item/plan/delta"
                                | "item/commandExecution/outputDelta"
                                | "item/fileChange/outputDelta" => Selector::Turn,
                                _ => continue,
                            };
                            Incoming::Notification(vec![selector], Message::Notice(method, params))
                        }
                    };
                    tx.send(incoming)
                        .await
                        .map_err(|_| fault("Codex driver closed"))?;
                }
            },
            Box::pin(super::super::wire::cleanup(process)),
            |slot| match slot {
                Slot::Compact => Duration::from_secs(300),
                Slot::Interrupt => Duration::from_secs(100),
                _ => RPC_TIMEOUT,
            },
        )
        .await?;
    // The SDK may return Ok after an explicit Hold. A normal worker exit here
    // must correspond to shutdown, not a held effect or a lost native peer.
    if !*shutdown.borrow() {
        return Err(uncertain("Codex retired before orderly shutdown"));
    }
    Ok(())
}

fn native_frame(
    thread: Arc<str>,
    key: Attempt,
    sequence: u32,
    method: &'static str,
    params: Value,
) -> Result<FrameOut> {
    let id = Id::Text(format!("e-op-{}-{sequence}", key.operation.0));
    Ok(FrameOut {
        bytes: super::super::wire::encode(&json!({"id":id,"method":method,"params":params}))?,
        rpc: Some(Rpc { thread, id }),
        deadline: Instant::now() + RPC_TIMEOUT,
    })
}

fn evidence(event: RuntimeEventKind) -> Fact {
    Fact::evidence(event)
}
fn agent(event: AgentEvent) -> Fact {
    evidence(RuntimeEventKind::Agent(event))
}
fn interaction(event: InteractionEvent) -> Fact {
    agent(AgentEvent::Interaction(event))
}
fn status(status: AgentStatus) -> Fact {
    agent(AgentEvent::Session(SessionEvent::Status(status)))
}
fn timeline(fact: TimelineFact) -> Fact {
    agent(AgentEvent::Timeline(TimelineEvent::Append(
        history::record(fact),
    )))
}
fn terminal_error(key: Attempt, error: RuntimeError) -> Effect {
    Effect::Terminal(key, Fact::Refused(Refusal::Failed(error)))
}
fn blocked(message: &'static str) -> RuntimeError {
    RuntimeError::new(Rejected, message)
}
fn lifecycle_timeout(_: Domain<'_>, _: &View<'_>, _: Option<&Message>) -> Result<sdk::Effects> {
    Err(uncertain(
        "Codex operation timed out without qualified native evidence",
    ))
}
fn lifecycle_cleanup(_: Domain<'_>, _: &View<'_>, _: Option<&Message>) -> Result<sdk::Effects> {
    Ok(vec![])
}
fn transferred(_: Domain<'_>, _: &View<'_>, _: Option<&Message>) -> Result<sdk::Effects> {
    Ok(vec![])
}
fn transfer_hooks(hooks: &mut Hooks) {
    hooks.transferable(transferred);
    hooks.on_timeout(lifecycle_timeout);
    hooks.on_cleanup(lifecycle_cleanup);
}

fn reply(msg: Option<&Message>) -> Result<&ValueOrError> {
    match msg {
        Some(Message::Reply(result)) => Ok(result),
        _ => Err(fault("Invalid Codex response routing")),
    }
}

fn step(view: &View<'_>) -> Result<sdk::Step> {
    match view.cause {
        sdk::Cause::Response(step) => Ok(step),
        _ => Err(fault("Missing Codex response step")),
    }
}
