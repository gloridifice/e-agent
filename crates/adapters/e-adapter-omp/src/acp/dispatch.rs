use std::{
    collections::HashSet,
    sync::{Arc, OnceLock},
};

use e_agent_adapter::dispatch as sdk;
use e_agent_kernel::turn::Settlement;
use e_runtime::{
    operation::{Attempt, DecisionKey, DecisionKind, Fact, HoldReason, Refusal, Scope, Target},
    DispatchEndpoint, ParentContinuity,
};
use sdk::{
    Cause, Effect, Effects,
    Feature::{Supported, Unsupported},
    FeatureSlots, Incoming, McpSlots, Protocol, Slot,
};

use super::*;

struct Omp;
type Lease<Q> = sdk::OpLease<Omp, Q>;
type Context = sdk::Context<Omp>;
type Hooks = sdk::Hooks<Omp>;
type View<'a> = sdk::View<'a, Omp>;
type Out = sdk::Frame<Omp>;
const WRITE_LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Eq, Hash, PartialEq)]
struct Rpc(Arc<str>, u64);

struct State {
    session: Arc<str>,
    cwd: PathBuf,
    next_id: u64,
    catalog: Option<Catalog>,
    setter: Option<Setter>,
    instructions: Vec<String>,
    instructed: bool,
    continuity: Option<Arc<continuation::Live>>,
    foreground: Option<Foreground>,
    reverse: Reverse,
}

struct Foreground {
    key: Attempt,
    prompt: Prompt,
    dispatched: bool,
    guidance: bool,
    stop: Option<Attempt>,
    stop_refusals: Vec<u64>,
    pending_end: Option<String>,
}

struct Setter {
    owner: Attempt,
    expected: Setting,
    notice: Option<ModelSelection>,
}

enum Setting {
    Model(ModelSelection),
    Effort(ModelSelection),
}

impl Setting {
    fn confirms(&self, actual: &ModelSelection) -> bool {
        let (target, check_effort) = match self {
            Self::Model(target) => (target, false),
            Self::Effort(target) => (target, true),
        };
        actual.provider == target.provider
            && actual.model == target.model
            && (!check_effort || actual.reasoning_effort == target.reasoning_effort)
    }
}

#[derive(Default)]
struct Reverse {
    seen: HashSet<Value>,
    next: u64,
    refusals: HashMap<u64, Negative>,
    prepared: HashMap<DecisionKey, Answer>,
}

struct Negative {
    id: Value,
    decision: Option<String>,
    method_error: bool,
    repeated: bool,
}

struct Answer {
    owner: Attempt,
    declined: bool,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Selector {
    Session,
    Reverse,
}

enum Message {
    Reply(
        Result<Value, e_agent_acp::RpcError>,
        Option<continuation::Verified>,
    ),
    Update(Value),
    Withdraw(Value),
    Reverse(Value, String, Value),
}

// Startup and live reducers deliberately share the same parsing and native review rules.
impl Protocol for Omp {
    type State = State;
    type Domain<'a> = Domain<'a>;
    type Selector = Selector;
    type Rpc = Rpc;
    type Message = Message;
    type Baseline = ();
    const MAX_FRAME: usize = e_agent_acp::MAX_OUTBOUND_FRAME;
    const MAX_RECEIPT: usize = 8 * 1024 * 1024;
    const REQUIRE_SETTLED_GROUP: bool = true;

    fn domain(s: &mut State, slot: Slot) -> Domain<'_> {
        match slot {
            Slot::Prompt | Slot::Interrupt => Domain::Session(s),
            Slot::ToolDecision => Domain::Decision(&mut s.foreground, &mut s.reverse),
            Slot::ModelSet => {
                Domain::Route(&s.session, &mut s.next_id, &mut s.catalog, &mut s.setter)
            }
            _ => Domain::Local,
        }
    }

    fn validate(s: &State, slot: Slot, _: Target, scope: Option<&Scope>) -> Result<(), Refusal> {
        if slot == Slot::Interrupt
            && s.foreground
                .as_ref()
                .is_some_and(|p| p.pending_end.is_some())
        {
            return Err(Refusal::Failed(error(
                RuntimeErrorKind::Rejected,
                "OMP already ended this prompt and is settling its tools",
            )));
        }
        if slot == Slot::ToolDecision
            && !matches!(scope, Some(Scope::Decision(d)) if head(s.foreground.as_ref(), d).is_some())
        {
            return Err(Refusal::Failed(stale_review()));
        }
        Ok(())
    }

    fn permitted(s: &State, key: Attempt, slot: Slot, _: u64) -> bool {
        match slot {
            Slot::Prompt => s.foreground.as_ref().is_some_and(|p| p.key == key),
            Slot::Interrupt => s.foreground.as_ref().is_some_and(|p| p.stop == Some(key)),
            Slot::ModelSet => s.setter.as_ref().is_some_and(|r| r.owner == key),
            Slot::ToolDecision => s.reverse.prepared.iter().any(|(decision, a)| {
                a.owner == key && head(s.foreground.as_ref(), decision).is_some()
            }),
            _ => false,
        }
    }

    fn take_refusal(s: &mut State, token: u64) -> sdk::Result<Option<Vec<u8>>> {
        s.reverse.remove(token).map(Negative::encode).transpose()
    }

    fn prompt_written(domain: Domain<'_>, key: Attempt) -> sdk::Result<Vec<AgentEvent>> {
        let Domain::Session(s) = domain else {
            return Err(unconfirmed());
        };
        let p = s
            .foreground
            .as_mut()
            .filter(|p| p.key == key)
            .ok_or_else(unconfirmed)?;
        Ok(dispatch_events(&s.session, p))
    }
    fn reply_written(
        domain: Domain<'_>,
        decision: &DecisionKey,
    ) -> sdk::Result<Vec<InteractionEvent>> {
        let Domain::Decision(foreground, reverse) = domain else {
            return Err(unconfirmed());
        };
        let a = reverse.prepared.remove(decision).ok_or_else(unconfirmed)?;
        // The grant replaces a late refusal of the original call, not a refusal
        // owed to a repeated call that arrived after the peer saw the grant bytes.
        reverse
            .refusals
            .retain(|_, n| n.repeated || n.decision.as_deref() != Some(&decision.request));
        let Some(p) = foreground.as_mut().filter(|p| p.key == decision.owner) else {
            return Ok(vec![]);
        };
        if head(Some(p), decision).is_none() {
            return Ok(vec![]);
        }
        let review = p.prompt.approvals.pop_front().expect("matched head");
        let mut events = vec![InteractionEvent::ApprovalWithdrawn { key: review.key }];
        if a.declined {
            events.push(e_agent_adapter::permission::review_declined(
                "conflicting OMP tool evidence",
            ));
        }
        events.extend(p.prompt.approvals.front().map(|next| next.event.clone()));
        Ok(events)
    }

    fn bytes(f: &Fact) -> usize {
        2048usize.saturating_add(match f {
            Fact::Evidence(k) => match &**k {
                RuntimeEventKind::Agent(e) => {
                    serde_json::to_vec(e).map_or(usize::MAX, |b| b.len().saturating_mul(8))
                }
                RuntimeEventKind::PromptCancelled {
                    request_id,
                    session_id,
                } => request_id.capacity() + session_id.capacity(),
                RuntimeEventKind::NativeControlFinished => 0,
                RuntimeEventKind::NativeContextSeal(_) => 32,
                _ => usize::MAX,
            },
            Fact::RouteConfirmed(r) => {
                r.provider.capacity()
                    + r.model.capacity()
                    + r.reasoning_effort.as_ref().map_or(0, String::capacity)
            }
            Fact::Refused(Refusal::Failed(e) | Refusal::Uncertain(e)) => e.message.capacity(),
            _ => 0,
        })
    }
}

enum Domain<'a> {
    Session(&'a mut State),
    Decision(&'a mut Option<Foreground>, &'a mut Reverse),
    Route(
        &'a Arc<str>,
        &'a mut u64,
        &'a mut Option<Catalog>,
        &'a mut Option<Setter>,
    ),
    Local,
}

fn make<Q>(
    start: fn(Context, Lease<Q>, Q) -> sdk::Workflow,
    register: fn(&mut Hooks),
) -> sdk::Handler<Omp, Q> {
    sdk::Handler { start, register }
}

fn features() -> sdk::Result<Arc<sdk::Features<Omp>>> {
    static TABLE: OnceLock<sdk::Result<Arc<sdk::Features<Omp>>>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            sdk::Features::try_new(FeatureSlots {
                prompt: make(prompt, |h| {
                    h.response(prompt_reply);
                    h.handle(Selector::Session, notice);
                    h.handle(Selector::Reverse, reverse_call);
                    h.transferable(prompt_transfer);
                    h.on_timeout(|_, _, _| Err(unconfirmed()));
                    h.on_cleanup(|_, _, _| Err(unconfirmed()));
                }),
                interrupt: make(interrupt, |h| {
                    h.transferable(stop_transfer);
                    h.on_timeout(|_, _, _| Err(unconfirmed()));
                    h.on_cleanup(|_, _, _| Err(unconfirmed()));
                    h.observe(prove_stop);
                }),
                steering: Unsupported,
                withdrawal: Unsupported,
                clear_asap: Unsupported,
                model_get: Supported(make(model_get, |_| {})),
                model_set: Supported(make(model_set, |h| h.response(route_reply))),
                ping: Unsupported,
                capture_prompt_state: Unsupported,
                record: Unsupported,
                command: Unsupported,
                compact: Unsupported,
                compaction_route: Unsupported,
                reload: Unsupported,
                decide_approval: Supported(make(decide, |_| {})),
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
                generate_text: Unsupported,
                history: Unsupported,
                export_history: Unsupported,
                prepare_branch: Unsupported,
                attach: Unsupported,
                list_sessions: Unsupported,
                new_input: Unsupported,
                host_tool_response: Unsupported,
            })
            .map(Arc::new)
        })
        .clone()
}

/// Launch a native ACP binding for a batch-aware receiver. The caller owns the
/// live permission broker and must submit the exact scoped one-time decision.
pub fn open_dispatch(
    binding: Binding,
    cwd: PathBuf,
    executable: Option<PathBuf>,
    initial_route: Option<ModelSelection>,
    host_mcp: Option<HostMcpServer>,
    guidance: Option<e_agent_adapter::mcp::Guidance>,
) -> sdk::Result<RuntimeHandle> {
    open_shared_dispatch(
        binding,
        cwd,
        executable,
        initial_route,
        host_mcp,
        guidance,
        None,
    )
}

/// Managed ordinary parent; other OMP invocations cannot acquire a saved context.
pub fn open_shared_dispatch(
    binding: Binding,
    cwd: PathBuf,
    executable: Option<PathBuf>,
    initial_route: Option<ModelSelection>,
    host_mcp: Option<HostMcpServer>,
    guidance: Option<e_agent_adapter::mcp::Guidance>,
    continuity: Option<ParentContinuity>,
) -> sdk::Result<RuntimeHandle> {
    let table = features()?;
    let launch = Launch {
        cwd,
        executable,
        route: initial_route,
        mcp: host_mcp,
        guidance,
        continuity,
    };
    Ok(e_runtime::spawn_dispatch_runtime(binding, move |ep| {
        run(table, launch, ep)
    }))
}

struct Launch {
    cwd: PathBuf,
    executable: Option<PathBuf>,
    route: Option<ModelSelection>,
    mcp: Option<HostMcpServer>,
    guidance: Option<e_agent_adapter::mcp::Guidance>,
    continuity: Option<ParentContinuity>,
}

async fn run(
    features: Arc<sdk::Features<Omp>>,
    launch: Launch,
    ep: DispatchEndpoint,
) -> sdk::Result<()> {
    let Launch {
        cwd,
        executable,
        route,
        mcp,
        guidance,
        continuity,
    } = launch;
    let mut shutdown = ep.shutdown.clone();
    if *shutdown.borrow() {
        return Ok(());
    }
    let instructions = guidance
        .map(|compose| compose(mcp.is_some()))
        .transpose()
        .map_err(err)?
        .unwrap_or_default();
    let mut scope = None;
    let mut resume = None;
    if let Some(ParentContinuity { resume: candidate }) = continuity {
        let stale = || ep.events.send(None, RuntimeEventKind::StaleContinuation);
        if mcp.is_none()
            || route
                .as_ref()
                .is_some_and(|r| !continuation::qualified_route(r))
        {
            if candidate.is_some() {
                return stale().await;
            }
        } else {
            let resolved = locate_executable(executable.clone())
                .ok_or_else(|| install_hint(omp_notice::MISSING))?;
            scope = match continuation::Scope::open(
                cwd.clone(),
                resolved,
                instructions.clone(),
                candidate.clone(),
            )
            .await
            {
                Ok(scope) => scope,
                Err(continuation::Refusal::Stale) if candidate.is_some() => return stale().await,
                Err(_) => return Err(continuation::unverified()),
            };
            if let Some((reference, seal)) = candidate {
                let owner = scope.as_ref().ok_or_else(continuation::unverified)?;
                match owner.preflight(reference.source_id.clone(), seal).await {
                    Ok(prior) => resume = Some((reference, prior)),
                    Err(continuation::Refusal::Stale) => return stale().await,
                    Err(_) => return Err(continuation::unverified()),
                }
            }
        }
    }
    let resumed = resume.is_some();
    let (mut io, _config) = launch_transport(&cwd, executable, scope.as_deref())?;
    let setup = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => Ok(None),
        r = prepare(&mut io, &cwd, route, mcp, scope.clone(), resume, &ep.events) => r.map(Some),
    };
    let (session, catalog, live) = match setup {
        Ok(Some(Some(value))) => value,
        other => {
            io.close().await.map_err(|_| {
                error(
                    RuntimeErrorKind::CleanupUnconfirmed,
                    "OMP startup cleanup unverified",
                )
            })?;
            if matches!(other, Ok(Some(None))) {
                return ep
                    .events
                    .send(None, RuntimeEventKind::StaleContinuation)
                    .await;
            }
            return other.map(|_| ());
        }
    };
    let e_agent_acp::LiveTransport {
        stdin,
        mut stdout,
        next_id,
        exit,
        cleanup,
    } = io.into_live();
    let session: Arc<str> = session.into();
    let state = State {
        session: session.clone(),
        cwd,
        next_id,
        catalog,
        setter: None,
        instructions,
        instructed: resumed,
        continuity: live.clone(),
        foreground: None,
        reverse: Reverse::default(),
    };
    let cleanup_proof = live.clone();
    let cleanup_session = session.clone();
    let result = sdk::Driver::new(BACKEND, ep, features, state)
        .with_exit(exit)
        .run(
            stdin,
            move |tx| async move {
                while let Some(frame) = stdout.recv_for(&session).await {
                    let frame = frame?;
                    if let Some(live) = &live {
                        live.observe(&frame);
                    }
                    let item = match frame {
                        Frame::Gap => e_agent_adapter::jsonl::gap(),
                        Frame::Reply { id, result } => {
                            let proof = match (&live, &result) {
                                (Some(live), Ok(reply)) => live.settle(&session, id, reply).await,
                                _ => None,
                            };
                            Incoming::Response(
                                Rpc(session.clone(), id),
                                Message::Reply(result, proof),
                            )
                        }
                        Frame::Notification { method, params } if method == acp::UPDATE => {
                            let Some(update) =
                                acp::owned_update::<acp::TolerantUpdates>(&params, &session)?
                            else {
                                continue;
                            };
                            Incoming::Notification(
                                vec![Selector::Session],
                                Message::Update(update.clone()),
                            )
                        }
                        Frame::Notification { method, params } if method == "$/cancelRequest" => {
                            Incoming::Notification(
                                vec![Selector::Session],
                                Message::Withdraw(params["id"].clone()),
                            )
                        }
                        Frame::Notification { .. } => continue,
                        Frame::Call { id, method, params } => Incoming::Reverse(
                            vec![Selector::Reverse],
                            Message::Reverse(id, method, params),
                        ),
                    };
                    if tx.send(item).await.is_err() {
                        break;
                    }
                }
                Ok(())
            },
            cleanup,
            |_| CONFIG_LIMIT,
        )
        .await;
    if result.is_ok() {
        if let Some(live) = cleanup_proof {
            live.closed(cleanup_session.to_string()).await;
        }
    }
    drop(scope);
    result
}

fn encode(value: Value) -> sdk::Result<Vec<u8>> {
    e_agent_adapter::jsonl::encode_frame(&value, Omp::MAX_FRAME).map_err(|_| {
        error(
            RuntimeErrorKind::Rejected,
            "OMP ACP frame exceeds its limit",
        )
    })
}

fn request(
    session: &Arc<str>,
    next: &mut u64,
    method: &str,
    params: Value,
    limit: Duration,
) -> sdk::Result<(Out, u64)> {
    let id = *next;
    *next = id.checked_add(1).ok_or_else(unconfirmed)?;
    Ok((
        Out {
            bytes: encode(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?,
            rpc: Some(Rpc(session.clone(), id)),
            deadline: Instant::now() + limit,
        },
        id,
    ))
}

fn unconfirmed() -> RuntimeError {
    route_uncertain("OMP ACP did not confirm the owned operation")
}
fn stale_review() -> RuntimeError {
    error(
        RuntimeErrorKind::Rejected,
        "This OMP permission is no longer pending",
    )
}
fn effect(key: Attempt, kind: RuntimeEventKind) -> Effect {
    Effect::Project(key, Fact::evidence(kind))
}
fn evidence(e: AgentEvent) -> Fact {
    Fact::evidence(RuntimeEventKind::Agent(e))
}
fn interact(key: Attempt, e: InteractionEvent) -> Effect {
    Effect::Project(key, evidence(AgentEvent::Interaction(e)))
}
fn timeline(key: Attempt, fact: TimelineFact) -> Effect {
    Effect::Project(
        key,
        evidence(AgentEvent::Timeline(TimelineEvent::Append(
            TimelineRecord {
                fact,
                sequence: None,
                time_ms: None,
                surface: None,
                source_sequences: Vec::new(),
            },
        ))),
    )
}
fn status_event(status: AgentStatus) -> AgentEvent {
    AgentEvent::Session(SessionEvent::Status(status))
}

fn prompt(_: Context, lease: Lease<sdk::Prompt>, sdk::Prompt(input): sdk::Prompt) -> sdk::Workflow {
    Box::pin(async move {
        let key = lease.key();
        let frame = lease
            .transition(|d| {
                let Domain::Session(s) = d else {
                    return Err(unconfirmed());
                };
                let text = input
                    .plain_text()
                    .filter(|s| !s.trim().is_empty() && s.len() <= MAX_TEXT)
                    .ok_or_else(|| {
                        error(
                            RuntimeErrorKind::Rejected,
                            "OMP ACP requires nonempty bounded plain text",
                        )
                    })?;
                let (native, guidance) =
                    e_runtime::delegation_guidance::acp_prompt_with_instructions(
                        text,
                        &s.instructions,
                        s.instructed,
                    );
                if native.len() > MAX_TEXT {
                    return Err(error(
                        RuntimeErrorKind::Rejected,
                        "OMP ACP input with guidance exceeds the prompt limit",
                    ));
                }
                let (frame, id) = request(
                    &s.session,
                    &mut s.next_id,
                    "session/prompt",
                    json!({"sessionId":&*s.session,"prompt":[acp::text_block(&native)]}),
                    WRITE_LIMIT,
                )?;
                if let Some(live) = &s.continuity {
                    live.begin(id, native, s.catalog.as_ref().map(|c| &c.current));
                }
                s.reverse.prepared.clear();
                s.foreground = Some(Foreground {
                    key,
                    dispatched: false,
                    guidance,
                    stop: None,
                    stop_refusals: vec![],
                    pending_end: None,
                    prompt: Prompt {
                        id,
                        operation: key.operation,
                        text: Some(text.to_owned()),
                        next_message: 0,
                        segment: String::new(),
                        thinking: false,
                        tools: HashMap::new(),
                        settled: Default::default(),
                        approvals: Default::default(),
                        decisions: 0,
                    },
                });
                Ok(frame)
            })
            .and_then(|r| r);
        match frame {
            Ok(f) => lease.stage_prompt(f).await,
            Err(e) => lease.fail(e),
        }
    })
}

fn prompt_transfer(_: Domain<'_>, _: &View<'_>, _: Option<&Message>) -> sdk::Result<Effects> {
    Ok(vec![])
}

fn interrupt(_: Context, mut lease: Lease<sdk::Interrupt>, _: sdk::Interrupt) -> sdk::Workflow {
    Box::pin(async move {
        let key = lease.key();
        let staged = lease.transition(|d| {
            let Domain::Session(s) = d else { return Err(unconfirmed()) };
            let deadline = Instant::now() + WRITE_LIMIT;
            let bytes = encode(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":&*s.session}}))?;
            let mut refusals = Vec::new();
            if let Some(p) = s.foreground.as_mut().filter(|p| p.key.run == key.run && !p.prompt.approvals.is_empty()) {
                // A held native callback already proves the prompt was committed.
                p.stop = Some(key);
                for pending in &p.prompt.approvals {
                    refusals.push(s.reverse.queue(pending.id.clone(), Some(pending.key.request_id.clone()), false)?);
                }
                p.stop_refusals.clone_from(&refusals);
            }
            Ok((bytes, deadline, refusals))
        }).and_then(|r| r);
        let (bytes, deadline, refusals) = match staged {
            Ok(v) => v,
            Err(e) => return lease.fail(e),
        };
        if refusals.is_empty() {
            return lease
                .stage_and_transfer(Out {
                    bytes,
                    rpc: None,
                    deadline,
                })
                .await;
        }
        if let Err(e) = lease.send_one_way(bytes, deadline).await {
            return lease.fail(e);
        }
        for token in refusals {
            if let Err(e) = lease.refuse_reverse(token, deadline).await {
                return lease.fail(e);
            }
        }
        lease.handoff()
    })
}

fn stop_transfer(domain: Domain<'_>, view: &View<'_>, _: Option<&Message>) -> sdk::Result<Effects> {
    let (Domain::Session(s), Cause::Transfer(stop)) = (domain, view.cause) else {
        return Err(unconfirmed());
    };
    let Some(p) = s.foreground.as_mut().filter(|p| {
        Some(p.key) == view.foreground() && p.key.run == stop.run && view.committed(p.key)
    }) else {
        return Ok(vec![]);
    };
    p.stop = Some(stop);
    Ok(vec![])
}

fn dispatched(s: &str, p: &mut Foreground, out: &mut Effects) {
    out.extend(
        dispatch_events(s, p)
            .into_iter()
            .map(|e| Effect::Project(p.key, evidence(e))),
    );
}
fn dispatch_events(s: &str, p: &mut Foreground) -> Vec<AgentEvent> {
    if std::mem::replace(&mut p.dispatched, true) {
        return Vec::new();
    }
    vec![
        AgentEvent::Interaction(InteractionEvent::PromptDispatched {
            record_id: None,
            request_id: p.prompt.id.to_string(),
            session_id: s.into(),
        }),
        status_event(AgentStatus::Running),
    ]
}

fn admit(s: &str, instructed: &mut bool, p: &mut Foreground, out: &mut Effects) {
    dispatched(s, p, out);
    if let Some(text) = p.prompt.text.take() {
        *instructed = p.guidance;
        out.push(Effect::Admit(p.key));
        let kind = Some("user".into());
        out.push(timeline(
            p.key,
            TimelineFact::UserMessage {
                content: vec![ContentBlock::Text(text.clone())],
                text,
                source_kind: kind.clone(),
                source: MessageSource {
                    kind,
                    ..Default::default()
                },
            },
        ));
        out.push(interact(
            p.key,
            InteractionEvent::PromptAdmission {
                request_id: p.prompt.id.to_string(),
                session_id: s.into(),
                expects_run: true,
            },
        ));
        out.push(timeline(p.key, TimelineFact::RunStarted));
    }
}

fn settlement(s: &str, p: &Foreground) -> Fact {
    evidence(AgentEvent::Interaction(
        InteractionEvent::PromptSettlement {
            request_id: p.prompt.id.to_string(),
            session_id: s.into(),
            confirmed: true,
        },
    ))
}
fn turn_end(key: Attempt, reason: &str) -> Effect {
    timeline(
        key,
        TimelineFact::TurnEnd {
            reason: Some(reason.into()),
            error_message: None,
            error_code: None,
        },
    )
}

fn prompt_reply(
    domain: Domain<'_>,
    view: &View<'_>,
    message: Option<&Message>,
) -> sdk::Result<Effects> {
    let (Domain::Session(s), Cause::Response(step), Some(message)) = (domain, view.cause, message)
    else {
        return Err(unconfirmed());
    };
    let (result, proof) = match message {
        Message::Reply(result, proof) => (result.as_ref(), proof),
        _ => return Err(unconfirmed()),
    };
    let p = s
        .foreground
        .as_mut()
        .filter(|p| p.key == step.key)
        .ok_or_else(unconfirmed)?;
    let reply = match result {
        Ok(reply) => reply,
        Err(cause)
            if matches!(cause.code, -32601 | -32602 | -32000)
                && p.prompt.text.is_some()
                && !view.stopping() =>
        {
            s.foreground = None;
            let text = if cause.code == -32000 {
                omp_notice::AUTH
            } else {
                "OMP rejected the prompt before admission"
            };
            return Ok(vec![Effect::RejectedBeforeAdmission(
                step,
                error(RuntimeErrorKind::Rejected, text),
            )]);
        }
        Err(_) => return Err(unconfirmed()),
    };
    if reply
        .get("sessionId")
        .is_some_and(|session| session != &*s.session)
    {
        return Err(unconfirmed());
    }
    let reason = reply["stopReason"].as_str().unwrap_or_default();
    if reason == "cancelled" {
        return finish_cancelled(s, view, step);
    }
    // A normal end may overtake a queued Stop. The ledger retires the unwritten
    // interrupt with the prompt. A committed cancel still needs its own proof.
    if view.stopping()
        && (!p.prompt.tools.is_empty() || view.active(Slot::Interrupt).any(|k| view.committed(k)))
    {
        return Err(unconfirmed());
    }
    if !matches!(
        reason,
        "end_turn" | "max_tokens" | "max_turn_requests" | "refusal"
    ) || !p.prompt.approvals.is_empty()
    {
        return Err(unconfirmed());
    }
    if !p.prompt.tools.is_empty() {
        p.pending_end = Some(reason.into());
        return Ok(vec![]);
    }
    finish_prompt(s, step, reason, proof.as_ref())
}

fn finish_prompt(
    s: &mut State,
    step: sdk::Step,
    reason: &str,
    proof: Option<&continuation::Verified>,
) -> sdk::Result<Effects> {
    let p = s
        .foreground
        .as_mut()
        .filter(|p| p.key == step.key)
        .ok_or_else(unconfirmed)?;
    let mut out = vec![];
    // The candidate collects admission, turn end, settlement and idle in one batch.
    admit(&s.session, &mut s.instructed, p, &mut out);
    if let Some(message) = p.prompt.flush_segment() {
        out.push(timeline(p.key, message));
    }
    out.push(Effect::Candidate(p.key, Settlement::Run, vec![]));
    out.push(Effect::Prove(step));
    out.push(turn_end(p.key, reason));
    out.push(timeline(p.key, TimelineFact::RunFinished));
    if let Some(seal) = proof.and_then(|journal| s.continuity.as_ref()?.confirm(journal)) {
        out.push(effect(p.key, RuntimeEventKind::NativeContextSeal(seal)));
    }
    out.push(Effect::Project(p.key, settlement(&s.session, p)));
    out.push(Effect::Terminal(
        p.key,
        evidence(status_event(AgentStatus::Idle)),
    ));
    s.foreground = None;
    Ok(out)
}

fn finish_cancelled(s: &mut State, view: &View<'_>, step: sdk::Step) -> sdk::Result<Effects> {
    let p = s.foreground.as_mut().ok_or_else(unconfirmed)?;
    let key = step.key;
    let admitted = p.prompt.text.is_none();
    let stop = p
        .stop
        .and_then(|k| view.step(k))
        .filter(|&step| view.step_committed(step));
    if (view.stopping() || !admitted) && stop.is_none() {
        return Err(unconfirmed());
    }
    let mut effects = vec![];
    dispatched(&s.session, p, &mut effects);
    effects.extend(withdraw(&mut s.reverse, p, |_| true, Retire::Stop)?);
    // A cancellation reply can retire the interrupt before its denial writes.
    s.reverse.retire_stop(&p.stop_refusals);
    effects.push(Effect::Candidate(
        key,
        if admitted {
            Settlement::Run
        } else {
            Settlement::CancelledBeforeAdmission
        },
        stop.into_iter().collect(),
    ));
    effects.push(Effect::Prove(step));
    if !admitted {
        effects.push(effect(
            key,
            RuntimeEventKind::PromptCancelled {
                request_id: p.prompt.id.to_string(),
                session_id: s.session.to_string(),
            },
        ));
    }
    effects.push(turn_end(key, "cancelled"));
    if admitted {
        effects.push(timeline(key, TimelineFact::RunFinished));
    }
    effects.push(Effect::Project(key, settlement(&s.session, p)));
    effects.push(Effect::Terminal(
        key,
        evidence(status_event(AgentStatus::Idle)),
    ));
    s.foreground = None;
    Ok(effects)
}

fn prove_stop(_: &State, view: &View<'_>, msg: &Message) -> sdk::Result<Effects> {
    if !matches!((view.cause, msg), (Cause::Response(step), Message::Reply(Ok(v), _))
        if Some(step.key) == view.foreground() && v["stopReason"] == "cancelled")
    {
        return Ok(vec![]);
    }
    let Some(stop) = view.active(Slot::Interrupt).next() else {
        return Ok(vec![]);
    };
    let step = view
        .step(stop)
        .filter(|&step| view.step_committed(step))
        .ok_or_else(unconfirmed)?;
    Ok(vec![
        Effect::Prove(step),
        Effect::Terminal(
            stop,
            Fact::evidence(RuntimeEventKind::NativeControlFinished),
        ),
    ])
}

fn notice(domain: Domain<'_>, view: &View<'_>, msg: Option<&Message>) -> sdk::Result<Effects> {
    let Domain::Session(s) = domain else {
        return Err(unconfirmed());
    };
    let mut out = Vec::new();
    let p = s
        .foreground
        .as_mut()
        .filter(|p| Some(p.key) == view.foreground() && view.committed(p.key));
    match msg {
        Some(Message::Update(update)) if update["sessionUpdate"] == "config_option_update" => {
            let fresh = Catalog::parse(update).flatten().ok_or_else(unconfirmed)?;
            if s.setter
                .as_ref()
                .is_some_and(|r| !view.active(Slot::ModelSet).any(|key| key == r.owner))
            {
                s.setter = None;
            }
            if let Some(setter) = s.setter.as_mut() {
                if !setter.expected.confirms(&fresh.current)
                    && s.catalog
                        .as_ref()
                        .is_none_or(|prev| prev.current != fresh.current)
                {
                    return Err(unconfirmed());
                }
                if setter.expected.confirms(&fresh.current) {
                    setter.notice = Some(fresh.current);
                }
            } else {
                if s.catalog
                    .as_ref()
                    .is_some_and(|prev| prev.current != fresh.current)
                {
                    return Err(unconfirmed());
                }
                out.push(Effect::Binding(Box::new(RuntimeEventKind::Agent(
                    AgentEvent::Catalog(fresh.event()),
                ))));
                s.catalog = Some(fresh);
            }
        }
        Some(Message::Update(update)) => {
            if let Some(p) = p.filter(|_| !view.stopping()) {
                if p.pending_end.is_some()
                    && !(matches!(
                        update["sessionUpdate"].as_str(),
                        Some("tool_call" | "tool_call_update")
                    ) && identifier(&update["toolCallId"])
                        .is_some_and(|id| p.prompt.tools.contains_key(id)))
                {
                    return Ok(out);
                }
                let mut facts = vec![];
                let update = normalize_paths(update, &s.cwd, &p.prompt);
                if let Some(id) = project_update(&mut p.prompt, &update, &mut facts)? {
                    out.extend(withdraw(
                        &mut s.reverse,
                        p,
                        |pending| pending.tool == id,
                        Retire::Negative,
                    )?);
                }
                if !facts.is_empty() {
                    admit(&s.session, &mut s.instructed, p, &mut out);
                    out.extend(facts.into_iter().map(|f| timeline(p.key, f)));
                }
                if p.prompt.tools.is_empty() && p.prompt.approvals.is_empty() {
                    if let Some(reason) = p.pending_end.clone() {
                        let step = view.step(p.key).ok_or_else(unconfirmed)?;
                        out.extend(finish_prompt(s, step, &reason, None)?);
                    }
                }
            }
        }
        Some(Message::Withdraw(id)) => {
            if let Some(p) = p {
                out.extend(withdraw(
                    &mut s.reverse,
                    p,
                    |pending| &pending.id == id,
                    if view.stopping() {
                        Retire::Stop
                    } else {
                        Retire::Negative
                    },
                )?);
            }
        }
        _ => return Err(unconfirmed()),
    }
    Ok(out)
}

fn decision_key(key: Attempt, review: &Pending) -> DecisionKey {
    DecisionKey {
        owner: key,
        kind: DecisionKind::Tool,
        request: review.key.request_id.clone(),
    }
}

fn head<'a>(p: Option<&'a Foreground>, d: &DecisionKey) -> Option<&'a Pending> {
    let p = p.filter(|p| p.key == d.owner && p.stop.is_none())?;
    p.prompt.approvals.front().filter(|r| {
        r.key.request_id == d.request && (r.side_request || p.prompt.tools.contains_key(&r.tool))
    })
}

impl Negative {
    fn encode(self) -> sdk::Result<Vec<u8>> {
        encode(if self.method_error {
            rpc_error(self.id, -32601, "Unsupported OMP ACP client method")
        } else {
            permission(self.id, None)
        })
    }
}
impl Reverse {
    fn retire_stop(&mut self, tokens: &[u64]) {
        for &token in tokens {
            self.remove(token);
        }
    }

    fn remove(&mut self, token: u64) -> Option<Negative> {
        let refusal = self.refusals.remove(&token)?;
        if let Some(request) = &refusal.decision {
            self.prepared
                .retain(|decision, _| decision.request != *request);
        }
        Some(refusal)
    }

    fn queue(
        &mut self,
        id: Value,
        decision: Option<String>,
        method_error: bool,
    ) -> sdk::Result<u64> {
        if self.refusals.len() >= 32 + e_runtime::CONTROL_CAPACITY {
            return Err(unconfirmed());
        }
        self.next = self.next.checked_add(1).ok_or_else(unconfirmed)?;
        self.refusals.insert(
            self.next,
            Negative {
                id,
                decision,
                method_error,
                repeated: false,
            },
        );
        Ok(self.next)
    }

    fn refuse(
        &mut self,
        id: Value,
        decision: Option<String>,
        method_error: bool,
    ) -> sdk::Result<Effect> {
        Ok(Effect::RefuseReverse {
            token: self.queue(id, decision, method_error)?,
            deadline: Instant::now() + WRITE_LIMIT,
        })
    }
}

#[derive(Clone, Copy)]
enum Retire {
    Negative,
    Stop,
}
fn withdraw(
    reverse: &mut Reverse,
    p: &mut Foreground,
    matches: impl Fn(&Pending) -> bool,
    how: Retire,
) -> sdk::Result<Effects> {
    let mut out = vec![];
    let head = p
        .prompt
        .approvals
        .front()
        .filter(|r| matches(r))
        .map(|r| r.key.clone());
    while let Some(index) = p.prompt.approvals.iter().position(&matches) {
        let pending = p.prompt.approvals.remove(index).expect("matched review");
        out.push(Effect::Close(decision_key(p.key, &pending)));
        if head.as_ref() == Some(&pending.key) {
            out.push(interact(
                p.key,
                InteractionEvent::ApprovalWithdrawn {
                    key: pending.key.clone(),
                },
            ));
        }
        if matches!(how, Retire::Negative)
            && !reverse
                .refusals
                .values()
                .any(|r| r.decision.as_deref() == Some(&pending.key.request_id))
        {
            out.push(reverse.refuse(pending.id, Some(pending.key.request_id), false)?);
        }
    }
    if head.is_some() {
        out.extend(
            p.prompt
                .approvals
                .front()
                .map(|n| interact(p.key, n.event.clone())),
        );
    }
    Ok(out)
}

fn reverse_call(
    domain: Domain<'_>,
    view: &View<'_>,
    message: Option<&Message>,
) -> sdk::Result<Effects> {
    let (Domain::Session(s), Some(Message::Reverse(id, method, params))) = (domain, message) else {
        return Err(unconfirmed());
    };
    if method != "session/request_permission" {
        if s.reverse.seen.contains(id) || s.reverse.refusals.values().any(|n| &n.id == id) {
            return Ok(vec![]);
        }
        return Ok(vec![s.reverse.refuse(id.clone(), None, true)?]);
    }
    if s.reverse
        .refusals
        .values()
        .any(|n| &n.id == id && n.method_error)
    {
        return Ok(vec![]);
    }
    let Some(p) = s.foreground.as_mut().filter(|p| {
        Some(p.key) == view.foreground()
            && view.committed(p.key)
            && !view.stopping()
            && p.pending_end.is_none()
            && params["sessionId"] == *s.session
    }) else {
        if s.reverse.seen.contains(id) || s.reverse.refusals.values().any(|n| &n.id == id) {
            return Ok(vec![]);
        }
        if s.reverse.seen.len() < 4096 {
            s.reverse.seen.insert(id.clone());
        }
        return Ok(vec![s.reverse.refuse(id.clone(), None, false)?]);
    };
    if s.reverse.seen.len() >= 4096 && !s.reverse.seen.contains(id) {
        return Ok(vec![s.reverse.refuse(id.clone(), None, false)?]);
    }
    let mut out = vec![];
    if !s.reverse.seen.insert(id.clone()) {
        if p.prompt.approvals.iter().any(|r| &r.id == id) {
            out.extend(withdraw(
                &mut s.reverse,
                p,
                |r| &r.id == id,
                Retire::Negative,
            )?);
        }
        if let Some(refusal) = s
            .reverse
            .refusals
            .values_mut()
            .find(|r| !r.method_error && &r.id == id)
        {
            refusal.repeated = true;
        } else {
            out.push(s.reverse.refuse(id.clone(), None, false)?);
        }
    } else if let Some(pending) = (p.prompt.approvals.len() < 32)
        .then(|| {
            let params = normalize_paths(params, &s.cwd, &p.prompt);
            review(p.key.binding, &mut p.prompt, id.clone(), &params)
        })
        .flatten()
    {
        admit(&s.session, &mut s.instructed, p, &mut out);
        out.push(Effect::Open(decision_key(p.key, &pending)));
        if p.prompt.approvals.is_empty() {
            out.push(interact(p.key, pending.event.clone()));
        }
        p.prompt.approvals.push_back(pending);
        return Ok(out);
    } else {
        out.push(s.reverse.refuse(id.clone(), None, false)?);
    }
    out.push(interact(
        p.key,
        e_agent_adapter::permission::review_declined(
            "incomplete, repeated or excessive OMP tool request",
        ),
    ));
    Ok(out)
}

fn decide(
    _: Context,
    lease: Lease<sdk::ToolDecision>,
    sdk::ToolDecision(key, choice): sdk::ToolDecision,
) -> sdk::Workflow {
    Box::pin(async move {
        let bytes = lease.decision().and_then(|d| {
            lease
                .transition(|domain| {
                    let Domain::Decision(p, reverse) = domain else {
                        return Err(unconfirmed());
                    };
                    let review = head(p.as_ref(), &d)
                        .filter(|r| r.key == key)
                        .ok_or_else(stale_review)?;
                    let declined = Acp::declined(&review.event, choice);
                    let selected = match choice {
                        ApprovalDecision::Approve => Some(review.allow.as_str()),
                        ApprovalDecision::Deny if declined => None,
                        ApprovalDecision::Deny => review.deny.as_deref(),
                    };
                    let bytes = encode(permission(review.id.clone(), selected))?;
                    if reverse.prepared.len() >= 32 + e_runtime::CONTROL_CAPACITY
                        && !reverse.prepared.contains_key(&d)
                    {
                        return Err(unconfirmed());
                    }
                    reverse.prepared.insert(
                        d,
                        Answer {
                            owner: lease.key(),
                            declined,
                        },
                    );
                    Ok(bytes)
                })
                .and_then(|r| r)
        });
        match bytes {
            Ok(bytes) => lease.reply_once(bytes, Instant::now() + WRITE_LIMIT).await,
            Err(e) => lease.fail(e),
        }
    })
}

fn model_get(ctx: Context, lease: Lease<sdk::ModelGet>, _: sdk::ModelGet) -> sdk::Workflow {
    Box::pin(async move {
        match ctx.read(|s| s.catalog.as_ref().map(Catalog::event)) {
            Ok(Some(c)) => lease.finish(evidence(AgentEvent::Catalog(c))),
            Ok(None) => lease.finish(Fact::Refused(Refusal::Unavailable {
                reason: HoldReason::NotReady(e_runtime::operation::Condition::Route),
                observed_revision: 0,
            })),
            Err(e) => lease.fail(e),
        }
    })
}

fn unavailable_route() -> RuntimeError {
    error(
        RuntimeErrorKind::Rejected,
        "OMP did not advertise the requested model or reasoning effort",
    )
}

fn model_set(
    _: Context,
    mut lease: Lease<sdk::ModelSet>,
    sdk::ModelSet(target): sdk::ModelSet,
) -> sdk::Workflow {
    Box::pin(async move {
        let result = select(&mut lease, target).await;
        match result {
            Ok(route) => lease.finish(Fact::RouteConfirmed(route)),
            Err(e) if e.kind == RuntimeErrorKind::Uncertain => {
                lease.finish(Fact::Refused(Refusal::Uncertain(e)))
            }
            Err(e) => lease.fail(e),
        }
    })
}

async fn select(
    lease: &mut Lease<sdk::ModelSet>,
    target: ModelSelection,
) -> sdk::Result<ModelSelection> {
    let (changes_model, value) = lease.transition(|d| {
        let Domain::Route(_, _, catalog, _) = d else {
            return Err(unconfirmed());
        };
        let c = catalog.as_ref().ok_or_else(unavailable_route)?;
        Ok((
            c.current.provider != target.provider || c.current.model != target.model,
            c.value(&target).ok_or_else(unavailable_route)?.to_owned(),
        ))
    })??;
    if changes_model {
        set(lease, Setting::Model(target.clone()), MODEL, &value).await?;
    }
    let effort = lease.transition(|d| {
        let Domain::Route(_, _, catalog, _) = d else {
            return Err(unconfirmed());
        };
        let c = catalog.as_ref().ok_or_else(unconfirmed)?;
        if let Some(wanted) = &target.reasoning_effort {
            if !c.supports_effort(wanted) {
                return Err(if changes_model {
                    route_uncertain("OMP changed model without the requested reasoning effort")
                } else {
                    unavailable_route()
                });
            }
            Ok((c.current.reasoning_effort.as_ref() != Some(wanted))
                .then(|| (Setting::Effort(target.clone()), EFFORT, wanted.clone())))
        } else {
            Ok(None)
        }
    })??;
    if let Some((expected, option, value)) = effort {
        set(lease, expected, option, &value).await?;
    }
    lease.transition(|d| {
        let Domain::Route(_, _, catalog, _) = d else {
            return Err(unconfirmed());
        };
        catalog
            .as_ref()
            .map(|c| c.current.clone())
            .ok_or_else(unconfirmed)
    })?
}

async fn set(
    lease: &mut Lease<sdk::ModelSet>,
    expected: Setting,
    option: &str,
    value: &str,
) -> sdk::Result<()> {
    let key = lease.key();
    let frame = lease.transition(|d| {
        let Domain::Route(session, next, _, setter) = d else {
            return Err(unconfirmed());
        };
        let (frame, _) = request(
            session,
            next,
            "session/set_config_option",
            json!({"sessionId":&**session,"configId":option,"value":value}),
            CONFIG_LIMIT,
        )?;
        *setter = Some(Setter {
            owner: key,
            expected,
            notice: None,
        });
        Ok(frame)
    })??;
    lease.exchange(frame).await
}

fn route_reply(
    domain: Domain<'_>,
    view: &View<'_>,
    message: Option<&Message>,
) -> sdk::Result<Effects> {
    let (
        Domain::Route(_, _, catalog, setter),
        Cause::Response(step),
        Some(Message::Reply(result, _)),
    ) = (domain, view.cause, message)
    else {
        return Err(unconfirmed());
    };
    let planned = setter
        .take()
        .filter(|s| s.owner == step.key)
        .ok_or_else(unconfirmed)?;
    let Some(next) = result
        .as_ref()
        .ok()
        .and_then(Catalog::parse)
        .flatten()
        .filter(|c| {
            planned.expected.confirms(&c.current) && planned.notice.is_none_or(|n| n == c.current)
        })
    else {
        return Ok(vec![Effect::Terminal(
            step.key,
            Fact::Refused(Refusal::Uncertain(route_uncertain(
                "OMP did not confirm the requested route; no input was sent",
            ))),
        )]);
    };
    let event = next.event();
    *catalog = Some(next);
    Ok(vec![
        Effect::Binding(Box::new(RuntimeEventKind::Agent(AgentEvent::Catalog(
            event,
        )))),
        Effect::Prove(step),
    ])
}

fn normalize_paths<'a>(
    frame: &'a Value,
    cwd: &std::path::Path,
    prompt: &Prompt,
) -> std::borrow::Cow<'a, Value> {
    use std::borrow::Cow;
    let tool = frame.get("toolCall").unwrap_or(frame);
    let Some(id) = identifier(&tool["toolCallId"]) else {
        return Cow::Borrowed(frame);
    };
    // OMP often omits both the name and MCP metadata on the permission callback.
    let previous = prompt.tools.get(id).map(|tool| &tool.invocation.call);
    if id.starts_with("omp-side:") || e_agent_acp::tool::is_mcp(tool, previous) {
        return Cow::Borrowed(frame);
    }
    if tool["rawInput"].is_null()
        && tool["locations"].is_null()
        && !tool["content"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["type"] == "diff"))
    {
        return Cow::Borrowed(frame);
    }
    let mut resolved = frame.clone();
    if let Some(tool) = resolved.get_mut("toolCall") {
        resolve_input(tool, cwd);
    } else {
        resolve_input(&mut resolved, cwd);
    }
    Cow::Owned(resolved)
}
fn resolve_input(tool: &mut Value, cwd: &std::path::Path) {
    use e_agent_acp::tool::{CWD, DESTINATION, TARGET};
    let resolve = |value: &mut Value| {
        if let Some(path) = value.as_str().filter(|p| {
            !p.is_empty() && !p.contains("://") && std::path::Path::new(p).is_relative()
        }) {
            *value = json!(cwd.join(path));
        }
    };
    if let Some(input) = tool.get_mut("rawInput") {
        for key in CWD.iter().chain(TARGET).chain(DESTINATION) {
            if let Some(path) = input.get_mut(*key) {
                resolve(path);
            }
        }
    }
    for key in ["locations", "content"] {
        if let Some(entries) = tool.get_mut(key).and_then(Value::as_array_mut) {
            for entry in entries {
                if key == "locations" || entry["type"] == "diff" {
                    if let Some(path) = entry.get_mut("path") {
                        resolve(path);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt() -> Prompt {
        Prompt {
            id: 1,
            operation: OperationId(1),
            text: None,
            next_message: 0,
            segment: String::new(),
            thinking: false,
            tools: HashMap::new(),
            settled: Default::default(),
            approvals: Default::default(),
            decisions: 0,
        }
    }

    #[test]
    fn side_decisions_do_not_create_phantom_tool_calls() {
        let mut p = prompt();
        let binding = Binding {
            instance: 1,
            epoch: 2,
        };
        let params = json!({"toolCall":{"toolCallId":"omp-side:123","kind":"other","title":"e_agent/e_history_read","status":"pending","rawInput":{"id":"record"}},"options":[{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]});
        let pending = review(binding, &mut p, json!(7), &params).unwrap();
        assert!(matches!(
            pending.event,
            InteractionEvent::Approval {
                review: Some(ApprovalReview {
                    automation: Some(e_runtime::ToolOperation::Native),
                    ..
                }),
                ..
            }
        ));
        assert!(p.tools.is_empty());
        assert!(review(binding, &mut p, json!(8), &params).is_none());
        let mut facts = vec![];
        project_update(&mut p,&json!({"sessionUpdate":"tool_call_update","toolCallId":"omp-side:123","status":"completed"}),&mut facts).unwrap();
        assert!(facts.is_empty());
    }

    #[test]
    fn opaque_native_tools_still_require_a_live_call_and_one_time_choice() {
        let binding = Binding {
            instance: 1,
            epoch: 1,
        };
        let mut p = prompt();
        let call = json!({
            "sessionUpdate": "tool_call", "toolCallId": "eval-1", "title": "eval",
            "status": "pending", "kind": "other", "rawInput": {"code": "1+1"}
        });
        let mut params =
            json!({"toolCall": call, "options": [{"kind":"allow_once","optionId":"once"}]});
        assert!(review(binding, &mut p, json!(1), &params).is_none());
        project_update(&mut p, &call, &mut vec![]).unwrap();
        let pending = review(binding, &mut p, json!(2), &params).unwrap();
        assert!(matches!(
            pending.event,
            InteractionEvent::Approval {
                review: Some(ApprovalReview {
                    automation: Some(e_runtime::ToolOperation::Native),
                    ..
                }),
                ..
            }
        ));
        params["options"][0]["kind"] = json!("allow_always");
        assert!(review(binding, &mut p, json!(3), &params).is_none());
        params["options"][0]["kind"] = json!("allow_once");
        params["toolCall"]["rawInput"]["question"] = json!("Choose a value");
        assert!(review(binding, &mut p, json!(4), &params).is_none());
    }

    #[test]
    fn stop_receipt_retires_only_its_unwritten_refusals() {
        let mut reverse = Reverse::default();
        let unrelated = reverse.queue(json!(1), None, true).unwrap();
        for i in 0..100 {
            let token = reverse
                .queue(json!(i + 2), Some("held".into()), false)
                .unwrap();
            if i % 2 == 0 {
                assert!(reverse.remove(token).is_some());
            }
            reverse.retire_stop(&[token]);
            assert!(reverse.remove(token).is_none());
        }
        assert!(reverse.remove(unrelated).is_some());
        assert!(reverse.refusals.is_empty());
    }

    #[test]
    fn sparse_mcp_review_preserves_relative_arguments_and_explicit_empty_objects() {
        let cwd = std::env::current_dir().unwrap();
        for input in [json!({"cwd":".","path":"subdir"}), json!({})] {
            let mut p = prompt();
            let update = json!({
                "sessionUpdate":"tool_call", "toolCallId":"one", "name":"mcp__e_agent_example",
                "kind":"other", "status":"pending", "rawInput":input
            });
            let update = normalize_paths(&update, &cwd, &p);
            assert_eq!(update["rawInput"], input);
            project_update(&mut p, &update, &mut vec![]).unwrap();
            let params = json!({
                "toolCall":{"toolCallId":"one","status":"pending","rawInput":input},
                "options":[{"kind":"allow_once","optionId":"yes"}]
            });
            let params = normalize_paths(&params, &cwd, &p);
            assert_eq!(params["toolCall"]["rawInput"], input);
            let pending = review(
                Binding {
                    instance: 1,
                    epoch: 1,
                },
                &mut p,
                json!(1),
                &params,
            )
            .unwrap();
            let InteractionEvent::Approval {
                label,
                review: Some(details),
                ..
            } = pending.event
            else {
                panic!("missing native review");
            };
            assert_eq!(label, "mcp__e_agent_example");
            assert!(details.is_reviewable(&label));
            assert!(matches!(
                details.automation,
                Some(e_runtime::ToolOperation::Native)
            ));
        }
    }

    #[test]
    fn path_aliases_agree_without_hiding_different_targets() {
        let cwd = std::env::current_dir().unwrap();
        let mut update = json!({"kind":"edit","rawInput":{"file_path":"one","path":"one","cwd":"src"},"locations":[{"path":"one"}],"content":[{"type":"diff","path":"one"}]});
        resolve_input(&mut update, &cwd);
        assert_eq!(update["locations"][0]["path"], json!(cwd.join("one")));
        let mut evidence = e_agent_acp::tool::Evidence::default();
        assert!(evidence.observe(&update));
        assert!(!evidence.observe(&json!({"kind":"edit","locations":[{"path":cwd.join("two")}]})));
    }

    #[test]
    fn sparse_bash_update_keeps_operands() {
        let cwd = std::env::current_dir().unwrap();
        let call = public_call(
            &json!({"kind":"execute","name":"bash","rawInput":{"command":"pwd","cwd":cwd}}),
            None,
        );
        assert_eq!(
            call,
            ToolCall::command(Shell::Bash, Some("pwd"), cwd.to_str())
        );
        assert_eq!(
            public_call(&json!({"name":"bash","status":"completed"}), Some(&call)),
            call
        );
    }

    #[test]
    fn chunks_preserve_whitespace_and_finalize_once_per_segment() {
        let mut p = prompt();
        let mut facts = vec![];
        for (kind, text) in [
            ("agent_thought_chunk", "thinking"),
            ("agent_message_chunk", "a"),
            ("agent_message_chunk", " "),
            ("agent_message_chunk", "b"),
        ] {
            project_update(
                &mut p,
                &json!({"sessionUpdate":kind,"content":{"type":"text","text":text}}),
                &mut facts,
            )
            .unwrap();
        }
        assert_eq!(facts.len(), 5);
        assert!(
            matches!(&facts[1],TimelineFact::AssistantMessage{ reasoning,step:Some(0),.. } if reasoning=="thinking")
        );
        assert!(
            matches!(p.flush_segment(),Some(TimelineFact::AssistantMessage{ text,step:Some(1),.. }) if text=="a b")
        );
        assert!(p.flush_segment().is_none());
    }
}
