use super::*;
use crate::transport::FrameKind;
use e_agent_adapter::{dispatch as d, jsonl};
use e_agent_kernel::{timing::route_confirmation_budget, turn::Settlement};
use e_runtime::operation::{Attempt, DecisionKey, DecisionKind, Fact, Refusal, Scope, Target};
use std::{
    cell::Cell,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::sync::watch;

const BACKEND: BackendId = BackendId::Claude;
const WRITE: Duration = Duration::from_secs(5);
type DisplayTick = Option<(Attempt, std::time::Instant)>;
type ProofWork = Option<(Attempt, continuation::Advance)>;
type ProofResult = Option<(continuation::Head, [u8; 32])>;
type ProofFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ProofResult> + Send>>;

pub(crate) struct Claude;
pub(crate) struct State {
    wire: Wire,
    settings: Settings,
    turn: Turn,
}

pub(crate) struct Wire {
    namespace: String,
    sequence: u64,
}

pub(crate) struct Settings {
    catalog: Catalog,
    applied: ModelSelection,
    route: Option<Route>,
}

pub(crate) struct Turn {
    session: Stream,
    run: Option<Attempt>,
    writing_prompt: Cell<Option<Attempt>>,
    answer: Option<(Attempt, DecisionKey)>,
    closed_on_stop: Option<DecisionKey>,
    refusals: HashMap<u64, Negative>,
    refusal_sequence: u64,
    refresh: watch::Sender<DisplayTick>,
    proof: watch::Sender<ProofWork>,
}

struct Negative {
    stop: Option<Attempt>,
    id: String,
    unsupported: bool,
}

struct Route {
    owner: Attempt,
    target: ModelSelection,
    phase: RoutePhase,
    result: Option<Result<()>>,
    notice: Option<String>,
}
#[derive(Clone, Copy)]
enum RoutePhase {
    Model,
    Effort,
    Readback,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Select {
    Run,
    Seal,
    Tick,
    Reverse,
    Withdraw,
    InterruptAck,
    ModelNotice,
}

pub(crate) enum Message {
    Wire(Value, Option<PathBuf>),
    Refresh(Attempt, std::time::Instant),
    Seal(Attempt, ProofResult),
}

pub(crate) enum Domain<'a> {
    Turn(&'a mut Turn, &'a mut Wire, &'a str),
    Route(RouteDomain<'a>),
    Answer(AnswerDomain<'a>),
    Read,
}

pub(crate) struct RouteDomain<'a> {
    settings: &'a mut Settings,
    wire: &'a mut Wire,
    id: &'a str,
    version: &'static str,
    read_settings: bool,
}

pub(crate) struct AnswerDomain<'a> {
    owner: Option<Attempt>,
    turn: Option<&'a mut Active>,
    answer: &'a mut Option<(Attempt, DecisionKey)>,
    refresh: &'a watch::Sender<DisplayTick>,
}

impl<'a> Domain<'a> {
    fn turn(self) -> Result<(&'a mut Turn, &'a mut Wire, &'a str)> {
        match self {
            Self::Turn(turn, wire, model) => Ok((turn, wire, model)),
            _ => Err(invalid()),
        }
    }
    fn route(self) -> Result<RouteDomain<'a>> {
        match self {
            Self::Route(domain) => Ok(domain),
            _ => Err(invalid()),
        }
    }
    fn answer(self) -> Result<AnswerDomain<'a>> {
        match self {
            Self::Answer(domain) => Ok(domain),
            _ => Err(invalid()),
        }
    }
}

impl d::Protocol for Claude {
    type State = State;
    type Domain<'a> = Domain<'a>;
    fn domain(state: &mut State, slot: d::Slot) -> Self::Domain<'_> {
        match slot {
            d::Slot::Prompt | d::Slot::Interrupt => Domain::Turn(
                &mut state.turn,
                &mut state.wire,
                &state.settings.applied.model,
            ),
            d::Slot::ModelSet => Domain::Route(RouteDomain {
                settings: &mut state.settings,
                wire: &mut state.wire,
                id: &state.turn.session.session,
                version: state.turn.session.version,
                read_settings: state.turn.session.read_settings,
            }),
            d::Slot::ToolDecision => Domain::Answer(AnswerDomain {
                owner: state.turn.run,
                turn: state.turn.session.active.as_mut(),
                answer: &mut state.turn.answer,
                refresh: &state.turn.refresh,
            }),
            _ => Domain::Read,
        }
    }
    type Selector = Select;
    type Rpc = (String, String);
    type Message = Message;
    type Baseline = ModelSelection;
    const MAX_FRAME: usize = transport::MAX_FRAME;
    const MAX_RECEIPT: usize = 8 * 1024 * 1024;
    fn bytes(fact: &Fact) -> usize {
        struct Count(usize);
        impl std::io::Write for Count {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.0 = self.0.saturating_add(data.len());
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let Some(RuntimeEventKind::Agent(event)) = fact.as_evidence() else {
            return 1024;
        };
        let mut count = Count(0);
        if serde_json::to_writer(&mut count, event).is_err() {
            return usize::MAX;
        }
        count.0.saturating_mul(4).saturating_add(1024)
    }
    fn validate(
        state: &State,
        slot: d::Slot,
        target: Target,
        scope: Option<&Scope>,
    ) -> std::result::Result<(), Refusal> {
        if slot == d::Slot::Prompt && scope.is_some() {
            return Err(Refusal::Failed(error(
                RuntimeErrorKind::Rejected,
                "Claude Code ordinary input does not take a scoped grant",
            )));
        }
        if slot == d::Slot::ToolDecision
            && !matches!(scope, Some(Scope::Decision(key))
            if state.turn.run == Some(key.owner) && target == key.owner.run.map_or(Target::BindingOnly, Target::Run)
                && state.turn.session.active.as_ref().and_then(|a| a.reviews.front()).is_some_and(|p| p.id == key.request))
        {
            return Err(Refusal::Failed(stale()));
        }
        Ok(())
    }
    fn permitted(state: &State, key: Attempt, slot: d::Slot, _: u64) -> bool {
        let turn = &state.turn;
        match slot {
            d::Slot::Prompt => {
                if turn.run != Some(key) {
                    return false;
                }
                // Under the writer lock, with no scoped grant remaining to check.
                turn.writing_prompt.set(Some(key));
                turn.refresh
                    .send_replace(Some((key, Instant::now().into_std())));
                true
            }
            d::Slot::Interrupt => {
                turn.run.is_some_and(|run| run.run == key.run)
                    && turn
                        .session
                        .active
                        .as_ref()
                        .is_some_and(|a| a.interrupted.is_some() && a.terminal.is_none())
            }
            d::Slot::ModelSet => state.settings.route.as_ref().is_some_and(|r| {
                r.owner == key
                    && valid_route(&r.target)
                    && state.settings.catalog.accepts(&r.target)
            }),
            d::Slot::ToolDecision => turn.answer.as_ref().is_some_and(|(a, d)| {
                *a == key
                    && Some(d.owner) == turn.run
                    && turn.session.allowed == "default"
                    && turn.session.active.as_ref().is_some_and(|a| {
                        a.admitted
                            && a.terminal.is_none()
                            && a.interrupted.is_none()
                            && a.reviews.front().is_some_and(|p| {
                                p.id == d.request
                                    && a.tools
                                        .get(&p.tool_id)
                                        .is_some_and(|t| !t.finished && !t.ambiguous && t.reviewed)
                            })
                    })
            }),
            _ => false,
        }
    }
    fn take_refusal(state: &mut State, token: u64) -> Result<Option<Vec<u8>>> {
        state
            .turn
            .refusals
            .remove(&token)
            .map(|n| {
                if n.unsupported {
                    encode(&transport::unsupported(&n.id))
                } else {
                    encode(&decision_frame(&n.id, None))
                }
            })
            .transpose()
    }
    fn reply_written(domain: Domain<'_>, key: &DecisionKey) -> Result<Vec<InteractionEvent>> {
        let AnswerDomain {
            owner,
            turn,
            answer,
            refresh,
        } = domain.answer()?;
        if answer.as_ref().is_some_and(|(_, d)| d == key) {
            *answer = None;
        }
        let Some(turn) = turn.filter(|_| owner == Some(key.owner)) else {
            return Ok(vec![]);
        };
        if turn.reviews.front().is_none_or(|p| p.id != key.request) {
            return Ok(vec![]);
        }
        turn.reviews.pop_front();
        let mut events = vec![withdrawn(key)];
        if turn.interrupted.is_none() {
            events.extend(turn.reviews.front().map(|p| p.event.clone()));
        }
        // Re-arm the display clock after leaving a review. No settlement clock changes.
        refresh.send_replace(Some((key.owner, Instant::now().into_std())));
        Ok(events)
    }
}

pub(crate) fn manifest() -> Result<Arc<d::Features<Claude>>> {
    static TABLE: OnceLock<Arc<d::Features<Claude>>> = OnceLock::new();
    if let Some(table) = TABLE.get() {
        return Ok(table.clone());
    }
    use d::{
        Feature::{Supported, Unsupported as No},
        FeatureSlots, Handler, McpSlots,
    };
    let table = Arc::new(d::Features::try_new(FeatureSlots {
        prompt: Handler {
            start: prompt,
            register: |h| {
                transfer(h);
                h.on_timeout(|domain, _, _| {
                    let (state, _, _) = domain.turn()?;
                    if state
                        .session
                        .active
                        .as_ref()
                        .is_some_and(|turn| !turn.admitted && Instant::now() >= turn.admission)
                    {
                        return Err(uncertain(
                            "Claude Code timed out waiting for the native user-message receipt",
                        ));
                    }
                    Err(uncertain(
                        "Claude Code did not confirm prompt or tool settlement before the deadline",
                    ))
                });
                h.handle(Select::Run, native);
                h.handle(Select::Seal, sealed);
                h.handle(Select::Tick, display_tick);
                h.handle(Select::Reverse, reverse);
                h.handle(Select::Withdraw, native_withdraw);
                h.observe(settle_after_ack);
            },
        },
        interrupt: Handler {
            start: interrupt,
            register: |h| {
                transfer(h);
                h.on_timeout(|_, _, _| Ok(vec![]));
                h.handle(Select::InterruptAck, interrupt_ack);
                h.observe(settle_interrupt);
            },
        },
        model_get: Supported(Handler {
            start: |ctx, lease, _| catalog(ctx, lease),
            register: |_| {},
        }),
        model_set: Supported(Handler {
            start: model_set,
            register: |h| {
                h.response(route_reply);
                h.handle(Select::ModelNotice, model_notice);
            },
        }),
        ping: Supported(Handler {
            start: |ctx, lease, _| catalog(ctx, lease),
            register: |_| {},
        }),
        decide_approval: Supported(Handler {
            start: decide,
            register: |_| {},
        }),
        steering: No,
        withdrawal: No,
        clear_asap: No,
        capture_prompt_state: No,
        record: No,
        command: No,
        compact: No,
        compaction_route: No,
        reload: No,
        approval_answer: No,
        answer_questions: No,
        cancel_questions: No,
        mcp: McpSlots {
            get: No,
            save: No,
            action: No,
            reload: No,
            continuation: No,
        },
        generate_text: No,
        history: No,
        export_history: No,
        prepare_branch: No,
        attach: No,
        list_sessions: No,
        new_input: No,
        host_tool_response: No,
    })?);
    Ok(TABLE.get_or_init(|| table).clone())
}

fn transfer(h: &mut d::Hooks<Claude>) {
    h.transferable(|_, _, _| Ok(vec![]));
    h.on_cleanup(|_, _, _| Ok(vec![]));
}

pub(super) async fn drive(
    pipe: Transport,
    endpoint: e_runtime::DispatchEndpoint,
    session: Session,
    table: Arc<d::Features<Claude>>,
) -> Result<()> {
    // A resumed session keeps its UUID but all request/approval identities are new.
    let session_id = session.session.clone();
    let namespace = session.namespace;
    let (refresh, mut ticks) = watch::channel(None::<(Attempt, std::time::Instant)>);
    let (proof, mut proofs) = watch::channel(None::<(Attempt, continuation::Advance)>);
    let transport::LiveTransport {
        input,
        mut output,
        exit,
        cleanup,
        startup_gap,
        refused,
    } = pipe.into_live();
    let mut stream = session.stream;
    stream.approvals.extend(refused);
    let state = State {
        wire: Wire {
            namespace: namespace.clone(),
            sequence: 0,
        },
        settings: Settings {
            catalog: session.catalog,
            applied: session.route,
            route: None,
        },
        turn: Turn {
            session: stream,
            run: None,
            writing_prompt: Cell::new(None),
            answer: None,
            closed_on_stop: None,
            refusals: HashMap::new(),
            refusal_sequence: 0,
            refresh,
            proof,
        },
    };
    d::Driver::new(BACKEND, endpoint, table, state).with_exit(exit).run(input, move |tx| async move {
        if startup_gap && tx.send(jsonl::gap()).await.is_err() { return Ok(()); }
        let mut sent = None;
        let mut pending: Option<(Attempt, ProofFuture)> = None;
        loop {
            let due = *ticks.borrow_and_update();
            let incoming = tokio::select! {
                biased;
                frame = output.recv() => {
                    let Some((frame, kind)) = frame.ok_or_else(invalid)??.and_then(|frame| {
                        transport::classify(&frame, &session_id).ok().map(|kind| (frame, kind))
                    }) else {
                        if tx.send(jsonl::gap()).await.is_err() { return Ok(()); }
                        continue;
                    };
                    let msg = match kind {
                        FrameKind::Ignore => continue,
                        FrameKind::Response => {
                            let id = text(&frame["response"], "request_id").filter(|s| valid_id(s)).ok_or_else(invalid)?;
                            match id.strip_prefix(&namespace).and_then(|suffix| suffix.as_bytes().first()) {
                                Some(b'1') => d::Incoming::Notification(vec![Select::InterruptAck], Message::Wire(frame, None)),
                                Some(b'2') => d::Incoming::Response((session_id.clone(), id.to_owned()), Message::Wire(frame, None)),
                                _ => continue, // Late startup or tool-only traffic cannot resolve a live RPC.
                            }
                        }
                        FrameKind::Request => d::Incoming::Reverse(vec![Select::Reverse], Message::Wire(frame, None)),
                        FrameKind::Cancel => d::Incoming::Notification(vec![Select::Withdraw], Message::Wire(frame, None)),
                        FrameKind::Turn if transport::model_notice(&frame).is_some()
                            && !text(&frame, "uuid").is_some_and(|id| id.starts_with(&namespace)) =>
                            d::Incoming::Notification(vec![Select::ModelNotice], Message::Wire(frame, None)),
                        FrameKind::Turn => {
                            let workspace = reported_workspace(&frame).await;
                            d::Incoming::Notification(vec![Select::Run], Message::Wire(frame, workspace))
                        }
                    };
                    msg
                }
                _ = wait_for_deadline(due.filter(|d| Some(*d) != sent).map(|(_, due)| due)) => {
                    let (key, due) = due.expect("scheduled tick");
                    sent = Some((key, due));
                    d::Incoming::Notification(vec![Select::Tick], Message::Refresh(key, due))
                }
                changed = ticks.changed() => { if changed.is_err() { return Ok(()); } continue; }
                changed = proofs.changed() => {
                    if changed.is_err() { return Ok(()); }
                    if let Some((key, advance)) = proofs.borrow_and_update().clone() {
                        pending = Some((key, Box::pin(advance.persisted())));
                    }
                    continue;
                }
                result = async {
                    match pending.as_mut() {
                        Some((key, work)) => (*key, work.as_mut().await),
                        None => std::future::pending().await,
                    }
                } => {
                    pending = None;
                    d::Incoming::Notification(vec![Select::Seal], Message::Seal(result.0, result.1))
                }
            };
            if tx.send(incoming).await.is_err() { return Ok(()); }
        }
    }, cleanup, |slot| if slot == d::Slot::ModelSet {
        let now = Instant::now().into_std();
        route_confirmation_budget(BACKEND, now).remaining(now)
    } else { ADMISSION_LIMIT }).await
}

fn uncertain(msg: &'static str) -> RuntimeError {
    error(RuntimeErrorKind::Uncertain, msg)
}
fn stale() -> RuntimeError {
    error(
        RuntimeErrorKind::Rejected,
        "Claude Code approval is no longer pending",
    )
}
fn encode(frame: &Value) -> Result<Vec<u8>> {
    jsonl::encode_frame(frame, transport::MAX_FRAME).map_err(|_| {
        error(
            RuntimeErrorKind::Rejected,
            "Claude Code streaming frame exceeds its transport limit",
        )
    })
}
fn evidence(event: AgentEvent) -> Fact {
    Fact::evidence(RuntimeEventKind::Agent(event))
}
fn project(key: Attempt, event: AgentEvent) -> d::Effect {
    d::Effect::Project(key, evidence(event))
}
fn status_event(status: AgentStatus) -> AgentEvent {
    AgentEvent::Session(SessionEvent::Status(status))
}
fn action(id: &str, request: Value) -> Result<Vec<u8>> {
    encode(&json!({"type":"control_request", "request_id":id, "request":request}))
}
fn approval_key(owner: Attempt, id: &str) -> DecisionKey {
    DecisionKey {
        owner,
        kind: DecisionKind::Tool,
        request: id.into(),
    }
}
fn withdrawn(key: &DecisionKey) -> InteractionEvent {
    InteractionEvent::ApprovalWithdrawn {
        key: ApprovalKey {
            binding: key.owner.binding,
            request_id: key.request.clone(),
        },
    }
}

impl Wire {
    fn next_id(&mut self, class: u8) -> Result<String> {
        let n = self
            .sequence
            .checked_add(1)
            .filter(|n| *n < (1 << 44))
            .ok_or_else(invalid)?;
        self.sequence = n;
        Ok(format!("{}{class:x}{n:011x}", self.namespace))
    }
    fn request(&mut self, session: &str, request: Value) -> Result<d::Frame<Claude>> {
        let id = self.next_id(2)?;
        Ok(d::Frame {
            bytes: action(&id, request)?,
            rpc: Some((session.into(), id)),
            deadline: Instant::now() + CONTROL_LIMIT,
        })
    }
}

impl Settings {
    fn event(&self) -> AgentEvent {
        AgentEvent::Catalog(CatalogEvent::Models {
            providers: self.catalog.providers(&self.applied.model),
            current: Some(self.applied.clone()),
        })
    }
}

impl Turn {
    fn project_stop_withdrawal(&mut self, out: &mut d::Effects) {
        if let Some(key) = self.closed_on_stop.take() {
            out.push(project(key.owner, AgentEvent::Interaction(withdrawn(&key))));
        }
    }
    fn active(&self, view: &d::View<'_, Claude>) -> Option<Attempt> {
        view.foreground()
            .filter(|key| self.run == Some(*key) && view.committed(*key))
    }
    fn progress(&mut self, key: Attempt, stopping: bool, out: &mut d::Effects) {
        let Some(turn) = self.session.active.as_mut() else {
            return;
        };
        if let Some(event) = turn.progress_event(stopping) {
            out.push(project(key, event));
        }
        let next = turn.refresh_due().map(|due| (key, due));
        self.refresh.send_if_modified(|old| {
            if *old == next {
                false
            } else {
                *old = next;
                true
            }
        });
    }
    fn refuse(
        &mut self,
        id: String,
        stop: Option<Attempt>,
        unsupported: bool,
    ) -> Result<(u64, Instant)> {
        if self.refusals.len() >= 64 {
            return Err(invalid());
        }
        self.refusal_sequence = self.refusal_sequence.checked_add(1).ok_or_else(invalid)?;
        self.refusals.insert(
            self.refusal_sequence,
            Negative {
                stop,
                id,
                unsupported,
            },
        );
        Ok((self.refusal_sequence, Instant::now() + WRITE))
    }
    fn negative(&mut self, id: String, unsupported: bool, out: &mut d::Effects) -> Result<()> {
        let (token, deadline) = self.refuse(id, None, unsupported)?;
        out.push(d::Effect::RefuseReverse { token, deadline });
        Ok(())
    }
}

fn prompt(
    ctx: d::Context<Claude>,
    lease: d::OpLease<Claude, d::Prompt>,
    prompt: d::Prompt,
) -> d::Workflow {
    Box::pin(async move {
        let Some(text) = prompt.0.plain_text().filter(|s| crate::ordinary_text(s)) else {
            return lease.fail(error(
                RuntimeErrorKind::Rejected,
                "Claude Code only accepts ordinary text, not native slash commands",
            ));
        };
        let lineage = match ctx.read(|s| s.turn.session.lineage.clone()) {
            Ok(lineage) => lineage,
            Err(e) => return lease.fail(e),
        };
        if let Some(Lineage {
            scope,
            head: Some(head),
            ..
        }) = lineage
        {
            if !matches!(timeout(CONTROL_LIMIT, scope.check(head)).await, Ok(Ok(()))) {
                return lease.fail(unverified_resume());
            }
        }
        let key = lease.key();
        let prepared = lease
            .transition(|domain| {
                let (s, wire, model) = domain.turn()?;
                let id = wire.next_id(3)?;
                let session = s.session.session.clone();
                let frame = d::Frame {
                    bytes: encode(&json!({"type":"user", "uuid":id, "session_id":session,
                "parent_tool_use_id":null, "message":{"role":"user","content":text}}))?,
                    rpc: None,
                    deadline: Instant::now() + WRITE,
                };
                s.session.turn = s.session.turn.checked_add(1).ok_or_else(invalid)?;
                let turn = Active::new(
                    s.session.turn,
                    id.clone(),
                    text.into(),
                    s.session
                        .lineage
                        .take()
                        .filter(|lineage| lineage.model == model),
                );
                let admission = turn.admission;
                s.session.active = Some(turn);
                s.run = Some(key);
                s.writing_prompt.set(None);
                s.answer = None;
                s.closed_on_stop = None;
                s.refusals.retain(|_, n| n.stop.is_none());
                Ok((frame, admission, session, id))
            })
            .and_then(|r| r);
        let (frame, admission, session, id) = match prepared {
            Ok(r) => r,
            Err(e) => return lease.fail(e),
        };
        let events = [
            AgentEvent::Interaction(InteractionEvent::PromptDispatched {
                record_id: None,
                request_id: id,
                session_id: session,
            }),
            status_event(AgentStatus::Running),
            timeline_event(TimelineFact::RunStarted),
            timeline_event(TimelineFact::TurnStart),
        ];
        for event in events {
            if let Err(e) = lease.project(evidence(event)) {
                return lease.fail(e);
            }
        }
        lease.stage_prompt_until(frame, Some(admission)).await
    })
}

fn catalog<Q: 'static>(ctx: d::Context<Claude>, lease: d::OpLease<Claude, Q>) -> d::Workflow {
    Box::pin(async move {
        match ctx.read(|s| s.settings.event()) {
            Ok(event) => lease.finish(evidence(event)),
            Err(e) => lease.fail(e),
        }
    })
}

fn model_set(
    ctx: d::Context<Claude>,
    mut lease: d::OpLease<Claude, d::ModelSet>,
    target: d::ModelSet,
) -> d::Workflow {
    Box::pin(async move {
        let target = target.0;
        let prepared = ctx
            .read(|s| {
                let base = s.settings.applied.clone();
                if !valid_route(&target) || !s.settings.catalog.accepts(&target) {
                    return Err(route_error());
                }
                let mut steps = vec![];
                let mut notice = None;
                if base.model != target.model {
                    let selector = s.settings.catalog.selector(&target.model);
                    notice = Some(if selector == target.model {
                        target.model.clone()
                    } else {
                        format!("{selector} ({})", target.model)
                    });
                    steps.push((
                        RoutePhase::Model,
                        json!({"subtype":"set_model", "model":selector}),
                    ));
                }
                if let Some(effort) = target.reasoning_effort.as_deref() {
                    steps.push((
                        RoutePhase::Effort,
                        json!({"subtype":"apply_flag_settings", "settings":{"effortLevel":effort}}),
                    ));
                }
                let method = if s.turn.session.read_settings {
                    "get_settings"
                } else {
                    "get_context_usage"
                };
                steps.push((RoutePhase::Readback, json!({"subtype":method})));
                Ok((base, steps, notice))
            })
            .and_then(|r| r);
        let (base, steps, notice) = match prepared {
            Ok(r) => r,
            Err(e) => return lease.fail(e),
        };
        if let Err(e) = lease.restore_before_write(d::Restoration {
            baseline: base,
            deadline: route_confirmation_budget(BACKEND, Instant::now().into_std())
                .deadline()
                .into(),
        }) {
            return lease.fail(e);
        }
        let owner = lease.key();
        for (phase, request) in steps {
            let prepared = lease
                .transition(|domain| {
                    let RouteDomain {
                        settings: s,
                        wire,
                        id,
                        ..
                    } = domain.route()?;
                    let notice = if matches!(phase, RoutePhase::Model) {
                        notice.clone()
                    } else {
                        s.route.take().and_then(|r| r.notice)
                    };
                    s.route = Some(Route {
                        owner,
                        target: target.clone(),
                        phase,
                        result: None,
                        notice,
                    });
                    wire.request(id, request)
                })
                .and_then(|r| r);
            let frame = match prepared {
                Ok(f) => f,
                Err(e) => return lease.fail(e),
            };
            if let Err(e) = lease.exchange(frame).await {
                return lease.fail(e);
            }
            match lease
                .transition(|domain| {
                    domain
                        .route()?
                        .settings
                        .route
                        .as_mut()
                        .and_then(|r| r.result.take())
                        .ok_or_else(invalid)
                        .and_then(|r| r)
                })
                .and_then(|r| r)
            {
                Ok(()) => {}
                Err(e) => return lease.fail(e),
            }
        }
        match ctx.read(|s| (s.settings.event(), s.settings.applied.clone())) {
            Ok((catalog, route)) => match lease.project(evidence(catalog)) {
                Ok(()) => lease.finish(Fact::RouteConfirmed(route)),
                Err(e) => lease.fail(e),
            },
            Err(e) => lease.fail(e),
        }
    })
}

fn model_notice(
    domain: Domain<'_>,
    view: &d::View<'_, Claude>,
    msg: Option<&Message>,
) -> Result<d::Effects> {
    let Some(Message::Wire(frame, _)) = msg else {
        return Err(invalid());
    };
    let RouteDomain { id, settings, .. } = domain.route()?;
    if text(frame, "session_id") != Some(id) {
        return Ok(vec![]);
    }
    if let Some(transaction) = settings.route.as_mut().filter(|t| view.committed(t.owner)) {
        if transport::model_notice(frame) == transaction.notice.as_deref() {
            transaction.notice = None;
        }
    }
    // A user-shaped local-command frame is never input evidence or a setter ACK.
    Ok(vec![])
}

fn route_reply(
    domain: Domain<'_>,
    view: &d::View<'_, Claude>,
    msg: Option<&Message>,
) -> Result<d::Effects> {
    let (d::Cause::Response(step), Some(Message::Wire(frame, _))) = (view.cause, msg) else {
        return Err(invalid());
    };
    let RouteDomain {
        id,
        version,
        settings: state,
        read_settings,
        ..
    } = domain.route()?;
    if frame.get("session_id").is_some_and(|actual| actual != id) {
        return Err(invalid());
    }
    let route = state
        .route
        .as_mut()
        .filter(|r| r.owner == step.key)
        .ok_or_else(invalid)?;
    let response = &frame["response"];
    let mut effects = vec![d::Effect::Prove(step)];
    route.result = Some(if text(response, "subtype") != Some("success") {
        Err(route_error())
    } else {
        let settings = &response["response"];
        match route.phase {
            RoutePhase::Model
                if has_sdk_catalog(version)
                    && text(settings, "model") != Some(&route.target.model) =>
            {
                Err(route_error())
            }
            RoutePhase::Model | RoutePhase::Effort => Ok(()),
            RoutePhase::Readback => {
                let selection = if read_settings {
                    state.catalog.read_settings(settings, Some(&route.target))
                } else {
                    state
                        .catalog
                        .read_selection(version, settings, Some(&route.target))
                };
                selection.map(|confirmed| {
                    state.applied = confirmed;
                    effects.push(d::Effect::Restored(step.key));
                })
            }
        }
    });
    Ok(effects)
}

fn protocol_deadline(turn: &Active) -> Option<Instant> {
    (!turn.admitted)
        .then_some(turn.admission)
        .into_iter()
        .chain(turn.lifecycle_due)
        .chain(
            turn.tools
                .values()
                .filter_map(|tool| match tool.authorization {
                    ToolAuthorization::AwaitingNonExecution(due) if !tool.finished => Some(due),
                    _ => None,
                }),
        )
        .min()
}

fn native(
    domain: Domain<'_>,
    view: &d::View<'_, Claude>,
    msg: Option<&Message>,
) -> Result<d::Effects> {
    let (state, _, model) = domain.turn()?;
    let Some(Message::Wire(frame, workspace)) = msg else {
        return Err(invalid());
    };
    let Some(key) = state.active(view) else {
        return Ok(vec![]);
    };
    let step = view.step(key).ok_or_else(invalid)?;
    let old = state.session.active.as_ref().ok_or_else(invalid)?;
    let was_admitted = old.admitted;
    let old_deadline = protocol_deadline(old);
    let mut events = Vec::new();
    state
        .session
        .reduce_native(frame, workspace.as_deref(), model, &mut events)?;
    let turn = state.session.active.as_ref().unwrap();
    let admitted = turn.admitted;
    let deadline = protocol_deadline(turn);
    let mut out = Vec::new();
    if text(frame, "type") == Some("assistant") && !view.stopping() {
        let conflicts: Vec<_> = turn
            .reviews
            .iter()
            .filter(|p| turn.tools.get(&p.tool_id).is_some_and(|t| t.ambiguous))
            .map(|p| p.id.clone())
            .collect();
        for id in conflicts {
            decline_conflict(state, view, key, &id, &mut out)?;
        }
    }
    state.project_stop_withdrawal(&mut out);
    if !was_admitted && admitted {
        out.push(d::Effect::Admit(key));
    }
    if old_deadline != deadline {
        out.push(d::Effect::ForegroundDeadline(step, deadline));
    }
    for event in events {
        if let Some(id) = event.closed_tool {
            withdraw_matching(state, view, key, &mut out, |p| p.tool_id == id);
        }
        out.push(project(key, event.event));
    }
    state.progress(key, view.stopping(), &mut out);
    if settled(state, view)?.is_some() {
        let active = state.session.active.as_mut().ok_or_else(invalid)?;
        if active.proof.pending {
            return Ok(out);
        }
        if let (Some(turn), Some(lineage)) = (active.proof.witness.take(), &active.lineage) {
            active.proof.pending = true;
            state.proof.send_replace(Some((
                key,
                continuation::Advance {
                    scope: lineage.scope.clone(),
                    base: lineage.head,
                    turn,
                },
            )));
        } else {
            retire_reviews(state, key, &mut out);
            out.extend(settlement(state, step)?);
        }
    }
    Ok(out)
}

fn sealed(
    domain: Domain<'_>,
    view: &d::View<'_, Claude>,
    msg: Option<&Message>,
) -> Result<d::Effects> {
    let (state, _, _) = domain.turn()?;
    let Some(Message::Seal(key, proof)) = msg else {
        return Err(invalid());
    };
    if settled(state, view)? != Some(*key) {
        return Ok(vec![]);
    }
    let active = state.session.active.as_mut().ok_or_else(invalid)?;
    if !std::mem::take(&mut active.proof.pending) {
        return Ok(vec![]);
    }
    let mut out = Vec::new();
    if let (Some((head, seal)), true, Some(mut lineage)) =
        (proof, active.proof.idle, active.lineage.take())
    {
        lineage.head = Some(*head);
        state.session.lineage = Some(lineage);
        out.push(d::Effect::Project(
            *key,
            Fact::evidence(RuntimeEventKind::NativeContextSeal(*seal)),
        ));
    }
    retire_reviews(state, *key, &mut out);
    out.extend(settlement(state, view.step(*key).ok_or_else(invalid)?)?);
    Ok(out)
}

fn display_tick(
    domain: Domain<'_>,
    view: &d::View<'_, Claude>,
    msg: Option<&Message>,
) -> Result<d::Effects> {
    let (state, _, _) = domain.turn()?;
    let Some(Message::Refresh(key, due)) = msg else {
        return Err(invalid());
    };
    let mut out = vec![];
    let current = *state.refresh.borrow();
    if current == Some((*key, *due)) && state.active(view) == Some(*key) {
        state.progress(*key, view.stopping(), &mut out);
    }
    Ok(out)
}

fn settled(state: &Turn, view: &d::View<'_, Claude>) -> Result<Option<Attempt>> {
    let Some(key) = state.active(view) else {
        return Ok(None);
    };
    let turn = state.session.active.as_ref().ok_or_else(invalid)?;
    let stop_written = view.active(d::Slot::Interrupt).any(|a| view.committed(a));
    if turn.terminal.is_none()
        || turn.lifecycle_due.is_some()
        || stop_written && turn.interrupted.as_ref().is_none_or(|i| !i.acknowledged)
    {
        return Ok(None);
    }
    if matches!(turn.terminal, Some(End::Aborted)) && !stop_written {
        return Err(invalid());
    }
    if turn.auth_error {
        return Err(auth_error());
    }
    if !turn.admitted || turn.tools.values().any(|t| !t.finished) {
        return Ok(None);
    }
    Ok(Some(key))
}

fn settlement(state: &Turn, step: d::Step) -> Result<d::Effects> {
    let key = step.key;
    let turn = state.session.active.as_ref().ok_or_else(invalid)?;
    let end = turn.terminal.ok_or_else(invalid)?;
    let failed = matches!(end, End::Error) || turn.native_error;
    Ok(vec![
        d::Effect::Prove(step),
        d::Effect::Candidate(key, Settlement::Run, vec![]),
        project(
            key,
            timeline_event(TimelineFact::TurnEnd {
                reason: Some(
                    match end {
                        End::Aborted => "cancelled",
                        _ if failed => "error",
                        _ => "end_turn",
                    }
                    .into(),
                ),
                error_message: failed.then(|| {
                    if turn.rate_limited {
                        "Claude Code reported a rate limit; check your usage before sending again"
                            .into()
                    } else {
                        "Claude Code reported a model or execution error".into()
                    }
                }),
                error_code: None,
            }),
        ),
        project(key, timeline_event(TimelineFact::RunFinished)),
        project(
            key,
            AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                request_id: turn.input_id.clone(),
                session_id: state.session.session.clone(),
                confirmed: true,
            }),
        ),
        d::Effect::Terminal(key, evidence(status_event(AgentStatus::Idle))),
    ])
}

fn interrupt(
    _: d::Context<Claude>,
    mut lease: d::OpLease<Claude, d::Interrupt>,
    _: d::Interrupt,
) -> d::Workflow {
    Box::pin(async move {
        let stop = lease.key();
        let run = stop.run;
        if let Err(e) = lease
            .wait_for(|s| s.turn.writing_prompt.get().filter(|a| a.run == run))
            .await
        {
            return lease.fail(e);
        }
        let prepared = lease
            .transition(|domain| {
                let (s, wire, _) = domain.turn()?;
                let id = wire.next_id(1)?;
                let turn = s
                    .session
                    .active
                    .as_mut()
                    .filter(|a| a.terminal.is_none() && a.interrupted.is_none())
                    .ok_or_else(invalid)?;
                turn.interrupted = Some(Interrupt {
                    id: id.clone(),
                    acknowledged: false,
                });
                action(&id, json!({"subtype":"interrupt"}))
            })
            .and_then(|r| r);
        let frame = match prepared {
            Ok(f) => f,
            Err(e) => return lease.fail(e),
        };
        if let Err(e) = lease.send_one_way(frame, Instant::now() + WRITE).await {
            return lease.fail(e);
        }
        let pending = lease
            .transition(|domain| {
                let (s, _, _) = domain.turn()?;
                let mut pending = vec![];
                let owner = s.run.ok_or_else(invalid)?;
                s.closed_on_stop = s
                    .session
                    .active
                    .as_ref()
                    .and_then(|a| a.reviews.front())
                    .map(|p| approval_key(owner, &p.id));
                while let Some(p) = s
                    .session
                    .active
                    .as_mut()
                    .and_then(|a| a.reviews.pop_front())
                {
                    pending.push(s.refuse(p.id, Some(stop), false)?);
                }
                Ok::<_, RuntimeError>(pending)
            })
            .and_then(|r| r);
        let pending = match pending {
            Ok(p) => p,
            Err(e) => return lease.fail(e),
        };
        for (token, deadline) in pending {
            if let Err(e) = lease.refuse_reverse(token, deadline).await {
                return lease.fail(e);
            }
        }
        lease.handoff()
    })
}

fn interrupt_ack(
    domain: Domain<'_>,
    view: &d::View<'_, Claude>,
    msg: Option<&Message>,
) -> Result<d::Effects> {
    let Some(Message::Wire(frame, _)) = msg else {
        return Err(invalid());
    };
    let Some(stop) = view.active(d::Slot::Interrupt).find(|a| view.committed(*a)) else {
        return Ok(vec![]);
    };
    let (state, _, _) = domain.turn()?;
    let response = &frame["response"];
    let turn = state.session.active.as_mut().ok_or_else(invalid)?;
    let request = turn.interrupted.as_mut().ok_or_else(invalid)?;
    if text(response, "request_id") != Some(&request.id) || request.acknowledged {
        return Ok(vec![]);
    }
    if text(response, "subtype") != Some("success")
        || frame
            .get("session_id")
            .is_some_and(|id| id != &state.session.session)
    {
        return Err(invalid());
    }
    request.acknowledged = true;
    let mut out = vec![d::Effect::Prove(view.step(stop).ok_or_else(invalid)?)];
    if settled(state, view)?.is_some() {
        out.push(stop_terminal(stop));
    }
    Ok(out)
}

fn stop_terminal(stop: Attempt) -> d::Effect {
    d::Effect::Terminal(
        stop,
        Fact::evidence(RuntimeEventKind::NativeControlFinished),
    )
}
fn settle_interrupt(
    state: &State,
    view: &d::View<'_, Claude>,
    msg: &Message,
) -> Result<d::Effects> {
    let Message::Wire(frame, _) = msg else {
        return Ok(vec![]);
    };
    if !matches!(
        text(frame, "type"),
        Some("result" | "command_lifecycle" | "user")
    ) || settled(&state.turn, view)?.is_none()
    {
        return Ok(vec![]);
    }
    Ok(view
        .active(d::Slot::Interrupt)
        .filter(|a| view.committed(*a))
        .map(stop_terminal)
        .collect())
}
fn settle_after_ack(
    state: &State,
    view: &d::View<'_, Claude>,
    msg: &Message,
) -> Result<d::Effects> {
    let Message::Wire(frame, _) = msg else {
        return Ok(vec![]);
    };
    if text(frame, "type") != Some("control_response") {
        return Ok(vec![]);
    }
    let state = &state.turn;
    let Some(key) = settled(state, view)? else {
        return Ok(vec![]);
    };
    let turn = state.session.active.as_ref().ok_or_else(invalid)?;
    if !turn
        .interrupted
        .as_ref()
        .is_some_and(|i| i.acknowledged && text(&frame["response"], "request_id") == Some(&i.id))
    {
        return Ok(vec![]);
    }
    let mut out = vec![];
    // The result can precede the ACK; close callback ownership before publishing terminal evidence.
    if let Some(review) = state.closed_on_stop.as_ref() {
        out.push(project(key, AgentEvent::Interaction(withdrawn(review))));
    }
    emit_review_retirement(turn, key, &mut out);
    out.extend(settlement(state, view.step(key).ok_or_else(invalid)?)?);
    Ok(out)
}

fn reverse(
    domain: Domain<'_>,
    view: &d::View<'_, Claude>,
    msg: Option<&Message>,
) -> Result<d::Effects> {
    let Some(Message::Wire(frame, _)) = msg else {
        return Err(invalid());
    };
    let id = text(frame, "request_id")
        .filter(|id| valid_id(id))
        .ok_or_else(invalid)?;
    let (state, _, _) = domain.turn()?;
    let mut out = vec![];
    if state.session.approvals.contains(id) || state.refusals.values().any(|n| n.id == id) {
        if let Some(owner) = state.active(view).filter(|_| !view.stopping()) {
            if frame
                .get("session_id")
                .is_none_or(|session| session == &state.session.session)
                && state.session.active.as_ref().is_some_and(|turn| {
                    turn.reviews
                        .iter()
                        .any(|p| p.id == id && p.request != frame["request"])
                })
            {
                decline_conflict(state, view, owner, id, &mut out)?;
            }
        }
        return Ok(out);
    }
    let unsupported = !matches!(
        text(&frame["request"], "subtype"),
        Some("can_use_tool" | "authentication")
    );
    if state.session.approvals.len() >= 4096 {
        state.negative(id.into(), unsupported, &mut out)?;
        return Ok(out);
    }
    state.session.approvals.insert(id.into());
    if state.active(view).is_some() {
        state.project_stop_withdrawal(&mut out);
    }
    let Some(owner) = state.active(view).filter(|_| !view.stopping()) else {
        state.negative(id.into(), unsupported, &mut out)?;
        return Ok(out);
    };
    match state.session.prepare_review(frame, owner.binding, false) {
        Ok(pending) => {
            let turn = state.session.active.as_mut().ok_or_else(invalid)?;
            out.push(d::Effect::Open(approval_key(owner, id)));
            if turn.reviews.is_empty() {
                out.push(project(
                    owner,
                    AgentEvent::Interaction(pending.event.clone()),
                ));
            }
            turn.reviews.push_back(pending);
        }
        Err(reason) => {
            state.negative(id.into(), unsupported, &mut out)?;
            out.push(project(
                owner,
                AgentEvent::Interaction(e_agent_adapter::permission::review_declined(reason)),
            ));
        }
    }
    state.progress(owner, view.stopping(), &mut out);
    Ok(out)
}

fn decline_conflict(
    state: &mut Turn,
    view: &d::View<'_, Claude>,
    owner: Attempt,
    id: &str,
    out: &mut d::Effects,
) -> Result<()> {
    if !state
        .answer
        .as_ref()
        .is_some_and(|(attempt, key)| key.request == id && view.committed(*attempt))
    {
        state.negative(id.into(), false, out)?;
    }
    withdraw_matching(state, view, owner, out, |p| p.id == id);
    out.push(project(
        owner,
        AgentEvent::Interaction(e_agent_adapter::permission::review_declined(
            "conflicting Claude Code tool or request identity",
        )),
    ));
    Ok(())
}

fn withdraw_matching(
    state: &mut Turn,
    view: &d::View<'_, Claude>,
    owner: Attempt,
    out: &mut d::Effects,
    predicate: impl Fn(&Pending) -> bool,
) {
    let Some(turn) = state.session.active.as_mut() else {
        return;
    };
    let head = turn
        .reviews
        .front()
        .filter(|p| predicate(p))
        .map(|p| approval_key(owner, &p.id));
    let mut ids = vec![];
    turn.reviews.retain(|p| {
        let matched = predicate(p);
        if matched {
            ids.push(p.id.clone());
        }
        !matched
    });
    let next = turn.reviews.front().map(|p| p.event.clone());
    for id in ids {
        out.push(d::Effect::Close(approval_key(owner, &id)));
    }
    if let Some(key) = head {
        out.push(project(owner, AgentEvent::Interaction(withdrawn(&key))));
        if !view.stopping() {
            out.extend(next.map(|event| project(owner, AgentEvent::Interaction(event))));
        }
    }
}
fn native_withdraw(
    domain: Domain<'_>,
    view: &d::View<'_, Claude>,
    msg: Option<&Message>,
) -> Result<d::Effects> {
    let Some(Message::Wire(frame, _)) = msg else {
        return Err(invalid());
    };
    let (state, _, _) = domain.turn()?;
    let mut out = vec![];
    if frame
        .get("session_id")
        .is_some_and(|id| id != &state.session.session)
    {
        return Ok(out);
    }
    let id = text(frame, "request_id")
        .filter(|id| valid_id(id))
        .ok_or_else(invalid)?;
    state.refusals.retain(|_, n| n.id != id);
    if let Some(owner) = state.active(view) {
        state.project_stop_withdrawal(&mut out);
        withdraw_matching(state, view, owner, &mut out, |p| p.id == id);
        state.progress(owner, view.stopping(), &mut out);
    }
    Ok(out)
}

fn emit_review_retirement(turn: &Active, key: Attempt, out: &mut d::Effects) {
    if let Some(p) = turn.reviews.front() {
        out.push(project(
            key,
            AgentEvent::Interaction(withdrawn(&approval_key(key, &p.id))),
        ));
    }
    out.extend(
        turn.reviews
            .iter()
            .map(|p| d::Effect::Close(approval_key(key, &p.id))),
    );
}
fn retire_reviews(state: &mut Turn, key: Attempt, out: &mut d::Effects) {
    if let Some(turn) = state.session.active.as_mut() {
        emit_review_retirement(turn, key, out);
        turn.reviews.clear();
    }
}

fn decide(
    _: d::Context<Claude>,
    lease: d::OpLease<Claude, d::ToolDecision>,
    input: d::ToolDecision,
) -> d::Workflow {
    Box::pin(async move {
        let decision = match lease.decision() {
            Ok(d) => d,
            Err(e) => return lease.fail(e),
        };
        let frame = lease
            .transition(|domain| {
                let AnswerDomain {
                    owner,
                    turn,
                    answer,
                    ..
                } = domain.answer()?;
                let pending = turn
                    .filter(|_| owner == Some(decision.owner))
                    .and_then(|a| a.reviews.front())
                    .filter(|p| {
                        p.id == decision.request
                            && input.0.request_id == p.id
                            && input.0.binding == decision.owner.binding
                    })
                    .ok_or_else(stale)?;
                let msg = decision_frame(
                    &pending.id,
                    (input.1 == ApprovalDecision::Approve)
                        .then(|| pending.request["input"].clone()),
                );
                *answer = Some((lease.key(), decision));
                encode(&msg)
            })
            .and_then(|r| r);
        match frame {
            Ok(bytes) => lease.reply_once(bytes, Instant::now() + WRITE).await,
            Err(e) => lease.fail(e),
        }
    })
}
