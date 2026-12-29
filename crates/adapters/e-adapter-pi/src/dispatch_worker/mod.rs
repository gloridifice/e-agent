//! Pi RPC operation dispatch and native evidence.
mod branch;
mod compact;
mod foreground;
mod local;
mod mcp;
mod refresh;
mod reverse;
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
    agent::{
        AgentEvent, AgentStatus, ContentBlock, SessionEvent, TimelineEvent, TimelineFact,
        TimelineRecord,
    },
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

const MAX_FRAME: usize = crate::framing::DEFAULT_MAX_RECORD_BYTES;
const MAX_RECEIPT: usize = 2 * 1024 * 1024;

pub(super) fn open(
    binding: Binding,
    launch: PiLaunchOptions,
    compaction_path: Option<std::path::PathBuf>,
    seed: Option<e_runtime::side::SideSessionSeed>,
) -> Result<RuntimeHandle> {
    launch.validate_execution()?;
    if launch.app_bridge.is_some() && (!launch.shared_extension_ui || launch.delegated_child) {
        return Err(rejected(
            "Pi dispatch requires an interactive parent for the application bridge",
        ));
    }
    if seed.is_some()
        && (launch.execution != ExecutionBoundary::Native
            || launch.shared_extension_ui
            || launch.delegated_child
            || launch.session.is_some()
            || launch.app_bridge.is_some())
    {
        return Err(rejected(
            "Pi side candidates require an independent native launch",
        ));
    }
    let table = table()?;
    Ok(e_runtime::spawn_dispatch_runtime(
        binding,
        move |endpoint| transport::run(endpoint, table, launch, compaction_path, seed),
    ))
}

fn budget(slot: Slot) -> Duration {
    match slot {
        // Admission is bounded; the regular echo removes this clock. Native
        // retries and interruption have their own deadlines.
        Slot::Prompt | Slot::Command => e_agent_kernel::timing::CONTROL_TIMEOUT,
        Slot::NewInput => Duration::from_secs(65),
        Slot::Steer | Slot::Withdraw => e_agent_kernel::timing::CONTROL_TIMEOUT,
        Slot::Interrupt => Duration::from_secs(40),
        Slot::Compact => Duration::from_secs(360),
        Slot::Branch => Duration::from_secs(95),
        Slot::McpAction => Duration::from_secs(330),
        Slot::McpSave | Slot::Reload => Duration::from_secs(90),
        _ => e_agent_kernel::timing::CONTROL_TIMEOUT,
    }
}

struct Pi;
struct State {
    wire: Wire,
    execution: ExecutionBoundary,
    shared: bool,
    projector: PiAdapter,
    local: Arc<local::Local>,
    compact: compact::State,
    branch: branch::State,
    refresh: refresh::State,
    mcp: mcp::State,
    run: foreground::State,
    steering: steering::State,
    review: review::State,
    reverse: reverse::State,
    route: route::State,
    text: text::State,
}

struct Wire {
    session: String,
    next_id: u64,
    last_checkpoint: Option<[u8; 32]>,
}

struct Domain<'a> {
    wire: &'a mut Wire,
    feature: DomainState<'a>,
}

enum DomainState<'a> {
    Foreground(foreground::Domain<'a>),
    Stop(
        &'a mut foreground::State,
        &'a mut compact::State,
        &'a mut reverse::State,
    ),
    Compact(compact::Domain<'a>),
    Branch(branch::Domain<'a>),
    Steering(&'a mut steering::State),
    Review(&'a mut review::State, &'a mut reverse::State),
    Reverse(&'a mut reverse::State),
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
    BackgroundCommand,
    BackgroundApproval,
    ExtensionRequest,
    ExtensionDeadline,
    PermissionReady,
    BridgeReady,
    CallbackStart,
    CallbackFailed,
    CallbackMessage,
    ManualCompaction,
    BranchStatus,
    McpControl,
    McpUi,
    McpUrl,
    ReloadError,
    SteerStatus,
    SteerMessage,
    PrivateText,
    Notice,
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
            Slot::Prompt | Slot::Command | Slot::NewInput => {
                DomainState::Foreground(foreground::Domain {
                    run: &mut state.run,
                    projector: &mut state.projector,
                    review: &mut state.review,
                    reverse: &mut state.reverse,
                    mcp: &mut state.mcp,
                    execution: state.execution,
                    steering: &state.steering,
                })
            }
            Slot::Interrupt => {
                DomainState::Stop(&mut state.run, &mut state.compact, &mut state.reverse)
            }
            Slot::Compact | Slot::CompactionRoute => DomainState::Compact(compact::Domain {
                state: &mut state.compact,
                projector: &mut state.projector,
                local: &state.local,
            }),
            Slot::Branch => DomainState::Branch(branch::Domain {
                state: &mut state.branch,
                local: &state.local,
            }),
            Slot::Steer | Slot::Withdraw => DomainState::Steering(&mut state.steering),
            Slot::ToolDecision => DomainState::Review(&mut state.review, &mut state.reverse),
            Slot::Confirmation | Slot::Answers | Slot::CancelQuestions => {
                DomainState::Reverse(&mut state.reverse)
            }
            Slot::Generate => DomainState::Text(&mut state.text),
            _ => DomainState::Route(route::Domain {
                state: &mut state.route,
                projector: &mut state.projector,
                compact: &mut state.compact,
                run: &mut state.run,
                refresh: &mut state.refresh,
                mcp: &mut state.mcp,
                reverse: &mut state.reverse,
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
            || matches!(slot, Slot::Attach | Slot::NewInput) && !state.route.can_attach()
        {
            return fail("Pi direct-session control is unavailable on this binding");
        }
        if slot == Slot::Interrupt
            && (state.compact.finished(target) || state.run.native_ended(target))
        {
            return Err(Refusal::Unavailable {
                reason: HoldReason::NoForeground,
                observed_revision: 0,
            });
        }
        if state.background_blocks(slot) {
            return Err(Refusal::Unavailable {
                reason: HoldReason::Busy,
                observed_revision: 0,
            });
        }
        if slot == Slot::Branch && scope != Some(&Scope::Control) {
            return fail("Missing Pi branch preparation authorization");
        }
        if let Some(Scope::Reconcile { owner }) = scope {
            if !state.compact.selection_window(*owner, target) {
                return Err(Refusal::Unavailable {
                    reason: HoldReason::RouteBusy,
                    observed_revision: 0,
                });
            }
        }
        if matches!(slot, Slot::McpSave | Slot::McpAction) && scope != Some(&Scope::Control) {
            return fail("Missing Pi MCP mutation authorization");
        }
        if slot == Slot::Continuation {
            let Some(Scope::Decision(key)) = scope else {
                return fail("Missing Pi MCP interaction authorization");
            };
            if !state.mcp.matches(key) {
                return fail("Pi MCP interaction is no longer pending");
            }
        }
        if slot == Slot::ToolDecision {
            let Some(Scope::Decision(key)) = scope else {
                return fail("Missing Pi tool decision scope");
            };
            if !state.review.matches(key)
                || target != key.owner.run.map_or(Target::BindingOnly, Target::Run)
            {
                return fail("Pi tool request is no longer pending");
            }
        }
        if matches!(
            slot,
            Slot::Confirmation | Slot::Answers | Slot::CancelQuestions
        ) {
            let Some(Scope::Decision(key)) = scope else {
                return fail("Missing Pi extension decision scope");
            };
            if !state.reverse.matches(key, &state.wire.session) {
                return fail("Pi extension request is no longer pending");
            }
        }
        Ok(())
    }

    fn permitted(state: &State, key: Attempt, slot: Slot, step: u64) -> bool {
        if state.background_blocks(slot) {
            return false;
        }
        if state.execution != ExecutionBoundary::Native
            && !matches!(
                slot,
                Slot::Prompt | Slot::Interrupt | Slot::Ping | Slot::ModelGet
            )
        {
            return false;
        }
        match slot {
            Slot::Prompt | Slot::Command | Slot::NewInput => {
                state.run.permits(key, &state.wire.session)
            }
            Slot::Interrupt => {
                state.run.permits_stop(key, &state.wire.session, step)
                    || state.compact.permits_stop(key)
            }
            Slot::Steer => {
                state.shared && state.run.steering_target(key) && state.steering.permits(key)
            }
            Slot::Withdraw => {
                state.shared
                    && state.run.withdrawal_target(key)
                    && (step == 0 || state.steering.permits_withdraw(key))
            }
            Slot::ToolDecision => state.shared && state.review.permits(key, &state.wire.session),
            Slot::Confirmation | Slot::Answers | Slot::CancelQuestions => {
                state.reverse.permits(key, &state.wire.session)
            }
            Slot::Continuation => state.mcp.permits(key),
            Slot::ClearAsap => !state.shared,
            Slot::Attach => !state.shared && state.route.can_attach(),
            Slot::Generate => state.text.permits(key),
            _ => true,
        }
    }

    fn permit_recovery(state: &State, step: Step, baseline: &Self::Baseline, bytes: &[u8]) -> bool {
        state.execution == ExecutionBoundary::Native
            && state
                .compact
                .permit_recovery(step, baseline, &state.wire.session, bytes)
    }

    fn take_refusal(state: &mut State, token: u64) -> Result<Option<Vec<u8>>> {
        state.reverse.take_refusal(token, &state.wire.session)
    }

    fn reply_written(
        d: Domain<'_>,
        key: &DecisionKey,
    ) -> Result<Vec<e_runtime::agent::InteractionEvent>> {
        match d.feature {
            DomainState::Reverse(state) => state.written(key),
            DomainState::Route(route) if key.kind == DecisionKind::Mcp => route.mcp.written(key),
            _ => Err(uncertain()),
        }
    }

    fn bytes(fact: &Fact) -> usize {
        let heap = match fact {
            Fact::Refused(Refusal::Failed(error) | Refusal::Uncertain(error)) => {
                error.message.capacity()
            }
            Fact::RouteConfirmed(route) => selection_bytes(route),
            Fact::BranchOffered(offer) => offer.payload_bytes(),
            Fact::Evidence(event) => match &**event {
                RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
                | RuntimeEventKind::SteerConsumed(record) => record_bytes(record),
                RuntimeEventKind::Agent(event) => serialized_bound(event),
                RuntimeEventKind::CapturedTool { record, payload } => {
                    record_bytes(record).saturating_add(json_heap(payload))
                }
                RuntimeEventKind::NativeInputAnchor(anchor) => anchor.capacity(),
                RuntimeEventKind::CallbackInput { task, receipt } => {
                    task.capacity().saturating_add(receipt.capacity())
                }
                RuntimeEventKind::Retrying(_) => 0,
                RuntimeEventKind::NativeCompaction(checkpoint) => {
                    checkpoint.reusable.as_ref().map_or(0, |summary| {
                        summary
                            .text
                            .capacity()
                            .saturating_add(summary.retained_user.capacity())
                            .saturating_add(
                                summary
                                    .prior
                                    .as_ref()
                                    .map_or(0, |(_, text)| text.capacity()),
                            )
                            .saturating_add(
                                summary
                                    .prefix
                                    .capacity()
                                    .saturating_mul(size_of::<e_runtime::NativeCompactionText>()),
                            )
                            .saturating_add(
                                summary
                                    .prefix
                                    .iter()
                                    .map(|entry| entry.text.capacity())
                                    .sum::<usize>(),
                            )
                    })
                }
                RuntimeEventKind::SteerDeferred
                | RuntimeEventKind::SteerWithdrawalUnconfirmed { .. }
                | RuntimeEventKind::SteerUnresolved
                | RuntimeEventKind::NativeControlFinished
                | RuntimeEventKind::PiRunAborted
                | RuntimeEventKind::PreparedBranch(None) => 0,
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

// Charge flat strings directly: the generic JSON multiplier can reject a
// small edit just because its patch includes a long unchanged context line.
fn record_bytes(record: &TimelineRecord) -> usize {
    if let TimelineFact::ToolResult {
        activity_id,
        output,
        mutation_diff,
        mutation_hunks,
        ..
    } = &record.fact
    {
        if mutation_hunks.capacity() == 0 {
            return size_of::<TimelineRecord>()
                + record.source_sequences.capacity() * size_of::<u64>()
                + activity_id.capacity()
                + output.capacity()
                + mutation_diff.as_ref().map_or(0, |diff| {
                    diff.source.capacity() + diff.path.as_ref().map_or(0, String::capacity)
                });
        }
    }
    let TimelineFact::UserMessage {
        text,
        content,
        source_kind,
        source,
    } = &record.fact
    else {
        return serialized_bound(record);
    };
    let metadata = [
        source_kind,
        &source.kind,
        &source.form,
        &source.summary,
        &source.producer,
    ];
    size_of::<TimelineRecord>()
        + record.source_sequences.capacity() * size_of::<u64>()
        + text.capacity()
        + metadata
            .into_iter()
            .flatten()
            .map(String::capacity)
            .sum::<usize>()
        + content.capacity() * size_of::<ContentBlock>()
        + content
            .iter()
            .map(|block| match block {
                ContentBlock::Text(s)
                | ContentBlock::Reasoning(s)
                | ContentBlock::Image { label: s } => s.capacity(),
                ContentBlock::Custom { namespace, kind } => namespace.capacity() + kind.capacity(),
            })
            .sum::<usize>()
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
                        && matches!(slot, Slot::Prompt | Slot::Command | Slot::NewInput)
                }),
                command: Supported(foreground::COMMAND),
                compact: Supported(compact::COMPACT),
                compaction_route: Supported(compact::ROUTE),
                reload: Supported(refresh::RELOAD),
                decide_approval: Supported(review::DECIDE),
                approval_answer: Supported(reverse::CONFIRM),
                answer_questions: Supported(reverse::ANSWER),
                cancel_questions: Supported(reverse::CANCEL),
                mcp: McpSlots {
                    get: Supported(mcp::CATALOG),
                    save: Supported(mcp::STORE),
                    action: Supported(mcp::ACTION),
                    reload: Unsupported,
                    continuation: Supported(mcp::CONTINUE),
                },
                generate_text: Supported(text::GENERATE),
                history: Unsupported,
                export_history: Unsupported,
                prepare_branch: Supported(branch::BRANCH),
                attach: Supported(route::ATTACH),
                list_sessions: Unsupported,
                new_input: Supported(foreground::NEW),
                host_tool_response: Unsupported,
            })
            .map(Arc::new)
        })
        .clone()
}

impl Wire {
    fn checkpoint(&mut self, mut evidence: e_runtime::NativeCompaction) -> Option<Fact> {
        if evidence.identity.is_some() && evidence.identity == self.last_checkpoint {
            return None;
        }
        self.last_checkpoint = evidence.identity;
        let fact = Fact::evidence(RuntimeEventKind::NativeCompaction(evidence.clone()));
        if Pi::bytes(&fact) > MAX_RECEIPT {
            evidence.reusable = None;
            Some(Fact::evidence(RuntimeEventKind::NativeCompaction(evidence)))
        } else {
            Some(fact)
        }
    }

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

impl State {
    fn background_blocks(&self, slot: Slot) -> bool {
        matches!(slot, Slot::Branch | Slot::Reload | Slot::McpSave)
            && self.review.background_active()
    }
}

fn handled(record: &RpcRecord) -> bool {
    record.bool("success") == Some(true)
        && record
            .field("data")
            .and_then(|data| data["disposition"].as_str())
            == Some("handled")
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
