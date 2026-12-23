//! Pi's staged worker. The ordered operation-batch consumer must be installed before cutover.
mod foreground;
mod review;
mod route;
mod steering;
mod text;
mod transport;

use std::{
    io,
    mem::size_of,
    sync::{Arc, OnceLock},
    time::Duration,
};

use e_agent_adapter::dispatch::*;
use e_runtime::{
    agent::{AgentEvent, AgentStatus, SessionEvent},
    operation::*,
    BackendId, Binding, ExecutionBoundary, OperationId, RuntimeError, RuntimeErrorKind,
    RuntimeEventKind, RuntimeHandle,
};
use serde_json::Value;
use tokio::time::Instant;

use crate::{
    adapter::PiAdapter,
    process::PiLaunchOptions,
    protocol::{self, RpcCommand, RpcRecord},
};

const MAX_FRAME: usize = 8 * 1024 * 1024;
const MAX_RECEIPT: usize = 2 * 1024 * 1024;

pub(super) fn open(binding: Binding, launch: PiLaunchOptions) -> Result<RuntimeHandle> {
    launch.validate_execution()?;
    if launch.app_bridge.is_some() {
        return Err(rejected(
            "Pi's application callbacks are not yet qualified on dispatch",
        ));
    }
    let table = table()?;
    Ok(e_runtime::spawn_dispatch_runtime(
        binding,
        move |endpoint| transport::run(endpoint, table, launch),
    ))
}

fn budget(slot: Slot) -> Duration {
    match slot {
        // Pi has no kernel prompt-lifetime timeout. The SDK requires a finite
        // lease; admission and abort still have their own shorter frame budgets.
        Slot::Prompt | Slot::Command => Duration::from_secs(60 * 60),
        Slot::Steer | Slot::Withdraw => Duration::from_secs(15),
        Slot::Interrupt => Duration::from_secs(40),
        _ => Duration::from_secs(30),
    }
}

struct Pi;
struct State {
    wire: Wire,
    execution: ExecutionBoundary,
    shared: bool,
    projector: PiAdapter,
    run: foreground::State,
    steering: steering::State,
    review: review::State,
    route: route::State,
    text: text::State,
}

struct Wire {
    session: String,
    next_id: u64,
}

struct Domain<'a> {
    wire: &'a mut Wire,
    feature: DomainState<'a>,
}

enum DomainState<'a> {
    Foreground(foreground::Domain<'a>),
    Stop(&'a mut foreground::State),
    Steering(&'a mut steering::State),
    Review(&'a mut review::State),
    Route(route::Domain<'a>),
    Text(&'a mut text::State),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RpcId {
    session: String,
    wire_id: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Selector {
    Run,
    Stream,
    ToolRequest,
    ToolReceipt,
    PermissionReady,
    SteerStatus,
    SteerMessage,
    PrivateText,
    Ignored,
}

impl Protocol for Pi {
    type State = State;
    type Domain<'a> = Domain<'a>;
    type Selector = Selector;
    type Rpc = RpcId;
    type Message = RpcRecord;
    type Baseline = e_runtime::agent::ModelSelection;
    const MAX_FRAME: usize = MAX_FRAME;
    const MAX_RECEIPT: usize = MAX_RECEIPT;

    fn domain(state: &mut State, slot: Slot) -> Domain<'_> {
        let feature = match slot {
            Slot::Prompt | Slot::Command => DomainState::Foreground(foreground::Domain {
                run: &mut state.run,
                projector: &mut state.projector,
                review: &mut state.review,
                steering: &state.steering,
            }),
            Slot::Interrupt => DomainState::Stop(&mut state.run),
            Slot::Steer | Slot::Withdraw => DomainState::Steering(&mut state.steering),
            Slot::ToolDecision => DomainState::Review(&mut state.review),
            Slot::Generate => DomainState::Text(&mut state.text),
            _ => DomainState::Route(route::Domain {
                state: &mut state.route,
                projector: &mut state.projector,
            }),
        };
        Domain {
            wire: &mut state.wire,
            feature,
        }
    }

    fn validate(
        state: &State,
        slot: Slot,
        target: Target,
        scope: Option<&Scope>,
    ) -> std::result::Result<(), Refusal> {
        let fail = |message| Err(Refusal::Failed(rejected(message)));
        if state.execution != ExecutionBoundary::Native
            && !matches!(
                slot,
                Slot::Prompt | Slot::Interrupt | Slot::Ping | Slot::ModelGet
            )
        {
            return fail("Read-only Pi does not expose native controls or decisions");
        }
        if matches!(slot, Slot::Steer | Slot::Withdraw | Slot::ToolDecision) && !state.shared {
            return fail("Pi's shared companion is not enabled on this binding");
        }
        if slot == Slot::ClearAsap && state.shared
            || slot == Slot::Attach && !state.route.can_attach()
        {
            return fail("Pi direct-session control is unavailable on this binding");
        }
        if slot == Slot::ToolDecision {
            let Some(Scope::Decision(key)) = scope else {
                return fail("Missing Pi tool decision scope");
            };
            if !state.review.matches(key)
                || target != Target::Run(key.owner.run.ok_or_else(|| Refusal::Failed(stale()))?)
            {
                return fail("Pi tool request is no longer pending");
            }
        }
        Ok(())
    }

    fn permitted(state: &State, key: Attempt, slot: Slot, step: u64) -> bool {
        if state.execution != ExecutionBoundary::Native
            && !matches!(
                slot,
                Slot::Prompt | Slot::Interrupt | Slot::Ping | Slot::ModelGet
            )
        {
            return false;
        }
        match slot {
            Slot::Prompt | Slot::Command => state.run.permits(key, &state.wire.session),
            Slot::Interrupt => state.run.permits_stop(key, &state.wire.session, step),
            Slot::Steer => {
                state.shared && state.run.steering_target(key) && state.steering.permits(key)
            }
            Slot::Withdraw => {
                state.shared
                    && state.run.withdrawal_target(key)
                    && (step == 0 || state.steering.permits_withdraw(key))
            }
            Slot::ToolDecision => state.shared && state.review.permits(key, &state.wire.session),
            Slot::ClearAsap => !state.shared,
            Slot::Attach => !state.shared && state.route.can_attach(),
            Slot::Generate => state.text.permits(key),
            _ => true,
        }
    }

    fn bytes(fact: &Fact) -> usize {
        let heap = match fact {
            Fact::Refused(Refusal::Failed(error) | Refusal::Uncertain(error)) => {
                error.message.capacity()
            }
            Fact::RouteConfirmed(route) => selection_bytes(route),
            Fact::Evidence(event) => match &**event {
                RuntimeEventKind::Agent(event) => serialized_bound(event),
                RuntimeEventKind::SteerConsumed(record) => serialized_bound(record),
                RuntimeEventKind::CapturedTool { record, payload } => {
                    serialized_bound(record).saturating_add(json_heap(payload))
                }
                RuntimeEventKind::NativeInputAnchor(anchor) => anchor.capacity(),
                RuntimeEventKind::SteerDeferred
                | RuntimeEventKind::SteerUnresolved
                | RuntimeEventKind::NativeControlFinished
                | RuntimeEventKind::PiRunAborted => 0,
                RuntimeEventKind::PromptCancelled {
                    request_id,
                    session_id,
                } => request_id.capacity().saturating_add(session_id.capacity()),
                _ => MAX_RECEIPT,
            },
            _ => 0,
        };
        size_of::<Projection>().saturating_add(heap)
    }
}

fn selection_bytes(route: &e_runtime::agent::ModelSelection) -> usize {
    route
        .provider
        .capacity()
        .saturating_add(route.model.capacity())
        .saturating_add(route.reasoning_effort.as_ref().map_or(0, String::capacity))
}

fn json_heap(value: &Value) -> usize {
    match value {
        Value::String(s) => s.capacity(),
        Value::Array(values) => values.iter().fold(
            values.capacity().saturating_mul(size_of::<Value>()),
            |sum, value| sum.saturating_add(json_heap(value)),
        ),
        Value::Object(map) => map.iter().fold(0usize, |sum, (key, value)| {
            sum.saturating_add(12 * size_of::<(String, Value)>())
                .saturating_add(key.capacity())
                .saturating_add(json_heap(value))
        }),
        _ => 0,
    }
}

// Normalized DTOs are built from bounded native data. Count both payload and
// container overhead: JSON also names every nested DTO/variant (including the
// contents omitted from serialization of one-time review automation).
fn serialized_bound(value: &impl serde::Serialize) -> usize {
    struct Count(usize);
    impl io::Write for Count {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0 = self.0.saturating_add(data.len());
            if self.0 > MAX_RECEIPT {
                return Err(io::Error::other("Pi projection too large"));
            }
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    if serde_json::to_writer(&mut count, value).is_err() {
        return MAX_RECEIPT;
    }
    count.0.saturating_mul(16)
}

fn table() -> Result<Arc<Features<Pi>>> {
    static TABLE: OnceLock<Result<Arc<Features<Pi>>>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            use Feature::{Supported, Unsupported};
            Features::try_new(FeatureSlots {
                prompt: foreground::PROMPT,
                interrupt: foreground::INTERRUPT,
                steering: Supported(steering::STEER),
                withdrawal: Supported(steering::WITHDRAW),
                clear_asap: Supported(route::CLEAR),
                model_get: Supported(route::MODELS),
                model_set: Supported(route::SET_MODEL),
                ping: Supported(route::PING),
                capture_prompt_state: Supported(route::CAPTURE),
                record: Supported(|state, _, slot| {
                    state.execution == ExecutionBoundary::Native
                        && matches!(slot, Slot::Prompt | Slot::Command)
                }),
                command: Supported(foreground::COMMAND),
                compact: Unsupported,
                compaction_route: Unsupported,
                reload: Unsupported,
                decide_approval: Supported(review::DECIDE),
                approval_answer: Unsupported,
                answer_questions: Unsupported,
                cancel_questions: Unsupported,
                mcp: McpSlots {
                    get: Unsupported,
                    save: Unsupported,
                    action: Unsupported,
                    reload: Unsupported,
                    continuation: Unsupported,
                },
                generate_text: Supported(text::GENERATE),
                history: Unsupported,
                export_history: Unsupported,
                prepare_branch: Unsupported,
                attach: Supported(route::ATTACH),
                list_sessions: Unsupported,
                new_input: Unsupported,
                host_tool_response: Unsupported,
            })
            .map(Arc::new)
        })
        .clone()
}

impl Wire {
    fn frame(&mut self, command: RpcCommand, limit: Duration) -> Result<Frame<Pi>> {
        let mut value = serde_json::to_value(command).map_err(|_| stale())?;
        let method = value["type"].as_str().ok_or_else(stale)?;
        self.next_id = self.next_id.checked_add(1).ok_or_else(uncertain)?;
        let id = format!("e-dispatch/{}/{method}/{}", self.session, self.next_id);
        value["id"] = Value::String(id.clone());
        let mut bytes = serde_json::to_vec(&value).map_err(|_| stale())?;
        bytes.push(b'\n');
        if bytes.len() > MAX_FRAME {
            return Err(rejected("Pi RPC frame exceeds the dispatch limit"));
        }
        Ok(Frame {
            bytes,
            deadline: Instant::now() + limit,
            rpc: Some(RpcId {
                session: self.session.clone(),
                wire_id: id,
            }),
        })
    }
}

fn agent(event: AgentEvent) -> Fact {
    Fact::evidence(RuntimeEventKind::Agent(event))
}
fn idle() -> Fact {
    agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)))
}
fn rejected(reason: &'static str) -> RuntimeError {
    RuntimeError::new(RuntimeErrorKind::Rejected, reason)
}
fn stale() -> RuntimeError {
    rejected("Stale or invalid Pi operation")
}
fn uncertain() -> RuntimeError {
    RuntimeError::new(
        RuntimeErrorKind::Uncertain,
        "Pi native operation requires reconciliation",
    )
}
fn transport_error() -> RuntimeError {
    RuntimeError::new(RuntimeErrorKind::Transport, "Pi dispatch stream failed")
}
fn unavailable(why: HoldReason) -> Fact {
    Fact::Refused(Refusal::Unavailable {
        reason: why,
        observed_revision: 0,
    })
}
fn current_state<'a>(record: &'a RpcRecord, session: &str) -> Option<&'a Value> {
    let data = record.field("data")?;
    (record.bool("success") == Some(true)
        && record.string("command") == Some("get_state")
        && data.get("sessionId").and_then(Value::as_str) == Some(session))
    .then_some(data)
}

fn response_step(view: &View<'_, Pi>) -> Result<Step> {
    match view.cause {
        Cause::Response(step) => Ok(step),
        _ => Err(uncertain()),
    }
}

fn lifecycle_key(view: &View<'_, Pi>) -> Result<Attempt> {
    match view.cause {
        Cause::Transfer(key) | Cause::Timeout(key) | Cause::Cleanup(key, _) | Cause::Lost(key) => {
            Ok(key)
        }
        _ => Err(uncertain()),
    }
}

fn expiration(_: Domain<'_>, view: &View<'_, Pi>, _: Option<&RpcRecord>) -> Result<Effects> {
    let key = lifecycle_key(view)?;
    let error = if view.committed(key) {
        Refusal::Uncertain(uncertain())
    } else {
        Refusal::Failed(rejected("Pi operation expired before writing"))
    };
    Ok(vec![Effect::Terminal(key, Fact::Refused(error))])
}

fn transfer(_: Domain<'_>, _: &View<'_, Pi>, _: Option<&RpcRecord>) -> Result<Effects> {
    Ok(Vec::new())
}

fn transfer_hooks(hooks: &mut Hooks<Pi>) {
    hooks.transferable(transfer);
    hooks.on_timeout(expiration);
    hooks.on_cleanup(expiration);
}
