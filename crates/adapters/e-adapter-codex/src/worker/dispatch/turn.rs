use super::*;
use e_agent_adapter::dispatch::{Interrupt, Prompt, Steer};
use e_agent_kernel::turn::{Evidence, Settlement, Turn as Fence};
use e_runtime::operation::Condition;

#[derive(Default)]
pub(super) struct Runs {
    current: Option<Foreground>,
    steer: Option<Steering>,
    stop: Option<Stop>,
    retired: VecDeque<String>,
    rejected: Option<Attempt>,
    pub(super) reviews: reverse::Reviews,
    pub compact: Option<controls::Compaction>,
    continuity: Option<proof::Queue>,
}

struct Foreground {
    key: Attempt,
    native: Option<String>,
    input: Option<Vec<String>>,
    level: Option<e_runtime::PermissionLevel>,
    initial_echo: Option<String>,
    ack: bool,
    started: bool,
    result: Option<TurnStatus>,
    early_ends: EarlyEnds,
    extra_item_reported: bool,
    items_omitted: bool,
    collaboration_reported: bool,
    active_compaction: Option<String>,
    retry: RetryState,
    fence: Fence,
    // The existing bounded item/tail projector is also used by the ordered worker.
    items: HashMap<String, Item>,
    tails: HashMap<String, (String, bool)>,
    proof: Option<proof::Run>,
}

pub(super) mod proof;

#[derive(Default)]
struct EarlyEnds {
    // None fences conflicting outcomes until fresh, post-admission evidence arrives.
    by_id: HashMap<String, Option<EarlyEnd>>,
    answers: HashMap<String, Value>,
    bytes: usize,
    overflow: bool,
}

struct EarlyEnd {
    turn: Turn,
    omitted: bool,
    collaboration: bool,
}

fn answer(item: &Value) -> bool {
    item["type"] == "agentMessage"
        && item["text"].as_str().is_some_and(|text| !text.is_empty())
        && item["id"].as_str().is_some_and(protocol::valid_id)
}

impl EarlyEnds {
    const LIMIT: usize = 64;

    fn record_answer(&mut self, native: &str, item: &Value) {
        if !answer(item) || self.answers.len() >= Self::LIMIT && !self.answers.contains_key(native)
        {
            return;
        }
        let size = |item: &Value| size_of::<Value>() + value_size(item);
        let retained = self.bytes - self.answers.get(native).map_or(0, size);
        let incoming = size(item);
        if incoming <= Codex::MAX_RECEIPT - retained {
            self.bytes = retained + incoming;
            self.answers.insert(native.into(), item.clone());
        }
    }

    fn record(&mut self, turn: &Turn) {
        if let Some(previous) = self.by_id.get_mut(&turn.id) {
            if let Some(end) = previous {
                if end.turn.status != turn.status {
                    *previous = None;
                } else if end.turn.items != turn.items {
                    end.collaboration |= turn.items.iter().any(collaboration);
                    end.omitted = true;
                    if let Some(item) = turn.items.iter().rev().find(|item| answer(item)) {
                        if !end
                            .turn
                            .items
                            .iter()
                            .any(|old| answer(old) && old["id"] == item["id"])
                        {
                            self.record_answer(&turn.id, item);
                        }
                    }
                }
            }
            return;
        }
        if self.by_id.len() >= Self::LIMIT {
            self.overflow = true;
            return;
        }

        // Charge optional data across all candidates, favoring the final answer.
        // An oversized preview cannot consume the space for another exact ID/status.
        let mut reserve = |size| {
            if size > Codex::MAX_RECEIPT - self.bytes {
                return false;
            }
            self.bytes += size;
            true
        };
        let mut items = vec![];
        for item in turn.items.iter().rev() {
            if reserve(size_of::<Value>() + value_size(item)) {
                items.push(item.clone());
            }
        }
        items.reverse();
        let error = turn
            .error
            .as_ref()
            .filter(|e| reserve(e.message.len()))
            .cloned();
        self.by_id.insert(
            turn.id.clone(),
            Some(EarlyEnd {
                omitted: items.len() != turn.items.len() || error.is_some() != turn.error.is_some(),
                collaboration: turn.items.iter().any(collaboration),
                turn: Turn {
                    id: turn.id.clone(),
                    status: turn.status,
                    items,
                    items_view: None,
                    error,
                },
            }),
        );
    }
}

fn collaboration(item: &Value) -> bool {
    matches!(
        item["type"].as_str(),
        Some("subAgentActivity" | "collabAgentToolCall")
    ) && item["id"].as_str().is_some_and(protocol::valid_id)
}

struct Steering {
    key: Attempt,
    native: String,
    text: String,
    replied: bool,
    evidence: SteerEvidence,
}

enum SteerEvidence {
    AwaitingEcho,
    Echoed(String),
    Conflicting,
}

struct Stop {
    key: Attempt,
    native: String,
    ack: bool,
    writer_check: Arc<tokio::sync::Notify>,
}

impl Runs {
    pub(super) fn new(continuity: Option<proof::Queue>) -> Self {
        Self {
            continuity,
            ..Self::default()
        }
    }

    pub(super) fn invalidate_continuity(&self) {
        if let Some(proofs) = &self.continuity {
            proofs.invalidate();
        }
    }

    pub(super) fn permitted(&self, session: &Session, key: Attempt, slot: Slot) -> bool {
        let Some(run) = self
            .current
            .as_ref()
            .filter(|run| run.key.run == key.run && run.result.is_none())
        else {
            return false;
        };
        match slot {
            Slot::Prompt => run.key == key && run.level == session.turn_level(),
            Slot::Steer => {
                run.ack
                    && run.initial_echo.is_some()
                    && self.steer.as_ref().is_some_and(|steer| {
                        steer.key == key && run.native.as_deref() == Some(&steer.native)
                    })
            }
            Slot::Interrupt => self.stop.as_ref().is_some_and(|stop| {
                if stop.key != key || run.native.as_deref() != Some(&stop.native) {
                    return false;
                }
                // Only a wake-up: refuse_reverse rechecks actual SDK commitment.
                stop.writer_check.notify_one();
                true
            }),
            _ => false,
        }
    }

    pub(super) fn stopping(&self, owner: Attempt) -> bool {
        self.stop
            .as_ref()
            .is_some_and(|stop| stop.key.run == owner.run)
    }

    pub(super) fn reverse_owner(
        &self,
        session: &Session,
        view: &View<'_>,
        params: &Value,
    ) -> Option<(Attempt, bool)> {
        self.current
            .as_ref()
            .filter(|run| {
                view.committed(run.key)
                    && run.result.is_none()
                    && params["threadId"] == *session.thread
                    && run
                        .native
                        .as_deref()
                        .is_some_and(|turn| params["turnId"] == turn)
            })
            .map(|run| {
                (
                    run.key,
                    run.level == Some(e_runtime::PermissionLevel::Automatic),
                )
            })
    }

    fn remember(&mut self, id: String) {
        if self.retired.len() == RETIRED_TURNS {
            self.retired.pop_front();
        }
        self.retired.push_back(id);
    }
}

pub(super) fn prompt(_: Context, lease: Lease<Prompt>, Prompt(prompt): Prompt) -> sdk::Workflow {
    Box::pin(async move {
        let key = lease.key();
        let trace = crate::policy::trace_enabled();
        let result = prompt_parts(prompt).and_then(|parts| {
            lease
                .transition(|domain| {
                    let Domain::Run(session, runs) = domain else {
                        unreachable!()
                    };
                    let input = session.shared.then(|| {
                        parts
                            .iter()
                            .map(|value| value["text"].as_str().expect("validated text").to_owned())
                            .collect()
                    });
                    let proof = runs
                        .continuity
                        .as_ref()
                        .and_then(|queue| queue.begin(&parts));
                    let mut params = prompt_params(&session.thread, parts, &session.guidance);
                    if session.shared {
                        params["clientUserMessageId"] = json!(client_id(key));
                    }
                    let selected = session.level();
                    let level = selected.filter(|_| session.live_turn_policy);
                    configure_turn(&mut params, session.sandbox.as_ref(), level);
                    let evidence = selected.filter(|_| trace).map(|level| {
                        let profile = |v: &Value| v.as_str().unwrap_or("inherit").to_owned();
                        (
                            level,
                            profile(&params["sandboxPolicy"]["type"]),
                            profile(&params["approvalPolicy"]),
                            profile(&params["approvalsReviewer"]),
                        )
                    });
                    let frame = native_frame(session.thread.clone(), key, 1, "turn/start", params)?;
                    runs.current = Some(Foreground {
                        key,
                        native: None,
                        input,
                        level,
                        initial_echo: None,
                        ack: false,
                        started: false,
                        result: None,
                        early_ends: EarlyEnds::default(),
                        extra_item_reported: false,
                        items_omitted: false,
                        collaboration_reported: false,
                        active_compaction: None,
                        retry: RetryState::default(),
                        fence: Fence::parent(BackendId::Codex),
                        items: HashMap::new(),
                        tails: HashMap::new(),
                        proof,
                    });
                    runs.steer = None;
                    runs.stop = None;
                    runs.rejected = None;
                    Ok((frame, evidence))
                })
                .and_then(|r| r)
        });
        match result {
            Ok((frame, evidence)) => {
                if let Some((level, sandbox, approval, reviewer)) = evidence {
                    eprintln!("codex policy binding={}:{} operation={} level={} turn_prepared={sandbox}/{approval}/{reviewer}", key.binding.instance, key.binding.epoch, key.operation.0, level.name());
                }
                let admission = frame.deadline;
                lease.stage_prompt_until(frame, Some(admission)).await
            }
            Err(error) => lease.fail(error),
        }
    })
}

pub(super) fn interrupt(ctx: Context, mut lease: Lease<Interrupt>, _: Interrupt) -> sdk::Workflow {
    Box::pin(async move {
        let key = lease.key();
        let target = lease
            .wait_for(|state| {
                if state.runs.rejected.is_some_and(|p| p.run == key.run) {
                    return Some(None);
                }
                state
                    .runs
                    .current
                    .as_ref()
                    .filter(|run| run.key.run == key.run)
                    .and_then(|run| {
                        if run.result.is_some() {
                            Some(None)
                        } else {
                            run.native.clone().map(Some)
                        }
                    })
            })
            .await;
        let target = match target {
            Ok(Some(target)) => target,
            Ok(None) => {
                return lease.finish(Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::NoForeground,
                    observed_revision: 0,
                }))
            }
            Err(error) => return lease.fail(error),
        };
        let writer_check = Arc::new(tokio::sync::Notify::new());
        let result = lease
            .transition(|domain| {
                let Domain::Run(session, runs) = domain else {
                    unreachable!()
                };
                let frame = native_frame(
                    session.thread.clone(),
                    key,
                    1,
                    "turn/interrupt",
                    json!({"threadId": &*session.thread,"turnId":target}),
                )?;
                runs.stop = Some(Stop {
                    key,
                    native: target,
                    ack: false,
                    writer_check: writer_check.clone(),
                });
                Ok(frame)
            })
            .and_then(|r| r);
        let frame = match result {
            Ok(frame) => frame,
            Err(error) => return lease.fail(error),
        };
        let deadline = frame.deadline;
        // Keep the RPC association in the ledger while we queue exact denials.
        // The native server can wait for a denial before replying to interrupt.
        let queued = {
            let exchange = lease.exchange(frame);
            tokio::pin!(exchange);
            tokio::select! {
                biased;
                result = &mut exchange => result,
                _ = writer_check.notified() => Ok(()),
            }
        };
        if let Err(error) = queued {
            return lease.fail(error);
        }
        let tokens = match ctx.read(|state| state.runs.reviews.stop_tokens(key)) {
            Ok(tokens) => tokens,
            Err(error) => return lease.fail(error),
        };
        for token in tokens {
            if let Err(error) = lease.refuse_reverse(token, deadline).await {
                return lease.fail(error);
            }
        }
        lease.handoff()
    })
}

pub(super) fn steer(_: Context, lease: Lease<Steer>, Steer(prompt): Steer) -> sdk::Workflow {
    Box::pin(async move {
        let key = lease.key();
        let Some(text) = prompt.plain_text().filter(|text| {
            !text.trim().is_empty()
                && !text.trim_start().starts_with(['/', '!'])
                && text.len() <= MAX_OUTBOUND_FRAME / 2
        }) else {
            return lease.fail(blocked("Codex steering requires bounded ordinary text"));
        };
        let result = lease.transition(|domain| {
            let Domain::Run(session, runs) = domain else { unreachable!() };
            let native = runs.current.as_ref().filter(|run| run.key.run == key.run && run.initial_echo.is_some() && run.result.is_none())
                .and_then(|run| run.native.clone()).ok_or_else(|| blocked("Codex has no qualified steering target"))?;
            let frame = native_frame(session.thread.clone(), key, 1, "turn/steer", json!({
                "threadId": &*session.thread, "expectedTurnId": native, "clientUserMessageId": client_id(key),
                "input": [{"type":"text","text":text,"textElements":[]}],
            }))?;
            if let Some(proof) = runs.current.as_mut().and_then(|run| run.proof.as_mut()) {
                proof.start_steer(key);
            }
            runs.steer = Some(Steering {
                key, native, text: text.to_owned(), replied: false, evidence: SteerEvidence::AwaitingEcho,
            });
            Ok(frame)
        }).and_then(|r| r);
        match result {
            Ok(frame) => lease.stage_and_transfer(frame).await,
            Err(error) => lease.fail(error),
        }
    })
}

pub(super) fn register_prompt(h: &mut Hooks) {
    transfer_hooks(h);
    h.handle(Selector::Turn, notice);
    h.handle(Selector::Closed, closed);
    h.handle(Selector::Reverse, reverse::receive);
    h.response(prompt_reply);
    h.observe(|state, view, message| {
        if matches!(message, Message::Settings(_)) && state.route.drifted {
            state.runs.invalidate_continuity();
            if let Some(key) = view.active(Slot::Prompt).find(|key| view.committed(*key)) {
                return Ok(vec![Effect::Project(
                    key,
                    evidence(RuntimeEventKind::Error(uncertain(
                        "Codex changed the confirmed route outside an owned settings write",
                    ))),
                )]);
            }
        }
        Ok(vec![])
    });
}

pub(super) fn register_interrupt(h: &mut Hooks) {
    transfer_hooks(h);
    h.response(interrupt_reply);
    h.observe(stop_observer);
}

pub(super) fn register_steer(h: &mut Hooks) {
    h.transferable(|_, view, _| {
        let sdk::Cause::Transfer(key) = view.cause else {
            return Err(fault("Missing Codex steer transfer"));
        };
        Ok(vec![Effect::Project(key, Fact::SteerNonRecallable)])
    });
    h.on_timeout(|domain, view, _| {
        let (Domain::Run(_, runs), sdk::Cause::Timeout(key)) = (domain, view.cause) else {
            unreachable!()
        };
        // The SDK will hold the expired write. Late items must not settle it again.
        runs.steer.take_if(|steer| steer.key == key);
        Ok(vec![])
    });
    h.on_cleanup(lifecycle_cleanup);
    h.response(steer_reply);
    h.observe(steer_observer);
}

fn closed(domain: Domain<'_>, _: &View<'_>, _: Option<&Message>) -> Result<sdk::Effects> {
    if let Domain::Run(_, runs) = domain {
        runs.invalidate_continuity();
    }
    Err(fault("Codex closed the attached thread"))
}

fn client_id(key: Attempt) -> String {
    format!(
        "e-{}-{}-{}",
        key.binding.instance, key.binding.epoch, key.operation.0
    )
}

fn exact_text(item: &Value, mut expected: impl ExactSizeIterator<Item = impl AsRef<str>>) -> bool {
    item["content"].as_array().is_some_and(|parts| {
        parts.len() == expected.len()
            && parts.iter().all(|part| {
                expected
                    .next()
                    .is_some_and(|text| part["type"] == "text" && part["text"] == text.as_ref())
            })
    })
}

impl Foreground {
    fn set_native(&mut self, native: &str) -> Result<()> {
        if !protocol::valid_id(native)
            || self
                .native
                .as_ref()
                .is_some_and(|previous| previous != native)
        {
            return Err(uncertain(
                "Codex returned conflicting native turn identities",
            ));
        }
        self.native.get_or_insert_with(|| native.into());
        Ok(())
    }

    fn begin(&mut self, session: &Session, out: &mut sdk::Effects) {
        if std::mem::replace(&mut self.started, true) {
            return;
        }
        let key = self.key;
        out.extend([
            Effect::Project(
                key,
                interaction(InteractionEvent::PromptDispatched {
                    record_id: None,
                    request_id: key.operation.0.to_string(),
                    session_id: session.thread.to_string(),
                }),
            ),
            Effect::Project(key, status(AgentStatus::Running)),
            Effect::Project(key, timeline(TimelineFact::RunStarted)),
            Effect::Project(key, timeline(TimelineFact::TurnStart)),
        ]);
    }

    fn steering_ready(&self, session: &Session, out: &mut sdk::Effects) {
        if session.sandbox.is_none()
            && self.ack
            && self.initial_echo.is_some()
            && self.result.is_none()
        {
            out.push(Effect::Ready(self.key, Condition::Steering, true));
        }
    }

    fn retry_id(&self) -> String {
        format!(
            "model-retry:{}:{}",
            self.key.run.expect("foreground run").0,
            self.retry.episode
        )
    }

    fn retry_notice(&mut self, params: &Value, stopping: bool, out: &mut sdk::Effects) {
        let Some(retrying) = params["willRetry"].as_bool() else {
            return;
        };
        if stopping {
            return;
        }
        let reason = timeline::retry_reason(params["error"]["message"].as_str());
        out.push(Effect::Project(
            self.key,
            evidence(RuntimeEventKind::Retrying(retrying)),
        ));
        if retrying {
            self.retry.attempt = self.retry.attempt.saturating_add(1);
            self.retry.active = true;
            self.retry.final_reason = None;
            out.push(Effect::Project(
                self.key,
                timeline(TimelineFact::RetryStarted {
                    id: self.retry_id(),
                    retry: self.retry.attempt,
                    step: None,
                    reason,
                }),
            ));
        } else {
            self.retry.final_reason = reason.clone();
            self.pause_retry(reason, out);
        }
    }

    fn pause_retry(&mut self, reason: Option<String>, out: &mut sdk::Effects) {
        if self.retry.attempt == 0 {
            return;
        }
        if std::mem::take(&mut self.retry.active) || reason.is_some() {
            out.push(Effect::Project(
                self.key,
                timeline(TimelineFact::RetryPaused {
                    id: self.retry_id(),
                    reason,
                }),
            ));
        }
    }

    fn recover_retry(&mut self, out: &mut sdk::Effects) {
        if !self.retry.active {
            return;
        }
        let id = self.retry_id();
        self.retry = RetryState {
            episode: self.retry.episode.saturating_add(1),
            ..Default::default()
        };
        out.extend([
            Effect::Project(self.key, evidence(RuntimeEventKind::Retrying(false))),
            Effect::Project(
                self.key,
                timeline(TimelineFact::RetryFinished {
                    id,
                    outcome: timeline::LifecycleOutcome::Success,
                    reason: None,
                    covered_turn_end: None,
                }),
            ),
        ]);
    }

    fn finish_retry(&mut self, turn: &Turn, out: &mut sdk::Effects) {
        use timeline::LifecycleOutcome;
        if let Some(reason) =
            timeline::retry_reason(turn.error.as_ref().map(|e| e.message.as_str()))
        {
            self.retry.final_reason = Some(reason);
        }
        if self.retry.attempt == 0 {
            return;
        }
        self.retry.active = false;
        out.extend([
            Effect::Project(self.key, evidence(RuntimeEventKind::Retrying(false))),
            Effect::Project(
                self.key,
                timeline(TimelineFact::RetryFinished {
                    id: self.retry_id(),
                    outcome: match turn.status {
                        TurnStatus::Completed => LifecycleOutcome::Success,
                        TurnStatus::Interrupted => LifecycleOutcome::Cancelled,
                        _ => LifecycleOutcome::Failure,
                    },
                    reason: (turn.status == TurnStatus::Failed)
                        .then(|| self.retry.final_reason.clone())
                        .flatten(),
                    covered_turn_end: None,
                }),
            ),
        ]);
    }

    fn candidate(
        &mut self,
        session: &Session,
        links: Vec<sdk::Step>,
        proofs: Option<&proof::Queue>,
        proof: ProofEligibility<'_>,
        out: &mut sdk::Effects,
    ) -> Result<()> {
        let Some(status) = self.result.filter(|_| self.ack) else {
            return Ok(());
        };
        let settlement = self.fence.observe(Evidence::Receipt { confirmed: true });
        if settlement == Settlement::Pending {
            return Ok(());
        }
        if settlement != Settlement::Run {
            return Err(uncertain("Codex turn ended without owned admission"));
        }
        let key = self.key;
        out.push(Effect::Candidate(key, settlement, links));
        if let Some(id) = self.active_compaction.take() {
            out.push(Effect::Project(
                key,
                timeline(TimelineFact::CompactionFinished {
                    id: format!("{}:{id}", self.native.as_deref().unwrap_or_default()),
                    model_name: None,
                    error: Some("Codex did not confirm native compaction".into()),
                }),
            ));
        }
        out.extend([
            Effect::Project(
                key,
                timeline(TimelineFact::TurnEnd {
                    reason: Some(status.label().into()),
                    error_message: (status == TurnStatus::Failed && self.retry.attempt == 0).then(
                        || {
                            self.retry
                                .final_reason
                                .clone()
                                .unwrap_or_else(|| "Codex reported a failed turn".into())
                        },
                    ),
                    error_code: None,
                }),
            ),
            Effect::Project(key, timeline(TimelineFact::RunFinished)),
            Effect::Project(
                key,
                interaction(InteractionEvent::PromptSettlement {
                    request_id: key.operation.0.to_string(),
                    session_id: session.thread.to_string(),
                    confirmed: true,
                }),
            ),
            Effect::Terminal(key, super::status(AgentStatus::Idle)),
        ]);
        if let Some(proofs) = proofs {
            proofs.settle(session, self, proof.eligible, proof.steer);
        }
        Ok(())
    }
}

fn linked(view: &View<'_>, runs: &Runs) -> Vec<sdk::Step> {
    [
        runs.steer.as_ref().map(|s| (s.key, s.replied)),
        runs.stop.as_ref().map(|s| (s.key, s.ack)),
    ]
    .into_iter()
    .flatten()
    .filter(|(key, ack)| !ack && view.committed(*key))
    .filter_map(|(key, _)| view.step(key))
    .collect()
}

struct ProofEligibility<'a> {
    eligible: bool,
    steer: Option<&'a Steering>,
}

fn proof_eligibility<'a>(
    view: &View<'_>,
    stop: Option<&Stop>,
    steer: Option<&'a Steering>,
    links: &[sdk::Step],
) -> ProofEligibility<'a> {
    // A final snapshot cannot substitute for consumption of a still-active steer.
    ProofEligibility {
        eligible: !view.stopping()
            && stop.is_none()
            && links.is_empty()
            && view.active(Slot::Steer).next().is_none(),
        steer,
    }
}

fn prompt_reply(
    domain: Domain<'_>,
    view: &View<'_>,
    msg: Option<&Message>,
) -> Result<sdk::Effects> {
    let Domain::Run(session, runs) = domain else {
        unreachable!()
    };
    let step = step(view)?;
    let links = linked(view, runs);
    let proof = proof_eligibility(view, runs.stop.as_ref(), runs.steer.as_ref(), &links);
    let run = runs
        .current
        .as_mut()
        .filter(|p| p.key == step.key)
        .ok_or_else(|| fault("Unowned Codex prompt reply"))?;
    let reply: TurnReply = match reply(msg)? {
        Ok(value)
            if value
                .get("threadId")
                .is_none_or(|id| id == &*session.thread) =>
        {
            decode_value(value.clone())?
        }
        Ok(_) => return Err(uncertain("Codex acknowledged input for a different thread")),
        Err(code @ -32602..=-32600) if run.native.is_none() => {
            runs.rejected = Some(run.key);
            runs.current = None;
            return Ok(vec![Effect::RejectedBeforeAdmission(
                step,
                rejection("turn/start", *code),
            )]);
        }
        Err(_) => {
            return Ok(vec![Effect::Terminal(
                step.key,
                Fact::Refused(Refusal::Uncertain(uncertain(
                    "Codex rejected or did not confirm prompt admission; no replay",
                ))),
            )])
        }
    };
    if run.native.is_none() && runs.retired.contains(&reply.turn.id) {
        return Err(fault("Codex reused a retired turn identity"));
    }
    run.set_native(&reply.turn.id)?;
    let mut pending = std::mem::take(&mut run.early_ends);
    let early = pending.by_id.remove(&reply.turn.id);
    let early_answer = pending.answers.remove(&reply.turn.id);
    if let Some(proof) = &mut run.proof {
        proof.disqualified |=
            !pending.by_id.is_empty() || !pending.answers.is_empty() || pending.overflow;
    }
    let mut effects = vec![
        Effect::Prove(step),
        Effect::Admit(step.key),
        Effect::ForegroundDeadline(step, None),
    ];
    run.begin(session, &mut effects);
    run.ack = true;
    run.fence.observe(Evidence::Admission);
    if session.shared {
        effects.push(Effect::Project(
            step.key,
            evidence(RuntimeEventKind::NativeInputAnchor(reply.turn.id)),
        ));
    }
    effects.push(Effect::Project(
        step.key,
        interaction(InteractionEvent::PromptAdmission {
            request_id: step.key.operation.0.to_string(),
            session_id: session.thread.to_string(),
            expects_run: true,
        }),
    ));
    if matches!(early, Some(None)) || early.is_none() && pending.overflow {
        effects.push(Effect::Project(
            run.key,
            timeline(TimelineFact::Custom {
                namespace: "codex".into(),
                kind: Some("early-end".into()),
                summary: Some("Waiting for Codex to confirm the turn outcome.".into()),
            }),
        ));
    }
    // Only the start reply can bind a buffered message to this run. Prefer the
    // terminal snapshot for a repeated item and never project a disputed end.
    let disputed = matches!(early, Some(None));
    let mut early = early.flatten();
    if let Some(item) = early_answer.filter(|_| !disputed) {
        if let Some(end) = &mut early {
            if !end
                .turn
                .items
                .iter()
                .any(|old| answer(old) && old["id"] == item["id"])
            {
                end.turn.items.retain(|old| old["id"] != item["id"]);
                end.turn.items.push(item);
            }
        } else {
            run.item(session, &item, true, &mut effects)?;
        }
    }
    if let Some(end) = &early {
        effects.extend(runs.reviews.turn_ended(run.key, view.stopping()));
        if end.omitted {
            run.omit_items(&mut effects);
        }
        if end.collaboration {
            run.report_collaboration(&mut effects);
        }
        run.complete(session, &end.turn, &mut effects)?;
    }
    run.steering_ready(session, &mut effects);
    run.candidate(
        session,
        links,
        runs.continuity.as_ref(),
        proof,
        &mut effects,
    )?;
    if let Some(end) = early {
        runs.remember(end.turn.id);
    }
    Ok(effects)
}

fn notice(domain: Domain<'_>, view: &View<'_>, msg: Option<&Message>) -> Result<sdk::Effects> {
    let Domain::Run(session, runs) = domain else {
        unreachable!()
    };
    let notice = match msg {
        Some(Message::Resolved(resolved)) => {
            return Ok(runs.reviews.resolved(session, resolved, view.stopping()))
        }
        Some(Message::Notice(notice)) => notice,
        _ => unreachable!(),
    };
    let native = notice.native();
    let completed_turn =
        matches!(notice, Notice::Turn(turn) if turn.status != TurnStatus::InProgress);
    if runs.retired.iter().any(|id| id == native) {
        return Ok(vec![]);
    }
    if let Some(compact) = runs
        .compact
        .as_mut()
        .filter(|compact| view.committed(compact.key))
    {
        compact.notice(notice)?;
        if compact.completed_turn() == Some(native) && completed_turn {
            runs.remember(native.into());
        }
        return Ok(vec![]);
    }
    if let Some(steer) = runs
        .steer
        .as_mut()
        .filter(|steer| steer.native == native && view.committed(steer.key))
    {
        match notice {
            Notice::Item {
                completed: true,
                item,
                ..
            } => steer.observe_echo(item),
            Notice::Turn(turn) if completed_turn => {
                for item in &turn.items {
                    steer.observe_echo(item);
                }
            }
            _ => {}
        }
    }
    let links = linked(view, runs);
    let proof = proof_eligibility(view, runs.stop.as_ref(), runs.steer.as_ref(), &links);
    let Some(run) = runs.current.as_mut().filter(|run| view.committed(run.key)) else {
        runs.invalidate_continuity();
        return Ok(vec![]);
    };
    if run.native.as_deref().is_some_and(|id| id != native) {
        if let Some(proof) = &mut run.proof {
            proof.disqualified = true;
        }
        return Ok(vec![]);
    }
    if run.result.is_some() {
        return Ok(vec![]);
    }
    let key = run.key;
    let mut effects = vec![];
    let stop_committed = runs
        .stop
        .as_ref()
        .is_some_and(|stop| stop.key.run == key.run && view.committed(stop.key));
    if stop_committed && run.retry.active {
        run.pause_retry(None, &mut effects);
    }
    match notice {
        Notice::Turn(turn) => {
            // Until the turn/start reply binds a native ID, even a matching thread
            // cannot distinguish a late notice from the target of a stop or grant.
            if run.native.is_none() {
                if completed_turn {
                    run.early_ends.record(turn);
                }
                return Ok(effects);
            }
            run.set_native(native)?;
            run.begin(session, &mut effects);
            if completed_turn {
                effects.extend(runs.reviews.turn_ended(key, view.stopping()));
                run.complete(session, turn, &mut effects)?;
                run.candidate(
                    session,
                    links,
                    runs.continuity.as_ref(),
                    proof,
                    &mut effects,
                )?;
                runs.remember(native.into());
            }
        }
        Notice::Item {
            item,
            completed: true,
            ..
        } if run.native.is_none() => {
            run.early_ends.record_answer(native, item);
        }
        _ if run.native.as_deref() != Some(native) || run.result.is_some() => {}
        Notice::Item {
            item, completed, ..
        } => {
            if !run.track_item(item, &mut effects) {
                return Ok(effects);
            }
            let id = item["id"].as_str().expect("validated item");
            let completed = *completed;
            effects.extend(runs.reviews.item(key, id, item, completed, view.stopping()));
            run.item(session, item, completed, &mut effects)?;
        }
        Notice::Delta(kind @ (DeltaKind::Text | DeltaKind::Reasoning), delta) => {
            let Some(item) = item_entry(&mut run.items, &delta.item_id) else {
                run.omit_items(&mut effects);
                return Ok(effects);
            };
            if item.state != ItemState::Completed {
                let item_step = item.step;
                let (text, reasoning) = if matches!(kind, DeltaKind::Text) {
                    (delta.delta.clone(), String::new())
                } else {
                    (String::new(), delta.delta.clone())
                };
                if !text.trim().is_empty() || !reasoning.trim().is_empty() {
                    run.recover_retry(&mut effects);
                }
                effects.push(Effect::Project(
                    key,
                    timeline(TimelineFact::AssistantChunk {
                        text,
                        reasoning,
                        step: Some(item_step),
                        turn: key.run.map(|r| r.0),
                        usage: None,
                    }),
                ));
            }
        }
        Notice::Delta(DeltaKind::Output, delta) => {
            collect_tail(&run.items, &mut run.tails, delta);
        }
        Notice::Delta(DeltaKind::Progress, delta) => {
            if !delta.delta.trim().is_empty()
                && !run
                    .items
                    .get(&delta.item_id)
                    .is_some_and(|item| item.state == ItemState::Completed)
            {
                run.recover_retry(&mut effects);
            }
        }
        Notice::Retry { params, .. } => run.retry_notice(params, stop_committed, &mut effects),
    }
    Ok(effects)
}

impl Foreground {
    fn track_item(&mut self, item: &Value, out: &mut sdk::Effects) -> bool {
        let kind = item["type"].as_str().unwrap_or_default();
        if !matches!(kind, "userMessage" | "agentMessage") {
            if let Some(proof) = &mut self.proof {
                proof.disqualified = true;
            }
        }
        if !protocol::tool_item(kind)
            && !matches!(
                kind,
                "userMessage"
                    | "agentMessage"
                    | "reasoning"
                    | "plan"
                    | "subAgentActivity"
                    | "contextCompaction"
            )
        {
            if !self.extra_item_reported
                && (kind.ends_with("ToolCall") || kind.ends_with("Message"))
            {
                self.extra_item_reported = true;
                out.push(Effect::Project(
                    self.key,
                    timeline(TimelineFact::Custom {
                        namespace: "codex".into(),
                        kind: Some("additional-item".into()),
                        summary: Some(
                            "Codex reported an unfamiliar item. Its details were omitted.".into(),
                        ),
                    }),
                ));
            }
            return false;
        }
        if !item["id"].as_str().is_some_and(protocol::valid_id) {
            return false;
        }
        if collaboration(item) {
            self.report_collaboration(out);
        }
        kind != "subAgentActivity"
    }

    fn report_collaboration(&mut self, out: &mut sdk::Effects) {
        if let Some(proof) = &mut self.proof {
            proof.disqualified = true;
        }
        if !std::mem::replace(&mut self.collaboration_reported, true) {
            out.push(Effect::Project(
                self.key,
                evidence(RuntimeEventKind::NativeCollaboration),
            ));
        }
    }

    fn omit_items(&mut self, out: &mut sdk::Effects) {
        if !std::mem::replace(&mut self.items_omitted, true) {
            out.push(Effect::Project(
                self.key,
                timeline(TimelineFact::Custom {
                    namespace: "codex".into(),
                    kind: Some("item-limit".into()),
                    summary: Some("Some Codex items were omitted for this turn.".into()),
                }),
            ));
        }
    }

    fn complete(&mut self, session: &Session, turn: &Turn, out: &mut sdk::Effects) -> Result<()> {
        if let Some(proof) = &mut self.proof {
            proof.terminal(turn);
        }
        self.finish_retry(turn, out);
        // Historical items can fill the projection budget. Keep room for the final answer
        // and the independent settlement facts even if no more item IDs can be retained.
        let last = turn.items.iter().rposition(|item| {
            item["type"] == "agentMessage"
                && item["text"].is_string()
                && item["id"].as_str().is_some_and(protocol::valid_id)
        });
        for (index, item) in turn.items.iter().enumerate() {
            if !self.track_item(item, out) {
                continue;
            }
            let id = item["id"].as_str().expect("validated item");
            if Some(index) == last && self.items.len() >= MAX_ITEMS && !self.items.contains_key(id)
            {
                self.omit_items(out);
                if let Some(fact) =
                    protocol::item_fact(item, self.key.run.map(|r| r.0), MAX_ITEMS as u64 + 1)
                {
                    out.push(Effect::Project(self.key, timeline(fact)));
                }
            } else if Some(index) != last
                && out.len() >= e_runtime::EVENT_CAPACITY / 2
                && !(session.shared && item["type"] == "userMessage")
                && self.active_compaction.as_deref() != Some(id)
            {
                self.omit_items(out);
            } else {
                self.item(session, item, true, out)?;
            }
        }
        self.result = Some(turn.status);
        Ok(())
    }

    fn item(
        &mut self,
        session: &Session,
        item: &Value,
        completed: bool,
        out: &mut sdk::Effects,
    ) -> Result<()> {
        let id = item["id"]
            .as_str()
            .ok_or_else(|| fault("Invalid Codex item identity"))?;
        let key = self.key;
        if session.shared && item["type"] == "userMessage" {
            if !completed
                || item["clientId"] != client_id(key)
                || self.initial_echo.as_deref() == Some(id)
            {
                return Ok(());
            }
            // An ambiguous initial echo disqualifies steering, not the owned turn.
            if !self
                .input
                .take()
                .is_some_and(|input| exact_text(item, input.iter()))
            {
                if let Some(proof) = &mut self.proof {
                    proof.disqualified = true;
                }
                if self.initial_echo.take().is_some() {
                    out.push(Effect::Ready(key, Condition::Steering, false));
                }
                return Ok(());
            }
            self.initial_echo = Some(id.into());
            if let Some(proof) = &mut self.proof {
                proof.input_id = Some(id.to_owned());
            }
            if let Some(fact) = protocol::item_fact(item, key.run.map(|r| r.0), 0) {
                out.push(Effect::Project(key, timeline(fact)));
            }
            self.steering_ready(session, out);
            return Ok(());
        }
        let turn = self
            .native
            .as_deref()
            .expect("bound before projecting item");
        let display_id = format!("{turn}:{id}");
        let Some(entry) = item_entry(&mut self.items, id) else {
            self.omit_items(out);
            return Ok(());
        };
        if entry.state == ItemState::Completed || !completed && entry.state == ItemState::Started {
            return Ok(());
        }
        let step = entry.step;
        entry.state = if completed {
            ItemState::Completed
        } else {
            ItemState::Started
        };
        if session.shared && compaction_item(item).is_some() {
            if completed {
                self.active_compaction.take_if(|active| active == id);
                out.push(Effect::Project(
                    key,
                    controls::compact_evidence(&session.thread, turn, id),
                ));
                out.push(Effect::Project(
                    key,
                    timeline(TimelineFact::CompactionFinished {
                        id: display_id,
                        model_name: None,
                        error: None,
                    }),
                ));
            } else if self.active_compaction.is_some() {
                // Only one compaction can own the live indicator and its end-of-turn cleanup.
                self.omit_items(out);
            } else {
                self.active_compaction = Some(id.into());
                out.push(Effect::Project(
                    key,
                    timeline(TimelineFact::CompactionStarted {
                        id: display_id,
                        model_name: None,
                    }),
                ));
            }
            return Ok(());
        }
        let tool = protocol::tool_call(item, display_id.clone(), entry.tool.as_ref());
        let changed = tool != entry.tool;
        let resumed = (tool.is_some() && changed) || item_resumes_retry(item);
        entry.tool = if completed { None } else { tool.clone() };
        let final_fact = completed
            .then(|| {
                let (tail, truncated) = self.tails.remove(id).unwrap_or_default();
                protocol::item_fact(item, key.run.map(|r| r.0), step)
                    .or_else(|| protocol::tool_result(item, display_id, &tail, truncated))
            })
            .flatten();
        if resumed {
            self.recover_retry(out);
        }
        for fact in [
            tool.filter(|_| changed).map(|invocation| invocation.fact()),
            final_fact,
        ]
        .into_iter()
        .flatten()
        {
            out.push(Effect::Project(
                key,
                evidence(project_fact(session.shared, item, fact)),
            ));
        }
        Ok(())
    }
}

fn item_resumes_retry(item: &Value) -> bool {
    let nonempty = |text: &Value| text.as_str().is_some_and(|s| !s.trim().is_empty());
    match item["type"].as_str() {
        Some("agentMessage" | "plan") => nonempty(&item["text"]),
        Some("reasoning") => ["summary", "content"].iter().any(|key| {
            item[*key]
                .as_array()
                .is_some_and(|parts| parts.iter().any(nonempty))
        }),
        _ => false,
    }
}

fn steer_reply(domain: Domain<'_>, view: &View<'_>, msg: Option<&Message>) -> Result<sdk::Effects> {
    let Domain::Run(session, runs) = domain else {
        unreachable!()
    };
    let step = step(view)?;
    let steer = runs
        .steer
        .as_mut()
        .filter(|p| p.key == step.key)
        .ok_or_else(|| fault("Unowned Codex steering reply"))?;
    // A correlated RPC reply closes the step, not necessarily the delivery.
    let response = reply(msg)?;
    let mut effects = vec![Effect::Prove(step)];
    steer.replied = true;
    match response {
        Ok(value)
            if value["turnId"] == steer.native
                && value
                    .get("threadId")
                    .is_none_or(|id| id == &*session.thread) => {}
        Err(code @ -32602..=-32600) if matches!(steer.evidence, SteerEvidence::AwaitingEcho) => {
            effects.push(terminal_error(step.key, rejection("turn/steer", *code)));
            runs.steer = None;
        }
        _ => steer.evidence = SteerEvidence::Conflicting,
    }
    Ok(effects)
}

fn steer_observer(state: &State, view: &View<'_>, _: &Message) -> Result<sdk::Effects> {
    let Some(steer) = state
        .runs
        .steer
        .as_ref()
        .filter(|p| p.replied && view.committed(p.key))
    else {
        return Ok(vec![]);
    };
    let run = state
        .runs
        .current
        .as_ref()
        .filter(|run| run.key.run == steer.key.run && run.native.as_deref() == Some(&steer.native))
        .ok_or_else(|| fault("Codex steer lost its owning turn"))?;
    let pending_stop = state
        .runs
        .stop
        .as_ref()
        .is_some_and(|stop| !stop.ack && view.committed(stop.key));
    let outcome = if matches!(steer.evidence, SteerEvidence::Echoed(_)) {
        RuntimeEventKind::SteerConsumed(history::record(TimelineFact::UserMessage {
            text: steer.text.clone(),
            source_kind: Some("user".into()),
            content: vec![ContentBlock::Text(steer.text.clone())],
            source: MessageSource::default(),
        }))
    } else if run.result.is_some() && !pending_stop {
        // The owning turn can settle without proving that it consumed this input.
        RuntimeEventKind::SteerUnresolved
    } else {
        return Ok(vec![]);
    };
    Ok(vec![Effect::Terminal(steer.key, evidence(outcome))])
}

impl Steering {
    fn observe_echo(&mut self, item: &Value) {
        if matches!(self.evidence, SteerEvidence::Conflicting)
            || item["type"] != "userMessage"
            || item["clientId"] != client_id(self.key)
        {
            return;
        }
        let id = item["id"]
            .as_str()
            .filter(|id| protocol::valid_id(id) && exact_text(item, std::iter::once(&self.text)));
        self.evidence = match (&self.evidence, id) {
            (SteerEvidence::AwaitingEcho, Some(id)) => SteerEvidence::Echoed(id.into()),
            (SteerEvidence::Echoed(seen), Some(id)) if seen == id => return,
            _ => SteerEvidence::Conflicting,
        };
    }
}

fn interrupt_reply(
    domain: Domain<'_>,
    view: &View<'_>,
    msg: Option<&Message>,
) -> Result<sdk::Effects> {
    let Domain::Run(_, runs) = domain else {
        unreachable!()
    };
    let step = step(view)?;
    let stop = runs
        .stop
        .as_mut()
        .filter(|p| p.key == step.key)
        .ok_or_else(|| fault("Unowned Codex interrupt reply"))?;
    let mut effects = vec![Effect::Prove(step)];
    match reply(msg)? {
        Ok(_) => stop.ack = true,
        Err(code) => {
            effects.push(terminal_error(step.key, rejection("turn/interrupt", *code)));
            runs.stop = None;
        }
    }
    Ok(effects)
}

fn stop_observer(state: &State, view: &View<'_>, _: &Message) -> Result<sdk::Effects> {
    let Some(stop) = state
        .runs
        .stop
        .as_ref()
        .filter(|stop| stop.ack && view.committed(stop.key))
    else {
        return Ok(vec![]);
    };
    let Some(status) = state
        .runs
        .current
        .as_ref()
        .filter(|run| run.key.run == stop.key.run && run.native.as_deref() == Some(&stop.native))
        .and_then(|run| run.result)
    else {
        return Ok(vec![]);
    };
    Ok(vec![Effect::Terminal(
        stop.key,
        interaction(InteractionEvent::CommandResult {
            id: stop.key.operation.0.to_string(),
            outcome: status.label().into(),
            text: None,
        }),
    )])
}
