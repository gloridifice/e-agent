use super::*;
use e_agent_adapter::{dispatch as d, jsonl};
use e_agent_kernel::{timing::route_confirmation_budget, turn::Settlement};
use e_runtime::operation::{Attempt, DecisionKey, DecisionKind, Fact, Refusal, Scope, Target};
use std::{cell::Cell, collections::VecDeque, sync::OnceLock};

pub(crate) struct State {
    wire: Wire,
    route: RouteState,
    turn: TurnState,
}

pub(crate) struct Wire {
    id: String,
    next_id: u64,
}

pub(crate) struct RouteState {
    catalog: Catalog,
    metadata: Option<ModelProvider>,
    selection: Option<Selection>,
    route_reply: Option<Result<(), RuntimeError>>,
}

pub(crate) struct TurnState {
    cwd: PathBuf,
    trust: Option<crate::TrustProof>,
    witness: Option<reuse::Witness>,
    restoring: bool,
    guidance: Vec<String>,
    prompt: Option<(Attempt, Prompt)>,
    writing_prompt: Cell<Option<Attempt>>,
    decisions: VecDeque<Pending>,
    closed_on_stop: Option<DecisionKey>,
    seen: std::collections::HashSet<Value>,
    sequence: u64,
    refusals: HashMap<u64, (Option<Attempt>, Value)>,
    refusal_sequence: u64,
}

struct Selection {
    owner: Attempt,
    option: String,
    wanted: String,
    target: ModelSelection,
    model_step: bool,
}

pub(crate) struct Pending {
    key: DecisionKey,
    native_id: Value,
    review: tools::Review,
    answer: Option<(Attempt, ApprovalDecision)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Select {
    Update,
    Config,
    Reverse,
    Withdraw,
}

pub(crate) struct Cursor;

pub(crate) struct Observed {
    frame: Frame,
    seal: Option<[u8; 32]>,
}

pub(crate) enum Domain<'a> {
    Turn(&'a mut TurnState, &'a mut Wire),
    Route(&'a mut RouteState, &'a mut Wire),
    Answer(&'a mut VecDeque<Pending>, bool),
    Read,
}

impl<'a> Domain<'a> {
    fn turn(self) -> d::Result<(&'a mut TurnState, &'a mut Wire)> {
        match self {
            Self::Turn(state, wire) => Ok((state, wire)),
            _ => Err(unexpected()),
        }
    }
    fn route(self) -> d::Result<(&'a mut RouteState, &'a mut Wire)> {
        match self {
            Self::Route(state, wire) => Ok((state, wire)),
            _ => Err(unexpected()),
        }
    }
    fn answer(self) -> d::Result<(&'a mut VecDeque<Pending>, bool)> {
        match self {
            Self::Answer(queue, visible) => Ok((queue, visible)),
            _ => Err(unexpected()),
        }
    }
}

fn uncertain(message: &'static str) -> RuntimeError {
    error(Kind::Uncertain, message)
}
fn stale() -> RuntimeError {
    error(
        Kind::Rejected,
        "Cursor approval request is no longer active",
    )
}
fn unexpected() -> RuntimeError {
    uncertain("Cursor ACP evidence could not be associated with its owning operation")
}

impl d::Protocol for Cursor {
    type State = State;
    type Domain<'a> = Domain<'a>;
    fn domain(state: &mut State, slot: d::Slot) -> Self::Domain<'_> {
        match slot {
            d::Slot::Prompt | d::Slot::Interrupt => Domain::Turn(&mut state.turn, &mut state.wire),
            d::Slot::ModelSet => Domain::Route(&mut state.route, &mut state.wire),
            d::Slot::ToolDecision => {
                let visible = state
                    .turn
                    .prompt
                    .as_ref()
                    .is_some_and(|(_, p)| !p.stopping && p.diagnostic.is_none());
                Domain::Answer(&mut state.turn.decisions, visible)
            }
            _ => Domain::Read,
        }
    }
    type Selector = Select;
    type Rpc = (String, u64);
    type Message = Observed;
    type Baseline = ModelSelection;
    const MAX_FRAME: usize = MAX_OUTBOUND_FRAME;
    const MAX_RECEIPT: usize = 32 * 1024 * 1024;
    fn bytes(fact: &Fact) -> usize {
        match fact.as_evidence() {
            // The semantic projection has bounded collections and no native payloads.
            Some(RuntimeEventKind::Agent(event)) => encoded_size(event),
            _ => 1024,
        }
    }
    fn validate(
        state: &State,
        slot: d::Slot,
        target: Target,
        scope: Option<&Scope>,
    ) -> Result<(), Refusal> {
        if slot == d::Slot::Prompt && scope.is_some() {
            return Err(Refusal::Failed(error(
                Kind::Rejected,
                "Cursor ordinary input does not take a scoped grant",
            )));
        }
        if slot == d::Slot::ToolDecision
            && !matches!(scope, Some(Scope::Decision(key))
            if target == key.owner.run.map_or(Target::BindingOnly, Target::Run)
                && state.turn.decisions.front().is_some_and(|p| &p.key == key))
        {
            return Err(Refusal::Failed(stale()));
        }
        Ok(())
    }
    fn permitted(state: &State, key: Attempt, slot: d::Slot, _: u64) -> bool {
        match slot {
            d::Slot::Prompt => state.turn.prompt.as_ref().is_some_and(|(owner, _)| {
                if *owner != key {
                    return false;
                }
                // Under the writer lock, with no scoped grant remaining to check.
                state.turn.writing_prompt.set(Some(key));
                true
            }),
            d::Slot::Interrupt => state
                .turn
                .prompt
                .as_ref()
                .is_some_and(|(owner, p)| owner.run == key.run && p.stopping),
            d::Slot::ModelSet => state.route.selection.as_ref().is_some_and(|s| {
                s.owner == key
                    && if s.model_step {
                        s.option == state.route.catalog.option
                            && state.route.catalog.contains(&s.wanted)
                    } else {
                        state.route.catalog.current == s.target.model
                            && state
                                .route
                                .catalog
                                .effort
                                .as_ref()
                                .is_some_and(|e| s.option == e.option && e.contains(&s.wanted))
                    }
            }),
            d::Slot::ToolDecision => state.turn.decisions.front().is_some_and(|p| {
                p.answer.is_some_and(|(answer, _)| answer == key)
                    && state.turn.prompt.as_ref().is_some_and(|(owner, turn)| {
                        *owner == p.key.owner
                            && !turn.stopping
                            && !turn.detached
                            && turn.pending_end.is_none()
                            && turn.diagnostic.is_none()
                            && !turn.closed(&p.review.tool_id)
                    })
            }),
            _ => false,
        }
    }
    fn take_refusal(state: &mut State, token: u64) -> d::Result<Option<Vec<u8>>> {
        state
            .turn
            .refusals
            .remove(&token)
            .map(|(_, msg)| encode(&msg))
            .transpose()
    }
    fn reply_written(domain: Domain<'_>, key: &DecisionKey) -> d::Result<Vec<InteractionEvent>> {
        let (decisions, visible) = domain.answer()?;
        // A tool result can reach the reader before the writer's flush callback.
        let Some(front) = decisions.front().filter(|p| &p.key == key) else {
            return Ok(vec![]);
        };
        let mut events = vec![withdrawn(&front.key)];
        if front
            .answer
            .is_some_and(|(_, answer)| answer == ApprovalDecision::Deny)
        {
            events.extend(
                front
                    .review
                    .full_only
                    .map(e_agent_adapter::permission::review_declined),
            );
        }
        decisions.pop_front();
        if visible {
            events.extend(decisions.front().map(review_event));
        }
        Ok(events)
    }
}

fn encoded_size(event: &AgentEvent) -> usize {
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
    let mut count = Count(0);
    if serde_json::to_writer(&mut count, event).is_err() {
        return usize::MAX;
    }
    // Charge allocation and collection overhead as well as the serialized contents.
    count.0.saturating_mul(4).saturating_add(1024)
}

pub(crate) fn manifest() -> d::Result<Arc<d::Features<Cursor>>> {
    static TABLE: OnceLock<Arc<d::Features<Cursor>>> = OnceLock::new();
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
                h.response(prompt_reply);
                h.handle(Select::Update, update);
                h.handle(Select::Reverse, reverse);
                h.handle(Select::Withdraw, native_withdraw);
            },
        },
        interrupt: Handler {
            start: interrupt,
            register: |h| {
                transfer(h);
                h.observe(stop_reply);
            },
        },
        model_get: Supported(Handler {
            start: models,
            register: |_| {},
        }),
        model_set: Supported(Handler {
            start: model_set,
            register: |h| {
                h.response(route_reply);
                h.handle(Select::Config, configuration);
            },
        }),
        decide_approval: Supported(Handler {
            start: decide,
            register: |_| {},
        }),
        steering: No,
        withdrawal: No,
        clear_asap: No,
        ping: No,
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

fn transfer(h: &mut d::Hooks<Cursor>) {
    h.transferable(|_, _, _| Ok(vec![]));
    h.on_cleanup(|_, _, _| Ok(vec![]));
    h.on_timeout(|_, _, _| Ok(vec![]));
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn drive(
    session: Session,
    transport: Transport,
    profile: Profile,
    launch: LaunchRequest,
    endpoint: e_runtime::DispatchEndpoint,
    table: Arc<d::Features<Cursor>>,
    proof: Option<crate::TrustProof>,
    recording: Option<(reuse::Store, reuse::Replay)>,
) -> d::Result<()> {
    let e_agent_acp::LiveTransport {
        stdin,
        mut stdout,
        next_id,
        exit,
        cleanup,
    } = transport.into_live();
    let id = session.id.clone();
    let witness = reuse::Witness::default();
    let mut recorder = recording.and_then(|(store, replay)| {
        reuse::Recorder::new(store, &profile, replay, witness.clone(), &id)
    });
    let state = State {
        wire: Wire {
            id: session.id,
            next_id,
        },
        route: RouteState {
            catalog: session.catalog,
            metadata: session.metadata,
            selection: None,
            route_reply: None,
        },
        turn: TurnState {
            cwd: launch.cwd,
            trust: proof,
            witness: recorder.is_some().then_some(witness),
            restoring: session.restored,
            guidance: launch.system_guidance,
            prompt: None,
            writing_prompt: Cell::new(None),
            decisions: VecDeque::new(),
            closed_on_stop: None,
            seen: Default::default(),
            sequence: 0,
            refusals: HashMap::new(),
            refusal_sequence: 0,
        },
    };
    d::Driver::new(BACKEND, endpoint, table, state)
        .with_exit(exit)
        .run(
            stdin,
            move |tx| async move {
                while let Some(frame) = stdout.recv_for(&id).await {
                    let frame = frame?;
                    let seal = match recorder.as_mut() {
                        Some(recorder) => recorder.observe(&id, &frame).await,
                        None => None,
                    };
                    let observed = Observed { frame, seal };
                    let incoming = match &observed.frame {
                        Frame::Gap => e_agent_adapter::jsonl::gap(),
                        Frame::Reply { id: n, .. } => {
                            d::Incoming::Response((id.clone(), *n), observed)
                        }
                        Frame::Call { .. } => d::Incoming::Reverse(vec![Select::Reverse], observed),
                        Frame::Notification { method, params } if method == acp::UPDATE => {
                            let selector =
                                if params["update"]["sessionUpdate"] == "config_option_update" {
                                    Select::Config
                                } else {
                                    Select::Update
                                };
                            d::Incoming::Notification(vec![selector], observed)
                        }
                        Frame::Notification { method, .. } if method == "$/cancelRequest" => {
                            d::Incoming::Notification(vec![Select::Withdraw], observed)
                        }
                        Frame::Notification { .. } => continue,
                    };
                    if tx.send(incoming).await.is_err() {
                        return Ok(());
                    }
                }
                Err(error(Kind::Transport, "Cursor ACP stdout closed"))
            },
            Box::pin(async move {
                let result = cleanup.await;
                drop(profile);
                result
            }),
            |slot| {
                if slot == d::Slot::ModelSet {
                    let now = Instant::now().into_std();
                    route_confirmation_budget(BACKEND, now).remaining(now)
                } else {
                    CONTROL
                }
            },
        )
        .await
}

fn encode(msg: &Value) -> d::Result<Vec<u8>> {
    jsonl::encode_frame(msg, MAX_OUTBOUND_FRAME).map_err(|_| {
        error(
            Kind::Rejected,
            "Cursor ACP frame exceeds its transport limit",
        )
    })
}

impl Wire {
    fn request(&mut self, method: &str, params: Value) -> d::Result<d::Frame<Cursor>> {
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or_else(unexpected)?;
        Ok(d::Frame {
            bytes: encode(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?,
            rpc: Some((self.id.clone(), id)),
            deadline: Instant::now() + CONTROL,
        })
    }
}

impl TurnState {
    fn refuse(&mut self, response: Value, stop: Option<Attempt>) -> d::Result<(u64, Instant)> {
        if self.refusals.len() >= 64 {
            return Err(unexpected());
        }
        self.refusal_sequence = self
            .refusal_sequence
            .checked_add(1)
            .ok_or_else(unexpected)?;
        self.refusals
            .insert(self.refusal_sequence, (stop, response));
        Ok((self.refusal_sequence, Instant::now() + CONTROL))
    }
    fn negative(&mut self, response: Value, out: &mut d::Effects) -> d::Result<()> {
        let (token, deadline) = self.refuse(response, None)?;
        out.push(d::Effect::RefuseReverse { token, deadline });
        Ok(())
    }
    fn active(&self, view: &d::View<'_, Cursor>) -> Option<Attempt> {
        let key = view.foreground()?;
        self.prompt
            .as_ref()
            .filter(|(owner, _)| *owner == key && view.committed(key))?;
        Some(key)
    }
    fn project_stop_withdrawal(&mut self, out: &mut d::Effects) {
        if let Some(key) = self.closed_on_stop.take() {
            out.push(projection(
                key.owner,
                AgentEvent::Interaction(withdrawn(&key)),
            ));
        }
    }
    fn admit(&mut self, key: Attempt, session_id: &str, out: &mut d::Effects) {
        let p = &mut self.prompt.as_mut().expect("owned turn").1;
        let Some(text) = p.original.take() else {
            return;
        };
        self.guidance.clear();
        self.trust = None;
        self.restoring = false;
        out.extend([
            d::Effect::Admit(key),
            projection(
                key,
                AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                    request_id: p.id.to_string(),
                    session_id: session_id.into(),
                    expects_run: true,
                }),
            ),
            projection(
                key,
                timeline_event(TimelineFact::UserMessage {
                    text,
                    source_kind: Some("user".into()),
                    content: vec![],
                    source: MessageSource::default(),
                }),
            ),
            projection(key, timeline_event(TimelineFact::RunStarted)),
            projection(key, timeline_event(TimelineFact::TurnStart)),
        ]);
    }
}

impl RouteState {
    fn event(&self) -> AgentEvent {
        AgentEvent::Catalog(self.catalog.event(self.metadata.as_ref()))
    }
}

fn evidence(event: AgentEvent) -> Fact {
    Fact::evidence(RuntimeEventKind::Agent(event))
}
fn projection(key: Attempt, event: AgentEvent) -> d::Effect {
    d::Effect::Project(key, evidence(event))
}
fn binding(event: AgentEvent) -> d::Effect {
    d::Effect::Binding(Box::new(RuntimeEventKind::Agent(event)))
}
fn status_event(status: AgentStatus) -> AgentEvent {
    AgentEvent::Session(SessionEvent::Status(status))
}

fn prompt(
    ctx: d::Context<Cursor>,
    lease: d::OpLease<Cursor, d::Prompt>,
    input: d::Prompt,
) -> d::Workflow {
    Box::pin(async move {
        let Some(text) = input
            .0
            .plain_text()
            .filter(|s| !s.trim().is_empty() && s.len() <= MAX_PROMPT_TEXT)
        else {
            return lease.fail(error(
                Kind::Rejected,
                "Cursor requires one nonempty bounded text prompt",
            ));
        };
        let trust = match ctx.read(|s| {
            s.turn
                .trust
                .clone()
                .map(|proof| (proof, s.turn.cwd.clone()))
        }) {
            Ok(trust) => trust,
            Err(e) => return lease.fail(e),
        };
        if let Some((proof, cwd)) = trust {
            match tokio::task::spawn_blocking(move || proof.verify(&cwd)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return lease.fail(e),
                Err(_) => return lease.fail(unexpected()),
            }
        }
        let key = lease.key();
        let built = lease
            .transition(|domain| {
                let (s, wire) = domain.turn()?;
                let text_block = acp_prompt_with_instructions(text, &s.guidance, false).0;
                let id = wire.next_id;
                let frame = wire.request(
                    "session/prompt",
                    json!({"sessionId":wire.id,"prompt":[acp::text_block(&text_block)]}),
                )?;
                if let Some(witness) = &s.witness {
                    witness.start(id, text_block);
                }
                s.prompt = Some((key, Prompt::new(id, text.into())));
                s.writing_prompt.set(None);
                s.closed_on_stop = None;
                // A retired stop can leave its not-yet-committed denials superseded.
                s.refusals.retain(|_, (stop, _)| stop.is_none());
                Ok((frame, wire.id.clone(), id))
            })
            .and_then(|f| f);
        let (frame, session_id, id) = match built {
            Ok(f) => f,
            Err(e) => return lease.fail(e),
        };
        if let Err(e) = lease
            .project(evidence(AgentEvent::Interaction(
                InteractionEvent::PromptDispatched {
                    record_id: None,
                    request_id: id.to_string(),
                    session_id,
                },
            )))
            .and_then(|()| lease.project(evidence(status_event(AgentStatus::Running))))
        {
            return lease.fail(e);
        }
        lease.stage_prompt(frame).await
    })
}

fn interrupt(
    _: d::Context<Cursor>,
    mut lease: d::OpLease<Cursor, d::Interrupt>,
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
        let frame = lease
            .transition(|domain| {
                let (s, wire) = domain.turn()?;
                let (_, turn) = s
                    .prompt
                    .as_mut()
                    .filter(|(owner, _)| owner.run == run)
                    .ok_or_else(unexpected)?;
                if std::mem::replace(&mut turn.stopping, true) {
                    return Err(unexpected());
                }
                encode(
                    &json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":wire.id}}),
                )
            })
            .and_then(|f| f);
        let bytes = match frame {
            Ok(f) => f,
            Err(e) => return lease.fail(e),
        };
        if let Err(e) = lease.send_one_way(bytes, Instant::now() + CONTROL).await {
            return lease.fail(e);
        }
        let pending = lease
            .transition(|domain| {
                let (s, _) = domain.turn()?;
                let mut pending = Vec::new();
                s.closed_on_stop = s.decisions.front().map(|d| d.key.clone());
                while let Some(d) = s.decisions.pop_front() {
                    pending.push(s.refuse(tools::permission(d.native_id, None), Some(stop))?);
                }
                Ok::<_, RuntimeError>(pending)
            })
            .and_then(|r| r);
        let pending = match pending {
            Ok(items) => items,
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

fn models(
    ctx: d::Context<Cursor>,
    lease: d::OpLease<Cursor, d::ModelGet>,
    _: d::ModelGet,
) -> d::Workflow {
    Box::pin(async move {
        match ctx.read(|s| s.route.event()) {
            Ok(event) => lease.finish(evidence(event)),
            Err(e) => lease.fail(e),
        }
    })
}

fn model_set(
    ctx: d::Context<Cursor>,
    mut lease: d::OpLease<Cursor, d::ModelSet>,
    target: d::ModelSet,
) -> d::Workflow {
    Box::pin(async move {
        let target = target.0;
        let base = match ctx.read(|s| {
            (
                s.route.catalog.selection(),
                s.route.catalog.contains(&target.model),
            )
        }) {
            Ok((base, true)) if target.provider == PROVIDER => base,
            Ok(_) => {
                return lease.fail(error(
                    Kind::Rejected,
                    "Cursor did not advertise that exact model",
                ))
            }
            Err(e) => return lease.fail(e),
        };
        let key = lease.key();
        let mut registered = false;
        for model_step in [true, false] {
            let next = lease.transition(|domain| {
                let (s, wire) = domain.route()?;
                let (opt, wanted) = if model_step {
                    if s.catalog.current == target.model { return Ok(None); }
                    (s.catalog.option.clone(), target.model.clone())
                } else {
                    let Some(wanted) = target.reasoning_effort.as_deref() else { return Ok(None); };
                    let effort = s.catalog.effort.as_ref().filter(|e| e.contains(wanted)).ok_or_else(|| {
                        error(Kind::Rejected, "Cursor did not advertise that exact reasoning value for the selected model; no input was sent")
                    })?;
                    if effort.current == wanted { return Ok(None); }
                    (effort.option.clone(), wanted.into())
                };
                let frame = wire.request("session/set_config_option", json!({"sessionId":wire.id,"configId":opt,"value":wanted}))?;
                s.route_reply = None;
                s.selection = Some(Selection { owner: key, option: opt, wanted, target: target.clone(), model_step });
                Ok(Some(frame))
            }).and_then(|f| f);
            let frame = match next {
                Ok(Some(f)) => f,
                Ok(None) => continue,
                Err(e) => return lease.fail(e),
            };
            if !registered {
                if let Err(e) = lease.restore_before_write(d::Restoration {
                    baseline: base.clone(),
                    deadline: route_confirmation_budget(BACKEND, Instant::now().into_std())
                        .deadline()
                        .into(),
                }) {
                    return lease.fail(e);
                }
                registered = true;
            }
            if let Err(e) = lease.exchange(frame).await {
                return lease.fail(e);
            }
            match lease
                .transition(|domain| {
                    domain
                        .route()?
                        .0
                        .route_reply
                        .take()
                        .ok_or_else(unexpected)
                        .and_then(|r| r)
                })
                .and_then(|r| r)
            {
                Ok(()) => {}
                Err(e) => return lease.fail(e),
            }
        }
        match ctx.read(|s| (s.route.event(), s.route.catalog.selection())) {
            Ok((event, confirmed)) => match lease.project(evidence(event)) {
                Ok(()) => lease.finish(Fact::RouteConfirmed(confirmed)),
                Err(e) => lease.fail(e),
            },
            Err(e) => lease.fail(e),
        }
    })
}

fn route_reply(
    domain: Domain<'_>,
    view: &d::View<'_, Cursor>,
    frame: Option<&Observed>,
) -> d::Result<d::Effects> {
    let (d::Cause::Response(step), Some(Frame::Reply { result, .. })) =
        (view.cause, frame.map(|f| &f.frame))
    else {
        return Err(unexpected());
    };
    let (state, wire) = domain.route()?;
    if result
        .as_ref()
        .is_ok_and(|r| r.get("sessionId").is_some_and(|id| id != &wire.id))
    {
        return Err(unexpected());
    }
    let select = state
        .selection
        .take()
        .filter(|s| s.owner == step.key)
        .ok_or_else(unexpected)?;
    let mut effects = vec![d::Effect::Prove(step)];
    state.route_reply = Some(
        match result
            .as_ref()
            .ok()
            .and_then(Catalog::parse)
            .filter(|next| {
                next.current == select.target.model
                    && (select.model_step || next.current_effort() == Some(&select.wanted))
            }) {
            Some(next) => {
                if select
                    .target
                    .reasoning_effort
                    .as_deref()
                    .is_none_or(|e| next.current_effort() == Some(e))
                {
                    effects.push(d::Effect::Restored(step.key));
                }
                state.catalog = next;
                Ok(())
            }
            None => Err(uncertain(
                "Cursor did not confirm the exact model or reasoning; no input was sent",
            )),
        },
    );
    Ok(effects)
}

fn prompt_reply(
    domain: Domain<'_>,
    view: &d::View<'_, Cursor>,
    frame: Option<&Observed>,
) -> d::Result<d::Effects> {
    let (
        d::Cause::Response(step),
        Some(Observed {
            frame: Frame::Reply { id, result },
            seal,
        }),
    ) = (view.cause, frame)
    else {
        return Err(unexpected());
    };
    let (state, wire) = domain.turn()?;
    if state.active(view) != Some(step.key) {
        return Err(unexpected());
    }
    let p = &state
        .prompt
        .as_ref()
        .filter(|(_, p)| p.id == *id)
        .ok_or_else(unexpected)?
        .1;
    let reason = match result {
        Ok(value) if value.get("sessionId").is_none_or(|id| id == &wire.id) => {
            value["stopReason"].as_str()
        }
        Ok(_) => return Err(unexpected()),
        Err(rpc)
            if matches!(rpc.code, -32000 | -32601 | -32602)
                && p.original.is_some()
                && !view.stopping() =>
        {
            let msg = if rpc.code == -32000 {
                AUTH
            } else {
                "Cursor refused the ACP prompt"
            };
            state.prompt = None;
            return Ok(vec![
                binding(status_event(AgentStatus::Idle)),
                d::Effect::RejectedBeforeAdmission(step, error(Kind::Rejected, msg)),
            ]);
        }
        Err(_) => None,
    };
    let cancelled = reason == Some("cancelled");
    let stop_written = view.active(d::Slot::Interrupt).any(|a| view.committed(a));
    if (cancelled && p.original.is_some())
        || (!cancelled && stop_written)
        || !matches!(
            reason,
            Some("cancelled" | "end_turn" | "max_tokens" | "max_turn_requests" | "refusal")
        )
        || p.detached
        || (cancelled && p.unresolved_tools())
        || (!cancelled
            && state
                .decisions
                .iter()
                .any(|d| !d.answer.is_some_and(|(a, _)| view.committed(a))))
    {
        return Err(uncertain("Cursor did not confirm prompt, cancellation or tool settlement; input was not replayed"));
    }
    let reason = reason.ok_or_else(unexpected)?;
    if p.unresolved_tools() {
        state.prompt.as_mut().unwrap().1.pending_end = Some(reason.into());
        return Ok(vec![]);
    }
    finish_prompt(state, wire, view, step, reason, *seal)
}

fn finish_prompt(
    state: &mut TurnState,
    wire: &Wire,
    view: &d::View<'_, Cursor>,
    step: d::Step,
    reason: &str,
    seal: Option<[u8; 32]>,
) -> d::Result<d::Effects> {
    let key = step.key;
    let cancelled = reason == "cancelled";
    // A diagnostic alone is not admission. The matched terminal reply with
    // closed tools proves a run, whose failed turn stays on this binding.
    let mut out = vec![d::Effect::Prove(step)];
    state.project_stop_withdrawal(&mut out);
    let dependencies = view
        .active(d::Slot::Interrupt)
        .filter(|a| view.committed(*a))
        .filter_map(|a| view.step(a))
        .collect();
    out.push(d::Effect::Candidate(key, Settlement::Run, dependencies));
    if let Some(d) = state.decisions.front() {
        out.push(projection(key, AgentEvent::Interaction(withdrawn(&d.key))));
    }
    for d in state.decisions.drain(..) {
        out.push(d::Effect::Close(d.key));
    }
    state.admit(key, &wire.id, &mut out);
    let (_, mut p) = state.prompt.take().unwrap();
    let mut facts = vec![];
    p.close_segment(&mut facts);
    let failure = p.diagnostic.filter(|_| !cancelled);
    facts.push(TimelineFact::TurnEnd {
        reason: if failure.is_some() {
            Some("error".into())
        } else {
            Some(reason.into())
        },
        error_message: failure.map(str::to_owned),
        error_code: None,
    });
    facts.push(TimelineFact::RunFinished);
    out.extend(
        facts
            .into_iter()
            .map(|f| projection(key, timeline_event(f))),
    );
    if let Some(seal) = seal
        .filter(|_| reason == "end_turn" && !p.stopping && failure.is_none() && p.tools.is_empty())
    {
        out.push(d::Effect::Project(
            key,
            Fact::evidence(RuntimeEventKind::NativeContextSeal(seal)),
        ));
    }
    out.push(projection(
        key,
        AgentEvent::Interaction(InteractionEvent::PromptSettlement {
            request_id: p.id.to_string(),
            session_id: wire.id.clone(),
            confirmed: true,
        }),
    ));
    out.push(d::Effect::Terminal(
        key,
        evidence(status_event(AgentStatus::Idle)),
    ));
    Ok(out)
}

fn stop_reply(_: &State, view: &d::View<'_, Cursor>, frame: &Observed) -> d::Result<d::Effects> {
    let (
        d::Cause::Response(step),
        Frame::Reply {
            result: Ok(value), ..
        },
    ) = (view.cause, &frame.frame)
    else {
        return Ok(vec![]);
    };
    if view.foreground() != Some(step.key) || value["stopReason"] != "cancelled" {
        return Ok(vec![]);
    }
    Ok(view
        .active(d::Slot::Interrupt)
        .filter(|a| view.committed(*a))
        .filter_map(|a| view.step(a))
        .flat_map(|s| {
            [
                d::Effect::Prove(s),
                d::Effect::Terminal(
                    s.key,
                    Fact::evidence(RuntimeEventKind::NativeControlFinished),
                ),
            ]
        })
        .collect())
}

fn configuration(
    domain: Domain<'_>,
    view: &d::View<'_, Cursor>,
    frame: Option<&Observed>,
) -> d::Result<d::Effects> {
    let (route, wire) = domain.route()?;
    let Some(Frame::Notification { params, .. }) = frame.map(|f| &f.frame) else {
        return Err(unexpected());
    };
    let Some(update) = acp::owned_update::<acp::TolerantUpdates>(params, &wire.id)? else {
        return Ok(vec![]);
    };
    let next = Catalog::parse(update).ok_or_else(unexpected)?;
    if let Some(selection) = route.selection.as_ref().filter(|s| view.committed(s.owner)) {
        if next.selection() == route.catalog.selection()
            || (next.current == selection.target.model
                && (selection.model_step || next.current_effort() == Some(&selection.wanted)))
        {
            // Only the reply to the owned setter can update the confirmed route.
            return Ok(vec![]);
        }
    }
    if next.selection() != route.catalog.selection() {
        return Err(unexpected());
    }
    route.catalog = next;
    Ok(vec![binding(route.event())])
}

fn update(
    domain: Domain<'_>,
    view: &d::View<'_, Cursor>,
    frame: Option<&Observed>,
) -> d::Result<d::Effects> {
    let (state, wire) = domain.turn()?;
    let Some(Frame::Notification { params, .. }) = frame.map(|f| &f.frame) else {
        return Err(unexpected());
    };
    let Some(update) = acp::owned_update::<acp::TolerantUpdates>(params, &wire.id)? else {
        return Ok(vec![]);
    };
    let kind = update["sessionUpdate"].as_str().unwrap_or("");
    if state.restoring && state.active(view).is_none() && !reuse::control(kind) {
        return Err(uncertain(
            "Cursor emitted unexpected activity before resumed input",
        ));
    }
    if !matches!(
        kind,
        "agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update"
    ) {
        return Ok(vec![]);
    }
    let Some(key) = state.active(view) else {
        return Ok(vec![]);
    };
    let mut out = vec![];
    state.project_stop_withdrawal(&mut out);
    let mut facts = vec![];
    let prompt = &mut state.prompt.as_mut().unwrap().1;
    if prompt.pending_end.is_some() && !matches!(kind, "tool_call" | "tool_call_update") {
        return Ok(out);
    }
    if matches!(kind, "agent_message_chunk" | "agent_thought_chunk") {
        let thinking = kind == "agent_thought_chunk";
        let Some(body) = acp::text(&update["content"]).filter(|s| !s.is_empty()) else {
            return Ok(out);
        };
        if thinking && view.stopping() {
            return Ok(out);
        }
        if let Some(failure) = in_band_failure(body).filter(|_| !thinking) {
            let p = &mut state.prompt.as_mut().unwrap().1;
            p.close_segment(&mut facts);
            p.diagnostic.get_or_insert(failure);
            withdraw_matching(state, view, &mut out, |_| true, true)?;
        } else if state.prompt.as_ref().unwrap().1.diagnostic.is_none() {
            state.admit(key, &wire.id, &mut out);
            state
                .prompt
                .as_mut()
                .unwrap()
                .1
                .push_chunk(&mut facts, body, thinking)?;
        }
    } else {
        let id = tools::call_id(&update["toolCallId"]).ok_or_else(unexpected)?;
        if prompt.closed(id) || (prompt.pending_end.is_some() && !prompt.tools.contains_key(id)) {
            return Ok(out);
        }
        if update["rawOutput"]["isBackground"] == true || update["status"] == "disconnected" {
            prompt.detached = true;
            withdraw_matching(state, view, &mut out, |_| true, true)?;
            out.push(projection(
                key,
                AgentEvent::Interaction(InteractionEvent::Error {
                    code: "detached_tool".into(),
                    message: "Cursor reported detached tool work; settlement cannot be confirmed"
                        .into(),
                }),
            ));
            return Ok(out);
        }
        let evidence = &mut prompt.evidence;
        if !evidence.contains_key(id) && evidence.len() >= TOOL_LIMIT {
            return Err(unexpected());
        }
        let seen = evidence.entry(id.into()).or_default();
        let consistent = tools::observe(seen, update);
        if seen.consent
            || matches!(
                update["status"].as_str(),
                Some("completed" | "failed" | "cancelled")
            )
        {
            withdraw_matching(state, view, &mut out, |p| p.review.tool_id == id, true)?;
        } else if !consistent && !view.stopping() {
            restrict_review(state, view, id, &mut out)?;
        }
        // Tool observations after a diagnostic cannot prove input delivery.
        if state.prompt.as_ref().unwrap().1.diagnostic.is_none() {
            state.admit(key, &wire.id, &mut out);
        }
        state
            .prompt
            .as_mut()
            .unwrap()
            .1
            .push_tool(&mut facts, update)?;
    }
    out.extend(
        facts
            .into_iter()
            .map(|f| projection(key, timeline_event(f))),
    );
    let p = &state.prompt.as_ref().unwrap().1;
    if !view.stopping() && !p.detached && !p.unresolved_tools() && state.decisions.is_empty() {
        if let Some(reason) = p.pending_end.clone() {
            out.extend(finish_prompt(
                state,
                wire,
                view,
                view.step(key).ok_or_else(unexpected)?,
                &reason,
                None,
            )?);
        }
    }
    Ok(out)
}

fn review_event(p: &Pending) -> InteractionEvent {
    p.review.event()
}
fn withdrawn(key: &DecisionKey) -> InteractionEvent {
    InteractionEvent::ApprovalWithdrawn {
        key: ApprovalKey {
            binding: key.owner.binding,
            request_id: key.request.clone(),
        },
    }
}
fn decision_key(state: &mut TurnState, owner: Attempt) -> d::Result<DecisionKey> {
    state.sequence = state.sequence.checked_add(1).ok_or_else(unexpected)?;
    Ok(DecisionKey {
        owner,
        kind: DecisionKind::Tool,
        request: format!("cursor-{}", state.sequence),
    })
}
fn restrict_review(
    state: &mut TurnState,
    view: &d::View<'_, Cursor>,
    id: &str,
    out: &mut d::Effects,
) -> d::Result<()> {
    let Some(index) = state.decisions.iter().position(|p| {
        p.review.tool_id == id
            && p.review.full_only.is_none()
            && !p.answer.is_some_and(|(a, _)| view.committed(a))
    }) else {
        return Ok(());
    };
    let owner = state.decisions[index].key.owner;
    let key = decision_key(state, owner)?;
    let p = &mut state.decisions[index];
    let old = std::mem::replace(&mut p.key, key.clone());
    p.answer = None;
    p.review.restrict_to_full(ApprovalKey {
        binding: owner.binding,
        request_id: key.request.clone(),
    });
    out.extend([d::Effect::Close(old.clone()), d::Effect::Open(key)]);
    if index == 0 {
        out.extend([
            projection(owner, AgentEvent::Interaction(withdrawn(&old))),
            projection(owner, AgentEvent::Interaction(review_event(p))),
        ]);
    }
    Ok(())
}

fn reverse(
    domain: Domain<'_>,
    view: &d::View<'_, Cursor>,
    frame: Option<&Observed>,
) -> d::Result<d::Effects> {
    let (state, wire) = domain.turn()?;
    let Some(Frame::Call { id, method, params }) = frame.map(|f| &f.frame) else {
        return Err(unexpected());
    };
    if state.decisions.iter().any(|d| &d.native_id == id)
        || state.refusals.values().any(|(_, reply)| &reply["id"] == id)
        || state.seen.contains(id)
    {
        return Ok(vec![]);
    }
    let mut out = vec![];
    if state.active(view).is_some() {
        state.project_stop_withdrawal(&mut out);
    }
    if method != "session/request_permission" {
        state.negative(refuse(id.clone(), method, Value::Null), &mut out)?;
        return Ok(out);
    }
    if state.seen.len() >= 4096 {
        state.negative(tools::permission(id.clone(), None), &mut out)?;
        return Ok(out);
    }
    state.seen.insert(id.clone());
    let key = state.active(view).filter(|_| {
        !view.stopping()
            && params["sessionId"].as_str() == Some(&wire.id)
            && state.prompt.as_ref().is_some_and(|(_, p)| {
                p.diagnostic.is_none() && !p.detached && p.pending_end.is_none()
            })
    });
    let Some(owner) = key else {
        state.negative(tools::permission(id.clone(), None), &mut out)?;
        return Ok(out);
    };
    let tool = &params["toolCall"];
    let key = decision_key(state, owner)?;
    let p = &mut state.prompt.as_mut().unwrap().1;
    let review = (|| {
        let tool_id = tools::call_id(&tool["toolCallId"]).ok_or("invalid Cursor tool identity")?;
        if state.decisions.len() >= 32
            || state.decisions.iter().any(|d| d.review.tool_id == tool_id)
            || !p.evidence.contains_key(tool_id) && p.evidence.len() >= TOOL_LIMIT
        {
            return Err("the Cursor tool is already pending or its ledger is full");
        }
        if p.closed(tool_id) {
            return Err("the Cursor tool already ended");
        }
        let evidence = p.evidence.entry(tool_id.into()).or_default();
        let consistent = tools::observe(evidence, tool);
        if evidence.consent {
            return Err("unsupported Cursor interaction");
        }
        let mut review = tools::review(
            ApprovalKey {
                binding: owner.binding,
                request_id: key.request.clone(),
            },
            params,
            !consistent,
        )?;
        let custom = p
            .tools
            .get(&review.tool_id)
            .is_some_and(|(t, _)| matches!(t.call, ToolCall::Custom { .. }));
        review.supplement(params, custom);
        Ok(review)
    })();
    match review {
        Ok(review) => {
            state.admit(owner, &wire.id, &mut out);
            let pending = Pending {
                native_id: id.clone(),
                key: key.clone(),
                review,
                answer: None,
            };
            out.push(d::Effect::Open(key));
            if state.decisions.is_empty() {
                out.push(projection(
                    owner,
                    AgentEvent::Interaction(review_event(&pending)),
                ));
            }
            state.decisions.push_back(pending);
        }
        Err(reason) => {
            state.negative(tools::permission(id.clone(), None), &mut out)?;
            out.push(projection(
                owner,
                AgentEvent::Interaction(e_agent_adapter::permission::review_declined(reason)),
            ));
        }
    }
    Ok(out)
}

fn withdraw_matching(
    state: &mut TurnState,
    view: &d::View<'_, Cursor>,
    out: &mut d::Effects,
    predicate: impl Fn(&Pending) -> bool,
    refuse: bool,
) -> d::Result<()> {
    let visible = state
        .decisions
        .front()
        .filter(|p| predicate(p))
        .map(|p| p.key.clone());
    while let Some(index) = state.decisions.iter().position(&predicate) {
        let p = state.decisions.remove(index).unwrap();
        let sent = p.answer.is_some_and(|(a, _)| view.committed(a));
        if refuse && !sent {
            state.negative(tools::permission(p.native_id, None), out)?;
        }
        out.push(d::Effect::Close(p.key));
    }
    if let Some(key) = visible {
        out.push(projection(
            key.owner,
            AgentEvent::Interaction(withdrawn(&key)),
        ));
        if !view.stopping() {
            if let Some(next) = state.decisions.front() {
                out.push(projection(
                    key.owner,
                    AgentEvent::Interaction(review_event(next)),
                ));
            }
        }
    }
    Ok(())
}
fn native_withdraw(
    domain: Domain<'_>,
    view: &d::View<'_, Cursor>,
    frame: Option<&Observed>,
) -> d::Result<d::Effects> {
    let Some(Frame::Notification { params, .. }) = frame.map(|f| &f.frame) else {
        return Err(unexpected());
    };
    let (state, _) = domain.turn()?;
    let mut out = vec![];
    if state.active(view).is_some() {
        state.project_stop_withdrawal(&mut out);
    }
    if let Some(id) = params.get("id") {
        withdraw_matching(state, view, &mut out, |p| &p.native_id == id, true)?;
    }
    Ok(out)
}
fn decide(
    _: d::Context<Cursor>,
    lease: d::OpLease<Cursor, d::ToolDecision>,
    decision: d::ToolDecision,
) -> d::Workflow {
    Box::pin(async move {
        let key = match lease.decision() {
            Ok(k) => k,
            Err(e) => return lease.fail(e),
        };
        let result = lease
            .transition(|domain| {
                let (decisions, _) = domain.answer()?;
                let p = decisions
                    .front_mut()
                    .filter(|p| {
                        p.key == key
                            && decision.0.binding == key.owner.binding
                            && decision.0.request_id == key.request
                    })
                    .ok_or_else(stale)?;
                let choice = match decision.1 {
                    ApprovalDecision::Approve => Some(p.review.allow.as_str()),
                    ApprovalDecision::Deny if p.review.full_only.is_some() => None,
                    ApprovalDecision::Deny => p.review.deny.as_deref(),
                };
                let bytes = encode(&tools::permission(p.native_id.clone(), choice))?;
                p.answer = Some((lease.key(), decision.1));
                Ok(bytes)
            })
            .and_then(|r| r);
        match result {
            Ok(bytes) => lease.reply_once(bytes, Instant::now() + CONTROL).await,
            Err(e) => lease.fail(e),
        }
    })
}
