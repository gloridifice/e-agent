use super::*;
use e_agent_adapter::{dispatch as d, jsonl};
use e_agent_kernel::turn::Settlement;
use e_runtime::operation::{Attempt, DecisionKey, DecisionKind, Fact, Refusal, Scope, Target};
use std::{cell::Cell, collections::VecDeque, sync::OnceLock};

pub(crate) struct State {
    id: String,
    cwd: PathBuf,
    trust: Option<crate::TrustProof>,
    catalog: Catalog,
    metadata: Option<ModelProvider>,
    selection: Option<Selection>,
    route_reply: Option<Result<(), RuntimeError>>,
    next_id: u64,
    guidance: Vec<String>,
    prompt: Option<(Attempt, Prompt)>,
    writing_prompt: Cell<Option<Attempt>>,
    decisions: VecDeque<Pending>,
    seen: std::collections::HashSet<Value>,
    sequence: u64,
    refusals: HashMap<u64, Value>,
    refusal_sequence: u64,
}

struct Selection {
    owner: Attempt,
    option: String,
    wanted: String,
    target: ModelSelection,
    model_step: bool,
}

struct Pending {
    key: DecisionKey,
    native_id: Value,
    review: tools::Review,
    answer: Option<Attempt>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Select {
    Update,
    Reverse,
    Withdraw,
}

pub(crate) struct Cursor;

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
    type Domain<'a> = &'a mut State;
    fn domain(state: &mut State, _: d::Slot) -> Self::Domain<'_> {
        state
    }
    type Selector = Select;
    type Rpc = (String, u64);
    type Message = Frame;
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
                && state.decisions.front().is_some_and(|p| &p.key == key))
        {
            return Err(Refusal::Failed(stale()));
        }
        Ok(())
    }
    fn permitted(state: &State, key: Attempt, slot: d::Slot, _: u64) -> bool {
        match slot {
            d::Slot::Prompt => state.prompt.as_ref().is_some_and(|(owner, _)| {
                if *owner != key {
                    return false;
                }
                // Under the writer lock, with no scoped grant remaining to check.
                state.writing_prompt.set(Some(key));
                true
            }),
            d::Slot::Interrupt => state
                .prompt
                .as_ref()
                .is_some_and(|(owner, p)| owner.run == key.run && p.clock.stopping()),
            d::Slot::ModelSet => state.selection.as_ref().is_some_and(|s| {
                s.owner == key
                    && if s.model_step {
                        s.option == state.catalog.option && state.catalog.contains(&s.wanted)
                    } else {
                        state.catalog.current == s.target.model
                            && state
                                .catalog
                                .effort
                                .as_ref()
                                .is_some_and(|e| s.option == e.option && e.contains(&s.wanted))
                    }
            }),
            d::Slot::ToolDecision => state.decisions.front().is_some_and(|p| {
                p.answer == Some(key)
                    && state.prompt.as_ref().is_some_and(|(owner, turn)| {
                        *owner == p.key.owner
                            && !turn.clock.stopping()
                            && turn.diagnostic.is_none()
                            && !turn.closed(&p.review.tool_id)
                    })
            }),
            _ => false,
        }
    }
    fn take_refusal(state: &mut State, token: u64) -> d::Result<Option<Vec<u8>>> {
        state
            .refusals
            .remove(&token)
            .map(|msg| encode(&msg))
            .transpose()
    }
    fn reply_written(state: &mut State, key: &DecisionKey) -> d::Result<Vec<InteractionEvent>> {
        // A tool result can reach the reader before the writer's flush callback.
        let Some(front) = state.decisions.front().filter(|p| &p.key == key) else {
            return Ok(vec![]);
        };
        let mut events = vec![withdrawn(&front.key)];
        state.decisions.pop_front();
        events.extend(state.decisions.front().map(review_event));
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
            register: |h| h.response(route_reply),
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

pub(super) async fn drive(
    session: Session,
    transport: Transport,
    profile: Profile,
    launch: LaunchRequest,
    endpoint: e_runtime::DispatchEndpoint,
    table: Arc<d::Features<Cursor>>,
    proof: Option<crate::TrustProof>,
) -> d::Result<()> {
    let e_agent_acp::LiveTransport {
        stdin,
        mut stdout,
        next_id,
        cleanup,
    } = transport.into_live();
    let id = session.id.clone();
    let state = State {
        id: session.id,
        cwd: launch.cwd,
        trust: proof,
        catalog: session.catalog,
        metadata: session.metadata,
        selection: None,
        route_reply: None,
        next_id,
        guidance: launch.system_guidance,
        prompt: None,
        writing_prompt: Cell::new(None),
        decisions: VecDeque::new(),
        seen: Default::default(),
        sequence: 0,
        refusals: HashMap::new(),
        refusal_sequence: 0,
    };
    d::Driver::new(BACKEND, endpoint, table, state)
        .run(
            stdin,
            move |tx| async move {
                while let Some(frame) = stdout.recv().await {
                    let frame = frame?;
                    let incoming = match &frame {
                        Frame::Reply { id: n, .. } => {
                            d::Incoming::Response((id.clone(), *n), frame)
                        }
                        Frame::Call { .. } => d::Incoming::Reverse(vec![Select::Reverse], frame),
                        Frame::Notification { method, .. } if method == acp::UPDATE => {
                            d::Incoming::Notification(vec![Select::Update], frame)
                        }
                        Frame::Notification { method, .. } if method == "$/cancelRequest" => {
                            d::Incoming::Notification(vec![Select::Withdraw], frame)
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
            |_| CONTROL,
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

impl State {
    fn request(&mut self, method: &str, params: Value) -> d::Result<d::Frame<Cursor>> {
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or_else(unexpected)?;
        Ok(d::Frame {
            bytes: encode(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?,
            rpc: Some((self.id.clone(), id)),
            deadline: Instant::now() + CONTROL,
        })
    }
    fn refuse(&mut self, response: Value) -> d::Result<(u64, Instant)> {
        if self.refusals.len() >= 64 {
            return Err(unexpected());
        }
        self.refusal_sequence = self
            .refusal_sequence
            .checked_add(1)
            .ok_or_else(unexpected)?;
        self.refusals.insert(self.refusal_sequence, response);
        Ok((self.refusal_sequence, Instant::now() + CONTROL))
    }
    fn negative(&mut self, response: Value, out: &mut d::Effects) -> d::Result<()> {
        let (token, deadline) = self.refuse(response)?;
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
    fn admit(&mut self, key: Attempt, out: &mut d::Effects) {
        let p = &mut self.prompt.as_mut().expect("owned turn").1;
        let Some(text) = p.original.take() else {
            return;
        };
        self.guidance.clear();
        out.extend([
            d::Effect::Admit(key),
            projection(
                key,
                AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                    request_id: p.id.to_string(),
                    session_id: self.id.clone(),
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
    fn catalog(&self) -> AgentEvent {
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
        let trust = match ctx.read(|s| s.trust.clone().map(|proof| (proof, s.cwd.clone()))) {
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
            .transition(|s| {
                let wire = acp_prompt_with_instructions(text, &s.guidance, false).0;
                let id = s.next_id;
                let frame = s.request(
                    "session/prompt",
                    json!({"sessionId":s.id,"prompt":[acp::text_block(wire)]}),
                )?;
                s.prompt = Some((key, Prompt::new(id, key.operation, text.into())));
                s.writing_prompt.set(None);
                Ok((frame, s.id.clone(), id))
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
        let run = lease.key().run;
        if let Err(e) = lease
            .wait_for(|s| s.writing_prompt.get().filter(|a| a.run == run))
            .await
        {
            return lease.fail(e);
        }
        let frame = lease
            .transition(|s| {
                let (_, turn) = s
                    .prompt
                    .as_mut()
                    .filter(|(owner, _)| owner.run == run)
                    .ok_or_else(unexpected)?;
                if !turn.clock.request_stop(BACKEND, Instant::now().into_std()) {
                    return Err(unexpected());
                }
                encode(
                    &json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":s.id}}),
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
            .transition(|s| {
                let mut pending = Vec::new();
                while let Some(d) = s.decisions.pop_front() {
                    pending.push((d.key, s.refuse(tools::permission(d.native_id, None))?));
                }
                Ok::<_, RuntimeError>(pending)
            })
            .and_then(|r| r);
        let pending = match pending {
            Ok(items) => items,
            Err(e) => return lease.fail(e),
        };
        if let Some((first, _)) = pending.first() {
            if let Err(e) = lease.project(evidence(AgentEvent::Interaction(withdrawn(first)))) {
                return lease.fail(e);
            }
        }
        for (_, (token, deadline)) in pending {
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
        match ctx.read(State::catalog) {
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
        let base = match ctx.read(|s| (s.catalog.selection(), s.catalog.contains(&target.model))) {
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
            let next = lease.transition(|s| {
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
                let frame = s.request("session/set_config_option", json!({"sessionId":s.id,"configId":opt,"value":wanted}))?;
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
                    deadline: Instant::now() + CONTROL,
                }) {
                    return lease.fail(e);
                }
                registered = true;
            }
            if let Err(e) = lease.exchange(frame).await {
                return lease.fail(e);
            }
            match lease
                .transition(|s| s.route_reply.take().ok_or_else(unexpected).and_then(|r| r))
                .and_then(|r| r)
            {
                Ok(()) => {}
                Err(e) => return lease.fail(e),
            }
        }
        match ctx.read(|s| (s.catalog(), s.catalog.selection())) {
            Ok((event, confirmed)) => match lease.project(evidence(event)) {
                Ok(()) => lease.finish(Fact::RouteConfirmed(confirmed)),
                Err(e) => lease.fail(e),
            },
            Err(e) => lease.fail(e),
        }
    })
}

fn route_reply(
    state: &mut State,
    view: &d::View<'_, Cursor>,
    frame: Option<&Frame>,
) -> d::Result<d::Effects> {
    let (d::Cause::Response(step), Some(Frame::Reply { result, .. })) = (view.cause, frame) else {
        return Err(unexpected());
    };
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
    state: &mut State,
    view: &d::View<'_, Cursor>,
    frame: Option<&Frame>,
) -> d::Result<d::Effects> {
    let (d::Cause::Response(step), Some(Frame::Reply { id, result })) = (view.cause, frame) else {
        return Err(unexpected());
    };
    let key = state
        .active(view)
        .filter(|k| *k == step.key)
        .ok_or_else(unexpected)?;
    let p = &state
        .prompt
        .as_ref()
        .filter(|(_, p)| p.id == *id)
        .ok_or_else(unexpected)?
        .1;
    let reason = match result {
        Ok(value) => value["stopReason"].as_str(),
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
    if (cancelled && p.original.is_some())
        || (!cancelled && view.stopping())
        || !matches!(
            reason,
            Some("cancelled" | "end_turn" | "max_tokens" | "max_turn_requests" | "refusal")
        )
        || p.tools
            .values()
            .any(|(tool, _)| matches!(tool.state, ActivityState::Running | ActivityState::Waiting))
        || (!cancelled
            && state
                .decisions
                .iter()
                .any(|d| !d.answer.is_some_and(|a| view.committed(a))))
    {
        return Err(uncertain("Cursor did not confirm prompt, cancellation or tool settlement; input was not replayed"));
    }
    if p.original.is_some() && p.diagnostic.is_some() {
        let msg = p.diagnostic.unwrap();
        state.prompt = None;
        return Ok(vec![
            binding(status_event(AgentStatus::Idle)),
            d::Effect::RejectedBeforeAdmission(step, error(Kind::Rejected, msg)),
        ]);
    }
    let mut out = vec![d::Effect::Prove(step)];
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
    state.admit(key, &mut out);
    let (_, mut p) = state.prompt.take().unwrap();
    let mut facts = vec![];
    p.close_segment(&mut facts);
    let failure = p.diagnostic.filter(|_| !cancelled);
    facts.push(TimelineFact::TurnEnd {
        reason: if failure.is_some() {
            Some("error".into())
        } else {
            reason.map(str::to_owned)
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
    out.push(projection(
        key,
        AgentEvent::Interaction(InteractionEvent::PromptSettlement {
            request_id: id.to_string(),
            session_id: state.id.clone(),
            confirmed: true,
        }),
    ));
    out.push(d::Effect::Terminal(
        key,
        evidence(status_event(AgentStatus::Idle)),
    ));
    Ok(out)
}

fn stop_reply(_: &State, view: &d::View<'_, Cursor>, frame: &Frame) -> d::Result<d::Effects> {
    let (
        d::Cause::Response(step),
        Frame::Reply {
            result: Ok(value), ..
        },
    ) = (view.cause, frame)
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

fn update(
    state: &mut State,
    view: &d::View<'_, Cursor>,
    frame: Option<&Frame>,
) -> d::Result<d::Effects> {
    let Some(Frame::Notification { params, .. }) = frame else {
        return Err(unexpected());
    };
    let Some(update) = acp::owned_update::<acp::TolerantUpdates>(params, &state.id)? else {
        return Ok(vec![]);
    };
    let kind = update["sessionUpdate"].as_str().unwrap_or("");
    if kind == "config_option_update" {
        let next = Catalog::parse(update).ok_or_else(unexpected)?;
        if let Some(selection) = state.selection.as_ref().filter(|s| view.committed(s.owner)) {
            if next.selection() == state.catalog.selection()
                || (next.current == selection.target.model
                    && (selection.model_step || next.current_effort() == Some(&selection.wanted)))
            {
                // Only the reply to the owned setter can update the confirmed route.
                return Ok(vec![]);
            }
        }
        if next.selection() != state.catalog.selection() {
            return Err(unexpected());
        }
        state.catalog = next;
        return Ok(vec![binding(state.catalog())]);
    }
    if !matches!(
        kind,
        "agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update"
    ) {
        return Ok(vec![]);
    }
    let key = state.active(view).ok_or_else(unexpected)?;
    let mut out = vec![];
    let mut facts = vec![];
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
            p.clock
                .expedite_settlement(BACKEND, Instant::now().into_std());
            out.push(d::Effect::RetryDeadline(
                view.step(key).ok_or_else(unexpected)?,
                p.clock.deadline().map(Into::into),
            ));
            withdraw_matching(state, view, &mut out, |_| true, true)?;
        } else if state.prompt.as_ref().unwrap().1.diagnostic.is_none() {
            state.admit(key, &mut out);
            state
                .prompt
                .as_mut()
                .unwrap()
                .1
                .push_chunk(&mut facts, body, thinking)?;
        }
    } else {
        let id = tools::call_id(&update["toolCallId"]).ok_or_else(unexpected)?;
        let evidence = &mut state.prompt.as_mut().unwrap().1.evidence;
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
            state.admit(key, &mut out);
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
    Ok(out)
}

fn review_event(p: &Pending) -> InteractionEvent {
    let review = &p.review;
    InteractionEvent::Approval {
        id: p.key.request.clone(),
        capability: review.capability.clone(),
        label: review.label.into(),
        reason: "Cursor requests one-time permission".into(),
        review: Some(review.fields.clone()),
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
fn decision_key(state: &mut State, owner: Attempt) -> d::Result<DecisionKey> {
    state.sequence = state.sequence.checked_add(1).ok_or_else(unexpected)?;
    Ok(DecisionKey {
        owner,
        kind: DecisionKind::Tool,
        request: format!("cursor-{}", state.sequence),
    })
}
fn restrict_review(
    state: &mut State,
    view: &d::View<'_, Cursor>,
    id: &str,
    out: &mut d::Effects,
) -> d::Result<()> {
    let Some(index) = state.decisions.iter().position(|p| {
        p.review.tool_id == id
            && p.review.full_only.is_none()
            && !p.answer.is_some_and(|a| view.committed(a))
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
    state: &mut State,
    view: &d::View<'_, Cursor>,
    frame: Option<&Frame>,
) -> d::Result<d::Effects> {
    let Some(Frame::Call { id, method, params }) = frame else {
        return Err(unexpected());
    };
    if state.decisions.iter().any(|d| &d.native_id == id) {
        return Err(unexpected());
    }
    let mut out = vec![];
    if method != "session/request_permission" {
        state.negative(refuse(id.clone(), method, Value::Null), &mut out)?;
        return Ok(out);
    }
    if state.seen.len() >= 4096 || !state.seen.insert(id.clone()) {
        return Err(unexpected());
    }
    let key = state.active(view).filter(|_| {
        !view.stopping()
            && params["sessionId"].as_str() == Some(&state.id)
            && state
                .prompt
                .as_ref()
                .is_some_and(|(_, p)| p.diagnostic.is_none())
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
        if review.full_only.is_none() {
            use e_agent_acp::permission::{AcpCall, Handler};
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
        Ok(review)
    })();
    match review {
        Ok(review) => {
            state.admit(owner, &mut out);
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
    state: &mut State,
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
        let sent = p.answer.is_some_and(|a| view.committed(a));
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
    state: &mut State,
    view: &d::View<'_, Cursor>,
    frame: Option<&Frame>,
) -> d::Result<d::Effects> {
    let Some(Frame::Notification { params, .. }) = frame else {
        return Err(unexpected());
    };
    let mut out = vec![];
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
            .transition(|s| {
                let p = s
                    .decisions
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
                p.answer = Some(lease.key());
                Ok(bytes)
            })
            .and_then(|r| r);
        match result {
            Ok(bytes) => lease.reply_once(bytes, Instant::now() + CONTROL).await,
            Err(e) => lease.fail(e),
        }
    })
}
