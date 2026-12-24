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
}

struct Foreground {
    key: Attempt,
    native: Option<String>,
    input: Option<Vec<String>>,
    level: Option<e_runtime::PermissionLevel>,
    echoed: bool,
    ack: bool,
    started: bool,
    result: Option<TurnStatus>,
    retry: RetryState,
    fence: Fence,
    // The existing bounded item/tail projector is also used by the ordered worker.
    items: HashMap<String, Item>,
    tails: HashMap<String, (String, bool)>,
}

struct Steering {
    key: Attempt,
    native: String,
    text: String,
    ack: bool,
    echo: Option<String>,
}

struct Stop {
    key: Attempt,
    native: String,
    ack: bool,
    writer_check: Arc<tokio::sync::Notify>,
}

impl Runs {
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
                    && run.echoed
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
                    && params["threadId"] == &*session.thread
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

    pub(super) fn completed_item(&self, item: &str) -> bool {
        self.current
            .as_ref()
            .and_then(|run| run.items.get(item))
            .is_some_and(|item| item.state == ItemState::Completed)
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
                        echoed: false,
                        ack: false,
                        started: false,
                        result: None,
                        retry: RetryState::default(),
                        fence: Fence::parent(BackendId::Codex),
                        items: HashMap::new(),
                        tails: HashMap::new(),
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
            let native = runs.current.as_ref().filter(|run| run.key.run == key.run && run.echoed && run.result.is_none())
                .and_then(|run| run.native.clone()).ok_or_else(|| blocked("Codex has no qualified steering target"))?;
            let frame = native_frame(session.thread.clone(), key, 1, "turn/steer", json!({
                "threadId": &*session.thread, "expectedTurnId": native, "clientUserMessageId": client_id(key),
                "input": [{"type":"text","text":text,"textElements":[]}],
            }))?;
            runs.steer = Some(Steering { key, native, text: text.to_owned(), ack: false, echo: None });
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
    h.on_timeout(lifecycle_timeout);
    h.on_cleanup(lifecycle_cleanup);
    h.response(steer_reply);
    h.observe(steer_observer);
}

fn closed(domain: Domain<'_>, _: &View<'_>, msg: Option<&Message>) -> Result<sdk::Effects> {
    let (Domain::Run(session, _), Some(Message::Notice(_, params))) = (domain, msg) else {
        unreachable!()
    };
    if params["threadId"] == &*session.thread {
        return Err(fault("Codex closed the attached thread"));
    }
    Ok(vec![])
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
        if session.sandbox.is_none() && self.ack && self.echoed && self.result.is_none() {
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

    fn retry_notice(
        &mut self,
        step: sdk::Step,
        params: &Value,
        stopping: bool,
        out: &mut sdk::Effects,
    ) {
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
            let deadline = self
                .retry
                .budget
                .get_or_insert_with(|| Budget::new(Instant::now().into_std(), CODEX_RETRY_LIMIT))
                .deadline();
            out.push(Effect::RetryDeadline(step, Some(deadline.into())));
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
            self.pause_retry(step, reason, out);
        }
    }

    fn pause_retry(&mut self, step: sdk::Step, reason: Option<String>, out: &mut sdk::Effects) {
        if self.retry.attempt == 0 {
            return;
        }
        self.retry.budget = None;
        out.push(Effect::RetryDeadline(step, None));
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

    fn recover_retry(&mut self, step: sdk::Step, out: &mut sdk::Effects) {
        if !self.retry.active {
            return;
        }
        let id = self.retry_id();
        self.retry = RetryState {
            episode: self.retry.episode.saturating_add(1),
            ..Default::default()
        };
        out.extend([
            Effect::RetryDeadline(step, None),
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

    fn finish_retry(&mut self, step: sdk::Step, turn: &Turn, out: &mut sdk::Effects) {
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
        self.retry.budget = None;
        out.extend([
            Effect::RetryDeadline(step, None),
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
        for (id, item) in &self.items {
            if item.compaction && item.state != ItemState::Completed {
                out.push(Effect::Project(
                    key,
                    timeline(TimelineFact::CompactionFinished {
                        id: format!("{}:{id}", self.native.as_deref().unwrap_or_default()),
                        model_name: None,
                        error: Some("Codex did not complete native compaction".into()),
                    }),
                ));
            }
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
        Ok(())
    }
}

fn linked(view: &View<'_>, runs: &Runs) -> Vec<sdk::Step> {
    [
        runs.steer.as_ref().map(|s| (s.key, s.ack)),
        runs.stop.as_ref().map(|s| (s.key, s.ack)),
    ]
    .into_iter()
    .flatten()
    .filter(|(key, ack)| !ack && view.committed(*key))
    .filter_map(|(key, _)| view.step(key))
    .collect()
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
            return Err(uncertain(
                "Codex rejected or did not confirm prompt admission; no replay",
            ))
        }
    };
    if run.native.is_none() && runs.retired.contains(&reply.turn.id) {
        return Err(fault("Codex reused a retired turn identity"));
    }
    run.set_native(&reply.turn.id)?;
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
    run.steering_ready(session, &mut effects);
    run.candidate(session, links, &mut effects)?;
    Ok(effects)
}

fn notice(domain: Domain<'_>, view: &View<'_>, msg: Option<&Message>) -> Result<sdk::Effects> {
    let (Domain::Run(session, runs), Some(Message::Notice(method, params))) = (domain, msg) else {
        unreachable!()
    };
    if method == "serverRequest/resolved" {
        return runs.reviews.resolved(session, params, view.stopping());
    }
    if params["threadId"] != &*session.thread {
        return Ok(vec![]);
    }
    let native = if matches!(method.as_str(), "turn/started" | "turn/completed") {
        &params["turn"]["id"]
    } else {
        &params["turnId"]
    };
    let Some(native) = native.as_str().filter(|id| protocol::valid_id(id)) else {
        return Err(fault("Missing Codex notification turn identity"));
    };
    if runs.retired.iter().any(|id| id == native) {
        return Ok(vec![]);
    }
    if let Some(compact) = runs
        .compact
        .as_mut()
        .filter(|compact| view.committed(compact.key))
    {
        compact.notice(method, params)?;
        if compact.completed_turn() == Some(native) && method == "turn/completed" {
            runs.remember(native.into());
        }
        return Ok(vec![]);
    }
    if let Some(steer) = runs
        .steer
        .as_mut()
        .filter(|steer| steer.native == native && view.committed(steer.key))
    {
        match method.as_str() {
            "item/completed" => check_steer_echo(steer, &params["item"])?,
            "turn/completed" => {
                if let Some(items) = params["turn"]["items"].as_array() {
                    for item in items {
                        check_steer_echo(steer, item)?;
                    }
                }
            }
            _ => {}
        }
    }
    let links = linked(view, runs);
    let Some(run) = runs.current.as_mut().filter(|run| view.committed(run.key)) else {
        return if matches!(method.as_str(), "turn/started" | "turn/completed") {
            Err(uncertain("Codex reported a turn without an owned dispatch"))
        } else {
            Ok(vec![])
        };
    };
    let key = run.key;
    let step = view
        .step(key)
        .ok_or_else(|| fault("Missing Codex prompt clock owner"))?;
    let mut effects = vec![];
    let stop_committed = runs
        .stop
        .as_ref()
        .is_some_and(|stop| stop.key.run == key.run && view.committed(stop.key));
    if stop_committed && run.retry.active {
        run.pause_retry(step, None, &mut effects);
    }
    match method.as_str() {
        "turn/started" | "turn/completed" => {
            let scoped: ScopedTurn = decode_value(params.clone())?;
            if method == "turn/started" && scoped.turn.status != TurnStatus::InProgress {
                return Err(fault("Codex turn start has a non-running status"));
            }
            run.set_native(native)?;
            run.begin(session, &mut effects);
            if method == "turn/completed" {
                if scoped.turn.status == TurnStatus::InProgress {
                    return Err(fault("Nonterminal Codex completion"));
                }
                if let Some(previous) = run.result {
                    if previous != scoped.turn.status {
                        return Err(uncertain("Conflicting Codex completion"));
                    }
                    return Ok(vec![]);
                }
                run.result = Some(scoped.turn.status);
                effects.extend(runs.reviews.turn_ended(key, view.stopping()));
                run.finish_retry(step, &scoped.turn, &mut effects);
                for item in &scoped.turn.items {
                    run.item(session, step, item, true, &mut effects)?;
                }
                run.candidate(session, links, &mut effects)?;
                runs.remember(native.into());
            }
        }
        _ if run.native.as_deref() != Some(native) || run.result.is_some() => {}
        "item/started" | "item/completed" => {
            let item = &params["item"];
            let id = item["id"]
                .as_str()
                .filter(|id| protocol::valid_id(id))
                .ok_or_else(|| fault("Invalid Codex item identity"))?;
            let completed = method == "item/completed";
            if !run.items.get(id).is_some_and(|old| {
                old.state == ItemState::Completed || !completed && old.state == ItemState::Started
            }) {
                effects.extend(runs.reviews.item(key, id, item, completed, view.stopping()));
            }
            run.item(session, step, item, completed, &mut effects)?;
        }
        "item/agentMessage/delta" | "item/reasoning/summaryTextDelta" => {
            let delta: Delta = decode_value(params.clone())?;
            let item = item_entry(&mut run.items, &delta.item_id)?;
            if item.state != ItemState::Completed {
                let item_step = item.step;
                let (text, reasoning) = if method == "item/agentMessage/delta" {
                    (delta.delta, String::new())
                } else {
                    (String::new(), delta.delta)
                };
                if !text.trim().is_empty() || !reasoning.trim().is_empty() {
                    run.recover_retry(step, &mut effects);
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
        "item/commandExecution/outputDelta" | "item/fileChange/outputDelta" => {
            let delta: Delta = decode_value(params.clone())?;
            collect_tail(&run.items, &mut run.tails, delta);
        }
        "item/reasoning/textDelta" | "item/plan/delta" => {
            if let Ok(delta) = decode_value::<Delta>(params.clone()) {
                if protocol::valid_id(&delta.item_id)
                    && !delta.delta.trim().is_empty()
                    && !run
                        .items
                        .get(&delta.item_id)
                        .is_some_and(|item| item.state == ItemState::Completed)
                {
                    run.recover_retry(step, &mut effects);
                }
            }
        }
        "error" => run.retry_notice(step, params, stop_committed, &mut effects),
        _ => {}
    }
    Ok(effects)
}

impl Foreground {
    fn item(
        &mut self,
        session: &Session,
        prompt_step: sdk::Step,
        item: &Value,
        completed: bool,
        out: &mut sdk::Effects,
    ) -> Result<()> {
        let id = item["id"]
            .as_str()
            .ok_or_else(|| fault("Invalid Codex item identity"))?;
        let turn = self
            .native
            .as_deref()
            .expect("bound before projecting item");
        let display_id = format!("{turn}:{id}");
        let entry = item_entry(&mut self.items, id)?;
        if entry.state == ItemState::Completed || !completed && entry.state == ItemState::Started {
            return Ok(());
        }
        let step = entry.step;
        entry.state = if completed {
            ItemState::Completed
        } else {
            ItemState::Started
        };
        let key = self.key;
        if session.shared && item["type"] == "userMessage" {
            if completed && item["clientId"] == client_id(key) {
                if self.echoed
                    || !self
                        .input
                        .as_ref()
                        .is_some_and(|input| exact_text(item, input.iter()))
                {
                    return Err(uncertain("Conflicting Codex initial user-item evidence"));
                }
                self.echoed = true;
                self.input = None;
                if let Some(fact) = protocol::item_fact(item, key.run.map(|r| r.0), step) {
                    out.push(Effect::Project(key, timeline(fact)));
                }
                self.steering_ready(session, out);
            }
            return Ok(());
        }
        if item["type"] == "subAgentActivity" {
            out.push(Effect::Project(
                key,
                evidence(RuntimeEventKind::NativeCollaboration),
            ));
            return Ok(());
        }
        if session.shared && compaction_item(item).is_some() {
            entry.compaction = true;
            if completed {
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
            } else {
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
            self.recover_retry(prompt_step, out);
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
    let mut effects = vec![Effect::Prove(step)];
    match reply(msg)? {
        Ok(value)
            if value["turnId"] == steer.native
                && value
                    .get("threadId")
                    .is_none_or(|id| id == &*session.thread) =>
        {
            steer.ack = true
        }
        Err(code @ -32602..=-32600) if steer.echo.is_none() => {
            effects.push(terminal_error(step.key, rejection("turn/steer", *code)));
            runs.steer = None;
        }
        _ => {
            return Err(uncertain(
                "Codex did not confirm the requested steer target",
            ))
        }
    }
    Ok(effects)
}

fn steer_observer(state: &State, view: &View<'_>, _: &Message) -> Result<sdk::Effects> {
    let Some(steer) = state.runs.steer.as_ref().filter(|p| view.committed(p.key)) else {
        return Ok(vec![]);
    };
    let run = state
        .runs
        .current
        .as_ref()
        .filter(|run| run.key.run == steer.key.run)
        .ok_or_else(|| fault("Codex steer lost its owning turn"))?;
    let stop = state.runs.stop.as_ref();
    let stopped = stop.is_some_and(|stop| stop.ack || view.committed(stop.key));
    // Missing consumption is final only once the linked stop receipt can close
    // the same settlement batch. Positive consumption remains immediate.
    let done = run.result.is_some() && (!stopped || stop.is_some_and(|stop| stop.ack));
    let Some(fact) = steer_outcome(steer, steer.echo.is_some(), done, stopped) else {
        return Ok(vec![]);
    };
    Ok(vec![Effect::Terminal(steer.key, fact)])
}

fn check_steer_echo(steer: &mut Steering, item: &Value) -> Result<()> {
    if item["type"] != "userMessage" || item["clientId"] != client_id(steer.key) {
        return Ok(());
    }
    let id = item["id"].as_str().filter(|id| protocol::valid_id(id));
    if id.is_none()
        || steer.echo.as_deref().is_some_and(|seen| Some(seen) != id)
        || !exact_text(item, std::iter::once(&steer.text))
    {
        return Err(uncertain("Conflicting Codex steering user-item evidence"));
    }
    if steer.echo.is_none() {
        steer.echo = id.map(str::to_owned);
    }
    Ok(())
}

fn steer_outcome(steer: &Steering, echoed: bool, done: bool, stopped: bool) -> Option<Fact> {
    if !steer.ack {
        return None;
    }
    if echoed {
        Some(evidence(RuntimeEventKind::SteerConsumed(history::record(
            TimelineFact::UserMessage {
                text: steer.text.clone(),
                source_kind: Some("user".into()),
                content: vec![ContentBlock::Text(steer.text.clone())],
                source: MessageSource::default(),
            },
        ))))
    } else if done && stopped {
        Some(evidence(RuntimeEventKind::SteerUnresolved))
    } else if done {
        Some(Fact::Refused(Refusal::Uncertain(uncertain(
            "Codex completed the turn without steering consumption evidence",
        ))))
    } else {
        None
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
