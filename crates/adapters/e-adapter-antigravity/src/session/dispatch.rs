//! Staged endpoint: only a batch-aware receiver may select it.
mod controls;
mod reviews;

use std::sync::{Arc, OnceLock};

use e_agent_adapter::dispatch as sdk;
use e_agent_kernel::turn::Settlement;
use e_runtime::{
    operation::{Attempt, DecisionKey, Fact, HoldReason, Refusal, Scope, Target},
    DispatchEndpoint, LaunchPolicy, PermissionLevel,
};
use sdk::{
    Cause, Effect, Effects,
    Feature::{Supported, Unsupported},
    FeatureSlots, Incoming, McpSlots, Protocol, Slot, Step,
};

use super::*;

struct Antigravity;
type Lease<Q> = sdk::OpLease<Antigravity, Q>;
type Context = sdk::Context<Antigravity>;
type Hooks = sdk::Hooks<Antigravity>;
type View<'a> = sdk::View<'a, Antigravity>;
type Out = sdk::Frame<Antigravity>;
const WRITE_LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Eq, Hash, PartialEq)]
struct Rpc(Arc<str>, u64);

struct State {
    session: Session,
    identity: Arc<str>,
    next_id: u64,
    setter: Option<controls::Setter>,
    listing: Option<controls::Listing>,
    foreground: Option<Foreground>,
    reviews: reviews::State,
}

struct Foreground {
    key: Attempt,
    step: Option<Step>,
    mode_changed: bool,
    dispatched: bool,
    stop: Option<Attempt>,
    cancelled: bool,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Selector {
    Session,
    Reverse,
}

enum Message {
    Reply(Result<Value, RpcError>),
    Update(Value),
    Withdraw(Value),
    Reverse(Value, String, Value),
}

enum Domain<'a> {
    Foreground(&'a mut State),
    Route(
        &'a mut Session,
        &'a Arc<str>,
        &'a mut u64,
        &'a mut Option<controls::Setter>,
    ),
    List(
        &'a Session,
        &'a Arc<str>,
        &'a mut u64,
        &'a mut Option<controls::Listing>,
    ),
    Review(
        &'a mut Session,
        &'a Option<Foreground>,
        &'a mut reviews::State,
    ),
    Local,
}

impl Protocol for Antigravity {
    type State = State;
    type Domain<'a> = Domain<'a>;
    type Selector = Selector;
    type Rpc = Rpc;
    type Message = Message;
    type Baseline = ();
    const MAX_FRAME: usize = MAX_OUTBOUND_FRAME;
    const MAX_RECEIPT: usize = 12 * 1024 * 1024;

    fn domain(s: &mut State, slot: Slot) -> Domain<'_> {
        match slot {
            Slot::Prompt | Slot::Interrupt => Domain::Foreground(s),
            Slot::ModelSet => {
                Domain::Route(&mut s.session, &s.identity, &mut s.next_id, &mut s.setter)
            }
            Slot::ListSessions => {
                Domain::List(&s.session, &s.identity, &mut s.next_id, &mut s.listing)
            }
            Slot::ToolDecision => Domain::Review(&mut s.session, &s.foreground, &mut s.reviews),
            _ => Domain::Local,
        }
    }

    fn validate(s: &State, slot: Slot, _: Target, scope: Option<&Scope>) -> Result<(), Refusal> {
        match slot {
            Slot::Prompt | Slot::ModelSet if s.session.uncertain => {
                Err(unavailable(HoldReason::Recovery))
            }
            Slot::ListSessions if !s.session.native.list() => Err(unavailable(
                HoldReason::NotReady(e_runtime::operation::Condition::NativeTarget),
            )),
            Slot::ToolDecision if !matches!(scope, Some(Scope::Decision(d)) if reviews::eligible(&s.session, &s.foreground, d).is_some()) => {
                Err(Refusal::Failed(reviews::stale()))
            }
            _ => Ok(()),
        }
    }

    fn permitted(s: &State, key: Attempt, slot: Slot, number: u64) -> bool {
        match slot {
            Slot::Prompt
                if s.foreground.as_ref().is_some_and(|p| {
                    p.step
                        .is_some_and(|step| step.key == key && step.number == number)
                }) =>
            {
                !s.session.uncertain && controls::mode_for_prompt(&s.session).is_none()
            }
            Slot::Prompt => {
                s.setter.as_ref().is_some_and(|setter| {
                    setter.owner == key
                        && controls::mode_for_prompt(&s.session) == Some(setter.target.as_str())
                }) && !s.session.uncertain
            }
            Slot::Interrupt => s.foreground.as_ref().is_some_and(|p| p.stop == Some(key)),
            Slot::ModelSet => {
                !s.session.uncertain && s.setter.as_ref().is_some_and(|r| r.owner == key)
            }
            Slot::ListSessions => s.listing.as_ref().is_some_and(|l| l.owner == key),
            Slot::ToolDecision => reviews::permitted(s, key),
            _ => false,
        }
    }

    fn retiring_prompt_message(d: Domain<'_>, key: Attempt) -> Option<TimelineRecord> {
        let Domain::Foreground(s) = d else {
            return None;
        };
        s.session
            .prompt
            .as_mut()
            .filter(|p| p.operation == key.operation && p.user_text.is_none())?
            .finish_segment()
            .map(record)
    }

    fn take_refusal(s: &mut State, token: u64) -> sdk::Result<Option<Vec<u8>>> {
        s.reviews.take(token)
    }
    fn reply_written(d: Domain<'_>, decision: &DecisionKey) -> sdk::Result<Vec<InteractionEvent>> {
        reviews::written(d, decision)
    }

    fn bytes(f: &Fact) -> usize {
        2048usize.saturating_add(match f {
            Fact::Evidence(e) => match &**e {
                RuntimeEventKind::Agent(e) => {
                    serde_json::to_vec(e).map_or(usize::MAX, |b| b.len().saturating_mul(4))
                }
                RuntimeEventKind::CapturedTool { record, payload } => serde_json::to_vec(record)
                    .map_or(usize::MAX, |b| b.len().saturating_mul(4))
                    .saturating_add(reviews::value_bytes(payload)),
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

fn handler<Q>(
    start: fn(Context, Lease<Q>, Q) -> sdk::Workflow,
    register: fn(&mut Hooks),
) -> sdk::Handler<Antigravity, Q> {
    sdk::Handler { start, register }
}

fn features() -> sdk::Result<Arc<sdk::Features<Antigravity>>> {
    static TABLE: OnceLock<sdk::Result<Arc<sdk::Features<Antigravity>>>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            sdk::Features::try_new(FeatureSlots {
                prompt: handler(prompt, |h| {
                    h.handle(Selector::Session, notice);
                    h.handle(Selector::Reverse, reviews::call);
                    h.response(prompt_reply);
                    h.transferable(prompt_transfer);
                    h.on_timeout(|_, _, _| Err(uncertain()));
                    h.on_cleanup(|_, _, _| Err(uncertain()));
                }),
                interrupt: handler(interrupt, |h| {
                    h.transferable(stop_transfer);
                    h.on_timeout(|_, _, _| Err(uncertain()));
                    h.on_cleanup(|_, _, _| Err(uncertain()));
                    h.observe(stop_reply);
                }),
                steering: Unsupported,
                withdrawal: Unsupported,
                clear_asap: Unsupported,
                model_get: Supported(handler(controls::model_get, |_| {})),
                model_set: Supported(handler(controls::model_set, |h| {
                    h.response(controls::route_reply)
                })),
                ping: Supported(handler(controls::ping, |_| {})),
                capture_prompt_state: Unsupported,
                record: Unsupported,
                command: Supported(sdk::Handler::command_snapshot()),
                compact: Unsupported,
                compaction_route: Unsupported,
                reload: Unsupported,
                decide_approval: Supported(handler(reviews::decide, |h| {
                    h.local_tool_decision(reviews::standalone);
                })),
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
                list_sessions: Supported(handler(controls::list, |h| {
                    h.response(controls::list_reply)
                })),
                new_input: Unsupported,
                host_tool_response: Unsupported,
            })
            .map(Arc::new)
        })
        .clone()
}

pub(crate) fn spawn(
    factory: &crate::AntigravityFactory,
    launch: LaunchRequest,
    continuity: Continuity,
) -> sdk::Result<e_runtime::RuntimeHandle> {
    let features = features()?;
    let executable = factory.executable.clone();
    let permission_review = factory.permission_review || launch.policy == LaunchPolicy::FullAccess;
    let managed = (
        factory.authenticate_managed,
        factory.managed_mcp_stdio.clone(),
        factory.prompts.clone(),
    );
    Ok(e_runtime::spawn_dispatch_runtime(
        launch.binding,
        move |ep| {
            run(
                features,
                executable,
                launch,
                permission_review,
                managed,
                continuity,
                ep,
            )
        },
    ))
}

async fn run(
    features: Arc<sdk::Features<Antigravity>>,
    executable: Option<PathBuf>,
    launch: LaunchRequest,
    permission_review: bool,
    managed: (bool, Option<Value>, Option<e_agent_adapter::mcp::Guidance>),
    continuity: Continuity,
    ep: DispatchEndpoint,
) -> sdk::Result<()> {
    let mut shutdown = ep.shutdown.clone();
    if *shutdown.borrow() {
        return Ok(());
    }
    let executable = executable.or_else(transport::discover).ok_or_else(|| {
        error(
            RuntimeErrorKind::Unsupported,
            "Native agy executable not found; configure an absolute executable path",
        )
    })?;
    let mut io = transport::spawn(&executable, &launch.cwd)?;
    let held_restore = launch.continuation.is_some();
    let due: Instant = startup_budget(BACKEND, Instant::now().into_std())
        .deadline()
        .into();
    let prepared = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => Ok(None),
        r = timeout_at(due, setup(&mut io, launch, permission_review, managed, continuity, &ep.events)) => r.unwrap_or_else(|_| Err(uncertain())).map(Some),
    };
    let session = match prepared {
        Ok(Some(Some(session))) => session,
        other => {
            io.close().await.map_err(transport::cleanup_error)?;
            if matches!(&other, Ok(Some(None))) {
                ep.events
                    .send(None, RuntimeEventKind::StaleContinuation)
                    .await?;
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
    let identity: Arc<str> = session.id.clone().into();
    let state = State {
        session,
        identity: identity.clone(),
        next_id,
        setter: None,
        listing: None,
        foreground: None,
        reviews: Default::default(),
    };
    sdk::Driver::new(BACKEND, ep, features, state)
        .with_exit(exit)
        .run(
            stdin,
            move |tx| async move {
                while let Some(frame) = stdout.recv_for(&identity).await {
                    let item = match frame? {
                        Frame::Gap => e_agent_adapter::jsonl::gap(),
                        Frame::Reply { id, result } => {
                            Incoming::Response(Rpc(identity.clone(), id), Message::Reply(result))
                        }
                        // After a held restore, updates still have no live provenance.
                        Frame::Notification { method, params }
                            if method == acp::UPDATE && !held_restore =>
                        {
                            let Some(update) =
                                acp::owned_update::<AntigravityUpdates>(&params, &identity)?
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
            |_| CONTROL_LIMIT,
        )
        .await
}

fn uncertain() -> RuntimeError {
    error(
        RuntimeErrorKind::Uncertain,
        "Antigravity ACP effect or settlement is unconfirmed",
    )
}
fn unavailable(reason: HoldReason) -> Refusal {
    Refusal::Unavailable {
        reason,
        observed_revision: 0,
    }
}
fn encode(value: Value) -> sdk::Result<Vec<u8>> {
    e_agent_adapter::jsonl::encode_frame(&value, MAX_OUTBOUND_FRAME).map_err(|_| {
        error(
            RuntimeErrorKind::Rejected,
            "Antigravity ACP frame exceeds its limit",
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
    *next = id.checked_add(1).ok_or_else(uncertain)?;
    Ok((
        Out {
            bytes: encode(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?,
            rpc: Some(Rpc(session.clone(), id)),
            deadline: Instant::now() + limit,
        },
        id,
    ))
}
fn agent(e: AgentEvent) -> Fact {
    Fact::evidence(RuntimeEventKind::Agent(e))
}
fn interaction(key: Attempt, e: InteractionEvent) -> Effect {
    Effect::Project(key, agent(AgentEvent::Interaction(e)))
}
fn timeline(key: Attempt, e: TimelineFact) -> Effect {
    Effect::Project(
        key,
        agent(AgentEvent::Timeline(TimelineEvent::Append(record(e)))),
    )
}
fn binding(e: AgentEvent) -> Effect {
    Effect::Binding(Box::new(RuntimeEventKind::Agent(e)))
}
fn status(session: &Session, key: Option<Attempt>) -> Effect {
    let e = AgentEvent::Session(SessionEvent::Status(session.status()));
    key.map_or_else(
        || binding(e.clone()),
        |k| Effect::Project(k, agent(e.clone())),
    )
}

fn prompt(
    ctx: Context,
    mut lease: Lease<sdk::Prompt>,
    sdk::Prompt(input): sdk::Prompt,
) -> sdk::Workflow {
    Box::pin(async move {
        let payload = ctx
            .read(|s| s.session.native.images())
            .and_then(|images| build_prompt(input, images));
        let (blocks, display) = match payload {
            Ok(v) => v,
            Err(e) => return lease.fail(e),
        };
        let mode_changed = match controls::prepare_mode(&ctx, &mut lease).await {
            Ok(changed) => changed,
            Err(e) => return lease.finish(Fact::Refused(Refusal::Uncertain(e))),
        };
        let key = lease.key();
        let frame = lease
            .transition(|d| {
                let Domain::Foreground(s) = d else {
                    return Err(uncertain());
                };
                let session = &mut s.session;
                session.require_idle()?;
                let mut blocks = blocks;
                let mut carries_guidance = false;
                if !display.trim_start().starts_with('/') && !session.guidance_delivered {
                    let leading = blocks.first_mut().filter(|block| block["type"] == "text");
                    let text = leading
                        .as_ref()
                        .and_then(|block| block["text"].as_str())
                        .unwrap_or("");
                    let (text, wrapped) =
                        acp_prompt_with_instructions(text, &session.system_guidance, false);
                    if wrapped {
                        let block = acp::text_block(text);
                        if let Some(first) = leading {
                            *first = block
                        } else {
                            blocks.insert(0, block)
                        }
                        carries_guidance = true;
                    }
                }
                let head = session.head.and_then(|head| match blocks.as_slice() {
                    [block] => acp::text(block).map(|text| advance(head, text)),
                    _ => None,
                });
                let (frame, id) = request(
                    &s.identity,
                    &mut s.next_id,
                    "session/prompt",
                    json!({"sessionId":session.id,"prompt":blocks}),
                    WRITE_LIMIT,
                )?;
                let turn = session.next_turn.checked_add(1).ok_or_else(uncertain)?;
                session.next_turn = turn;
                session.settled.clear();
                session.evidence.clear();
                s.reviews.new_prompt();
                session.prompt = Some(Prompt {
                    id,
                    turn: u64::from(turn),
                    step: 0,
                    operation: key.operation,
                    user_text: Some(display),
                    head,
                    reply: String::new(),
                    carries_guidance,
                    unanswered_decline: false,
                    text_question: None,
                    text: String::new(),
                    thought: String::new(),
                    turn_thought_bytes: 0,
                    question: None,
                });
                s.foreground = Some(Foreground {
                    key,
                    step: None,
                    mode_changed,
                    dispatched: false,
                    stop: None,
                    cancelled: false,
                });
                Ok(frame)
            })
            .and_then(|r| r);
        match frame {
            Ok(f) => lease.stage_prompt(f).await,
            Err(e) if mode_changed => lease.finish(Fact::Refused(Refusal::Uncertain(e))),
            Err(e) => lease.fail(e),
        }
    })
}

fn prompt_transfer(d: Domain<'_>, view: &View<'_>, _: Option<&Message>) -> sdk::Result<Effects> {
    let (Domain::Foreground(s), Cause::Transfer(key)) = (d, view.cause) else {
        return Err(uncertain());
    };
    let fg = s
        .foreground
        .as_mut()
        .filter(|p| p.key == key)
        .ok_or_else(uncertain)?;
    fg.step = Some(view.step(key).ok_or_else(uncertain)?);
    Ok(vec![])
}

fn interrupt(_: Context, mut lease: Lease<sdk::Interrupt>, _: sdk::Interrupt) -> sdk::Workflow {
    Box::pin(async move {
        let key = lease.key();
        let staged = lease.transition(|d| {
            let Domain::Foreground(s) = d else { return Err(uncertain()) };
            let bytes = encode(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":s.session.id}}))?;
            let mut tokens = vec![];
            if let Some(fg) = s.foreground.as_mut().filter(|p| p.key.run == key.run && !s.session.permissions.is_empty()) {
                fg.stop = Some(key);
                for review in &s.session.permissions {
                    tokens.push(s.reviews.queue(review.id.clone(), Some(review.key.request_id.clone()), None)?);
                }
            }
            Ok((bytes, tokens))
        }).and_then(|r| r);
        let (bytes, tokens) = match staged {
            Ok(v) => v,
            Err(e) => return lease.fail(e),
        };
        let deadline = Instant::now() + WRITE_LIMIT;
        if tokens.is_empty() {
            return lease
                .stage_and_transfer(Out {
                    bytes,
                    deadline,
                    rpc: None,
                })
                .await;
        }
        if let Err(e) = lease.send_one_way(bytes, deadline).await {
            return lease.fail(e);
        }
        for token in tokens {
            if let Err(e) = lease.refuse_reverse(token, deadline).await {
                return lease.fail(e);
            }
        }
        lease.handoff()
    })
}

fn stop_transfer(d: Domain<'_>, view: &View<'_>, _: Option<&Message>) -> sdk::Result<Effects> {
    let (Domain::Foreground(s), Cause::Transfer(stop)) = (d, view.cause) else {
        return Err(uncertain());
    };
    if let Some(fg) =
        live_foreground(&s.session, &mut s.foreground, view).filter(|p| p.key.run == stop.run)
    {
        fg.stop = Some(stop);
        return Ok(vec![]);
    }
    // The stop fence already prevents the prompt from committing. A possible
    // mode write still needs accounting, but it is not a native cancel target.
    Ok(vec![Effect::Terminal(
        stop,
        Fact::Refused(unavailable(HoldReason::NoForeground)),
    )])
}

fn dispatched(session: &Session, fg: &mut Foreground, out: &mut Effects) {
    if !std::mem::replace(&mut fg.dispatched, true) {
        let prompt = session.prompt.as_ref().expect("owned prompt");
        out.push(interaction(
            fg.key,
            InteractionEvent::PromptDispatched {
                record_id: None,
                request_id: prompt.id.to_string(),
                session_id: session.id.clone(),
            },
        ));
        out.push(status(session, Some(fg.key)));
    }
}

fn admit(session: &mut Session, fg: &mut Foreground, out: &mut Effects) {
    dispatched(session, fg, out);
    let prompt = session.prompt.as_mut().expect("owned prompt");
    if let Some(text) = prompt.user_text.take() {
        session.guidance_delivered |= prompt.carries_guidance;
        out.push(Effect::Admit(fg.key));
        out.push(interaction(
            fg.key,
            InteractionEvent::PromptAdmission {
                request_id: prompt.id.to_string(),
                session_id: session.id.clone(),
                expects_run: true,
            },
        ));
        out.push(timeline(fg.key, user_fact(text, Some("user".into()))));
        out.push(timeline(fg.key, TimelineFact::RunStarted));
        out.push(timeline(fg.key, TimelineFact::TurnStart));
    }
}

fn prompt_reply(d: Domain<'_>, view: &View<'_>, message: Option<&Message>) -> sdk::Result<Effects> {
    let (Domain::Foreground(s), Cause::Response(step), Some(Message::Reply(reply))) =
        (d, view.cause, message)
    else {
        return Err(uncertain());
    };
    if s.setter.as_ref().is_some_and(|r| r.owner == step.key) {
        return controls::apply_reply(&mut s.session, &mut s.setter, step, reply);
    }
    let fg = s
        .foreground
        .as_mut()
        .filter(|p| p.step == Some(step))
        .ok_or_else(uncertain)?;
    let key = fg.key;
    let session = &mut s.session;
    let mut out = vec![];
    let reason = match reply {
        Ok(value) if value.get("sessionId").is_none_or(|id| id == &session.id) => {
            wire::decode::<wire::PromptResult>(value.clone(), "prompt response")?.stop_reason
        }
        Err(e)
            if matches!(e.code, -32601 | -32602 | -32000)
                && session
                    .prompt
                    .as_ref()
                    .is_some_and(|p| p.user_text.is_some())
                && !fg.mode_changed
                && !view.stopping() =>
        {
            session.prompt = None;
            s.foreground = None;
            return Ok(vec![Effect::RejectedBeforeAdmission(
                step,
                error(
                    RuntimeErrorKind::Rejected,
                    "Antigravity rejected the prompt before admission",
                ),
            )]);
        }
        _ => return Err(uncertain()),
    };
    if !matches!(
        reason.as_str(),
        "end_turn" | "max_tokens" | "max_turn_requests" | "refusal" | "cancelled"
    ) {
        return Err(uncertain());
    }
    let cancelled = reason == "cancelled";
    if view.stopping()
        && (!cancelled
            || !fg.stop.is_some_and(|k| view.committed(k))
            || session.uncertain
            || !session.tools.is_empty())
    {
        return Err(uncertain());
    }
    let early = cancelled
        && session
            .prompt
            .as_ref()
            .is_some_and(|p| p.user_text.is_some());
    if early {
        if !view.stopping() {
            return Err(uncertain());
        }
        dispatched(session, fg, &mut out);
    } else {
        admit(session, fg, &mut out);
    }
    let mut needs = reviews::settlement_dependencies(session, &s.reviews, key, view)?;
    out.extend(reviews::withdraw(
        session,
        &mut s.reviews,
        key,
        |_| true,
        false,
    )?);
    let mut prompt = session.prompt.take().ok_or_else(uncertain)?;
    let question = prompt.question.take().filter(|q| {
        reason == "end_turn"
            && match q.phase {
                QuestionPhase::Running => false,
                QuestionPhase::Pending => true,
                QuestionPhase::PendingOnly => q.echo.as_ref() == Some(&prompt.text),
            }
    });
    if reason == "end_turn" {
        // agy resumes this tool on the next ordinary prompt, not via request_permission.
        let handed_off = question.as_ref().map(|q| q.id.as_str()).or_else(|| {
            prompt
                .text_question
                .as_ref()
                .filter(|q| q.presented_in(&prompt.text))
                .map(|q| q.id.as_str())
        });
        if let Some(id) = handed_off {
            session.tools.remove(id);
            session.evidence.remove(id);
        }
        session.detach_daemons();
    }
    if question
        .as_ref()
        .is_some_and(|q| q.echo.as_ref() == Some(&prompt.text))
    {
        prompt.text.clear();
    }
    if let Some(fact) = prompt.finish_segment() {
        out.push(timeline(key, fact));
    }
    session.head = prompt
        .head
        .filter(|_| {
            reason == "end_turn"
                && !early
                && !view.stopping()
                && !session.uncertain
                && session.tools.is_empty()
                && session.background.is_empty()
                && !prompt.unanswered_decline
                && question.is_none()
                && prompt.text_question.is_none()
                && !prompt.reply.is_empty()
        })
        .map(|head| advance(head, &prompt.reply));
    if let Some(seal) = session.head {
        out.push(Effect::Project(
            key,
            Fact::evidence(RuntimeEventKind::NativeContextSeal(seal)),
        ));
    }
    if let Some(question) = question {
        out.push(interaction(
            key,
            InteractionEvent::Question {
                request_id: question.id,
                session_id: session.id.clone(),
                questions: question.questions,
                follow_up: true,
            },
        ));
    }
    session.uncertain |= !session.tools.is_empty();
    if !session.uncertain && reason == "end_turn" && prompt.unanswered_decline {
        out.push(interaction(key, InteractionEvent::Error {
            code: e_agent_adapter::permission::REVIEW_DECLINED.into(),
            message: "Antigravity ended the turn without a final reply after a permission request was automatically declined. Task completion is unconfirmed.".into(),
        }));
    }
    if early {
        out.push(Effect::Project(
            key,
            Fact::evidence(RuntimeEventKind::PromptCancelled {
                request_id: prompt.id.to_string(),
                session_id: session.id.clone(),
            }),
        ));
    }
    out.push(timeline(
        key,
        TimelineFact::TurnEnd {
            reason: Some(reason),
            error_message: None,
            error_code: None,
        },
    ));
    let settlement = agent(AgentEvent::Interaction(
        InteractionEvent::PromptSettlement {
            request_id: prompt.id.to_string(),
            session_id: session.id.clone(),
            confirmed: !session.uncertain,
        },
    ));
    if session.uncertain {
        out.push(Effect::Project(key, agent(uncertainty_event())));
        out.push(status(session, Some(key)));
        out.push(Effect::Project(key, settlement));
        out.push(Effect::Prove(step));
        out.push(Effect::Terminal(key, Fact::Detached));
    } else {
        let stop = fg.stop.filter(|&k| view.committed(k));
        needs.extend(stop.and_then(|k| view.step(k)));
        out.push(Effect::Candidate(
            key,
            if early {
                Settlement::CancelledBeforeAdmission
            } else {
                Settlement::Run
            },
            needs,
        ));
        out.push(Effect::Prove(step));
        if !early {
            out.push(timeline(key, TimelineFact::RunFinished));
        }
        out.push(Effect::Project(key, settlement));
        out.push(Effect::Terminal(
            key,
            agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))),
        ));
    }
    fg.cancelled = cancelled;
    Ok(out)
}

fn stop_reply(s: &State, view: &View<'_>, msg: &Message) -> sdk::Result<Effects> {
    let Some(fg) = s.foreground.as_ref().filter(|p| {
        p.cancelled && matches!(view.cause, Cause::Response(step) if p.step == Some(step))
    }) else {
        return Ok(vec![]);
    };
    if !matches!(msg, Message::Reply(Ok(_))) {
        return Ok(vec![]);
    }
    let Some(step) = fg
        .stop
        .and_then(|key| view.step(key))
        .filter(|step| view.committed(step.key))
    else {
        return Ok(vec![]);
    };
    Ok(vec![
        Effect::Prove(step),
        Effect::Terminal(
            step.key,
            Fact::evidence(RuntimeEventKind::NativeControlFinished),
        ),
    ])
}

fn live_foreground<'a>(
    session: &Session,
    fg: &'a mut Option<Foreground>,
    view: &View<'_>,
) -> Option<&'a mut Foreground> {
    fg.as_mut().filter(|fg| {
        session
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.operation == fg.key.operation)
            && Some(fg.key) == view.foreground()
            && fg.step.is_some_and(|step| view.step_committed(step))
    })
}

fn notice(d: Domain<'_>, view: &View<'_>, message: Option<&Message>) -> sdk::Result<Effects> {
    let Domain::Foreground(s) = d else {
        return Err(uncertain());
    };
    let session = &mut s.session;
    let mut effects = vec![];
    let fg = live_foreground(session, &mut s.foreground, view);
    let Some(Message::Update(update)) = message else {
        if let Some(Message::Withdraw(id)) = message {
            // The dialect expects a cancelled reply to its native withdrawal.
            if let Some(fg) = fg {
                effects.extend(reviews::withdraw(
                    session,
                    &mut s.reviews,
                    fg.key,
                    |r| &r.id == id,
                    !view.stopping(),
                )?);
            }
            return Ok(effects);
        }
        return Err(uncertain());
    };
    let kind = update["sessionUpdate"].as_str().ok_or_else(uncertain)?;
    match kind {
        "config_option_update" | "current_mode_update" => {
            if s.setter.as_ref().is_some_and(|r| {
                !view
                    .active(Slot::Prompt)
                    .chain(view.active(Slot::ModelSet))
                    .any(|key| key == r.owner)
            }) {
                s.setter = None;
            }
            let previous = session.catalog.mode.as_ref().map(|m| m.current.clone());
            let mut out = controls::notice(session, s.setter.as_mut(), update)?;
            if let Some((fg, mode)) = fg
                .zip(session.catalog.mode.as_ref())
                .filter(|(_, mode)| previous.as_ref() != Some(&mode.current))
            {
                out.push(timeline(
                    fg.key,
                    TimelineFact::ModeChanged {
                        mode: mode.current.clone(),
                    },
                ));
            }
            Ok(out)
        }
        "session_info_update" => Ok(update["title"]
            .as_str()
            .map(|title| {
                binding(AgentEvent::Session(SessionEvent::Title(bounded(
                    title, 1024,
                ))))
            })
            .into_iter()
            .collect()),
        "tool_call" | "tool_call_update" => {
            // An older daemon can finish while another prompt is waiting for admission.
            if session.background_update(update)? {
                return Ok(effects);
            }
            let before = session.uncertain;
            let key = fg.as_ref().map(|p| p.key);
            if let Some(projected) = session.project_tool(key.is_some(), update)? {
                if let Some(fg) = fg {
                    admit(session, fg, &mut effects);
                }
                if let Some((key, id)) = key.zip(projected.withdraw) {
                    effects.extend(reviews::withdraw(
                        session,
                        &mut s.reviews,
                        key,
                        |pending| pending.tool_id == id,
                        !view.stopping(),
                    )?);
                }
                if !before && session.uncertain && key.is_none() {
                    effects.push(binding(uncertainty_event()));
                }
                for (fact, raw) in projected.facts {
                    let record = record(fact);
                    let event = match raw.filter(|v| {
                        session.capture_tools
                            && !v.is_null()
                            && reviews::value_bytes(v) <= 4 * 1024 * 1024
                    }) {
                        Some(payload) => RuntimeEventKind::CapturedTool {
                            record,
                            payload: payload.clone(),
                        },
                        None => RuntimeEventKind::Agent(AgentEvent::Timeline(
                            TimelineEvent::Append(record),
                        )),
                    };
                    effects.push(if let Some(key) = key {
                        Effect::Project(key, Fact::evidence(event))
                    } else {
                        Effect::Binding(Box::new(event))
                    });
                }
                effects.push(status(session, key));
            }
            Ok(effects)
        }
        "agent_message_chunk" | "agent_thought_chunk" | "plan" => {
            let Some(fg) = fg else {
                return Ok(effects);
            };
            if kind == "plan" {
                let todos: Vec<_> = update["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(128)
                    .filter_map(|entry| {
                        Some((
                            bounded(entry["content"].as_str()?, 1024),
                            bounded(entry["status"].as_str()?, 32),
                        ))
                    })
                    .collect();
                if todos.is_empty()
                    && update["entries"]
                        .as_array()
                        .is_none_or(|entries| !entries.is_empty())
                {
                    return Ok(effects);
                }
                admit(session, fg, &mut effects);
                effects.push(timeline(fg.key, TimelineFact::TodoWrite { todos }));
            } else if let Some(text) = acp::text(&update["content"]).filter(|text| !text.is_empty())
            {
                admit(session, fg, &mut effects);
                project_text(
                    session.prompt.as_mut().expect("owned prompt"),
                    fg.key,
                    kind,
                    text,
                    &mut effects,
                )?;
            }
            Ok(effects)
        }
        _ => Ok(effects),
    }
}

fn project_text(
    p: &mut Prompt,
    key: Attempt,
    kind: &str,
    mut text: &str,
    effects: &mut Effects,
) -> sdk::Result<()> {
    let chunk = |p: &Prompt, text, reasoning| {
        timeline(
            key,
            TimelineFact::AssistantChunk {
                text,
                reasoning,
                turn: Some(p.turn),
                step: Some(p.step),
                usage: None,
            },
        )
    };
    if kind == "agent_thought_chunk" {
        let part = bounded_chunk(text, MAX_TEXT - p.turn_thought_bytes);
        if !part.is_empty() {
            p.turn_thought_bytes += part.len();
            p.thought.push_str(&part);
            effects.push(chunk(p, String::new(), part));
        }
    } else {
        if text.len() > 4 * MAX_TEXT {
            return Err(uncertain());
        }
        if p.head.is_some() {
            if p.reply.len() + text.len() <= MAX_TEXT {
                p.reply.push_str(text);
            } else {
                p.head = None;
            }
        }
        if !text.trim().is_empty() {
            p.unanswered_decline = false;
        }
        // Hold only a matching native echo until end_turn confirms the handoff.
        if let Some(q) = p
            .question
            .as_mut()
            .filter(|q| q.phase != QuestionPhase::Running)
        {
            if let Some(echo) = &q.echo {
                if echo
                    .strip_prefix(&p.text)
                    .is_some_and(|rest| rest.starts_with(text))
                {
                    p.text.push_str(text);
                    return Ok(());
                }
                let release = !p.text.is_empty() && echo.starts_with(&p.text);
                q.echo = None;
                if release {
                    effects.push(chunk(p, p.text.clone(), String::new()));
                }
            }
        }
        while !text.is_empty() {
            let end = text.floor_char_boundary((MAX_TEXT - p.text.len()).min(text.len()));
            if end != 0 {
                let (part, rest) = text.split_at(end);
                p.text.push_str(part);
                effects.push(chunk(p, part.to_owned(), String::new()));
                text = rest;
            }
            if !text.is_empty() {
                effects.extend(p.finish_segment().map(|f| timeline(key, f)));
            }
        }
    }
    Ok(())
}
