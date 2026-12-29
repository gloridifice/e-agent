use e_agent_adapter::dispatch::*;
use e_agent_kernel::turn::Settlement;
use e_runtime::{
    agent::{AgentEvent, TimelineEvent, TimelineFact, TimelineRecord, TokenUsage},
    operation::*,
    spawn_dispatch_runtime, AgentRequest as A, BackendId, Binding, CommandEnvelope,
    OperationId as Id, PromptInput, RuntimeCommand as R, RuntimeErrorKind,
    RuntimeEventKind as Event, RuntimeHandle,
};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, DuplexStream},
    sync::mpsc,
    time::Instant,
};
struct Peer;
#[derive(Default)]
struct State {
    native_id: bool,
    observed: usize,
    refusal: Option<u64>,
    artifact: Option<tokio::sync::oneshot::Receiver<()>>,
}
impl Protocol for Peer {
    type State = State;
    type Domain<'a> = &'a mut State;
    fn domain(state: &mut State, _: Slot) -> Self::Domain<'_> {
        state
    }
    fn validate(
        _: &State,
        _: Slot,
        _: Target,
        _: Option<&Scope>,
    ) -> std::result::Result<(), Refusal> {
        Ok(())
    }
    type Selector = u8;
    type Rpc = u8;
    type Message = u8;
    type Baseline = String;
    const MAX_FRAME: usize = 32;
    const MAX_RECEIPT: usize = 2048;
    fn bytes(fact: &Fact) -> usize {
        512 + match timeline(fact) {
            Some(
                TimelineFact::AssistantChunk {
                    text, reasoning, ..
                }
                | TimelineFact::AssistantMessage {
                    text, reasoning, ..
                },
            ) => text.len() + reasoning.len(),
            Some(TimelineFact::ToolResult { output, .. }) => output.len(),
            _ => 0,
        }
    }
    fn take_refusal(state: &mut State, token: u64) -> Result<Option<Vec<u8>>> {
        Ok(state
            .refusal
            .take_if(|id| *id == token)
            .map(|id| vec![b'!', id as u8]))
    }
    fn permit_recovery(_: &State, step: Step, baseline: &String, bytes: &[u8]) -> bool {
        step.number == 2 && bytes == baseline.as_bytes()
    }
    fn permitted(_: &State, _: Attempt, _: Slot, _: u64) -> bool {
        true
    }
}
fn frame(bytes: &[u8], id: u8) -> Frame<Peer> {
    Frame {
        bytes: bytes.to_vec(),
        rpc: Some(id),
        deadline: Instant::now() + Duration::from_secs(60),
    }
}
fn transfer(_: &mut State, _: &View<'_, Peer>, _: Option<&u8>) -> Result<Effects> {
    Ok(vec![])
}
fn receipt(_: &mut State, v: &View<'_, Peer>, _: Option<&u8>) -> Result<Effects> {
    let Cause::Response(s) = v.cause else {
        panic!()
    };
    Ok(vec![Effect::Prove(s)])
}
fn prompt_hooks(h: &mut Hooks<Peer>) {
    h.response(receipt);
    h.transferable(transfer);
    h.on_cleanup(transfer);
    h.on_timeout(transfer);
    h.handle(1, |state, v, _| {
        state.native_id = true;
        let k = v.foreground().unwrap();
        Ok(vec![
            Effect::Admit(k),
            Effect::Ready(k, Condition::Steering, true),
        ])
    });
    h.handle(2, |state, v, _| {
        state.observed += 1;
        Ok(vec![Effect::Project(
            v.foreground().unwrap(),
            Fact::evidence(Event::Retrying(true)),
        )])
    });
    h.handle(3, |state, v, _| {
        let key = v.foreground().unwrap();
        Ok(vec![
            Effect::Candidate(key, Settlement::Run, vec![]),
            Effect::Terminal(key, Fact::evidence(Event::Retrying(state.observed > 0))),
        ])
    });
    h.handle(4, |_, _, _| panic!("reducer"));
    h.handle(6, |_, v, _| {
        let prompt = v.foreground().unwrap();
        let needs =
            [Slot::Steer, Slot::Interrupt].map(|s| v.step(v.active(s).next().unwrap()).unwrap());
        Ok(vec![
            Effect::Candidate(prompt, Settlement::Run, needs.to_vec()),
            Effect::Project(prompt, Fact::evidence(Event::Retrying(false))),
            Effect::Terminal(prompt, Fact::evidence(Event::NativeControlFinished)),
        ])
    });
}
fn slots() -> FeatureSlots<Peer> {
    use Feature::{Supported, Unsupported as No};
    FeatureSlots {
        prompt: Handler {
            register: prompt_hooks,
            start: |_, lease, p| {
                Box::pin(async move {
                    match p.0.plain_text().unwrap() {
                        "panic" => panic!("feature"),
                        "late" => {
                            let mut lease = lease;
                            lease.exchange(frame(b"input", 1)).await.unwrap();
                            panic!("after commit")
                        }
                        _ => lease.stage_and_transfer(frame(b"input", 1)).await,
                    }
                })
            },
        },
        interrupt: Handler {
            register: |h| h.response(receipt),
            start: |_, mut lease, _| {
                Box::pin(async move {
                    if let Err(e) = lease.wait_for(|s| s.native_id.then_some(())).await {
                        return lease.fail(e);
                    }
                    if let Err(e) = lease.exchange(frame(b"stop", 2)).await {
                        return lease.fail(e);
                    }
                    lease.finish(Fact::evidence(Event::NativeControlFinished))
                })
            },
        },
        steering: Supported(Handler {
            register: |h| h.response(receipt),
            start: |_, mut lease, _| {
                Box::pin(async move {
                    if let Err(e) = lease.exchange(frame(b"steer", 3)).await {
                        return lease.fail(e);
                    }
                    lease.finish(Fact::evidence(Event::SteerDeferred))
                })
            },
        }),
        withdrawal: No,
        clear_asap: No,
        model_get: No,
        model_set: No,
        ping: No,
        capture_prompt_state: No,
        record: No,
        command: No,
        compact: No,
        compaction_route: No,
        reload: No,
        decide_approval: No,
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
    }
}
struct Session {
    worker: RuntimeHandle,
    input: mpsc::Sender<Incoming<Peer>>,
    output: DuplexStream,
    cleaned: Arc<AtomicUsize>,
    reaped: tokio::sync::oneshot::Receiver<()>,
}
fn session(table: Arc<Features<Peer>>, epoch: u64, capacity: usize, fail_cleanup: bool) -> Session {
    launch(table, epoch, capacity, fail_cleanup, false, None)
}
fn launch(
    table: Arc<Features<Peer>>,
    epoch: u64,
    capacity: usize,
    fail_cleanup: bool,
    saturate: bool,
    cleanup_gate: Option<tokio::sync::oneshot::Receiver<()>>,
) -> Session {
    let (output, wire) = tokio::io::duplex(capacity);
    let (input, mut rx) = mpsc::channel(16);
    let cleaned = Arc::new(AtomicUsize::new(0));
    let count = cleaned.clone();
    let (done, reaped) = tokio::sync::oneshot::channel();
    let worker =
        spawn_dispatch_runtime(Binding { instance: 1, epoch }, move |endpoint| async move {
            if saturate {
                for _ in 0..e_runtime::EVENT_CAPACITY {
                    endpoint.events.send(None, Event::Retrying(false)).await?;
                }
            }
            Driver::new(BackendId::Claude, endpoint, table, State::default())
                .run(
                    wire,
                    move |tx| async move {
                        while let Some(m) = rx.recv().await {
                            tx.send(m).await.unwrap()
                        }
                        Ok(())
                    },
                    Box::pin(async move {
                        count.fetch_add(1, Ordering::SeqCst);
                        let _ = done.send(());
                        if let Some(gate) = cleanup_gate {
                            gate.await.unwrap();
                        }
                        if fail_cleanup {
                            return Err(e_runtime::RuntimeError::new(
                                RuntimeErrorKind::CleanupUnconfirmed,
                                "cleanup",
                            ));
                        }
                        Ok(())
                    }),
                    |_| Duration::from_secs(120),
                )
                .await
        });
    Session {
        worker,
        input,
        output,
        cleaned,
        reaped,
    }
}
fn agent(id: u64, request: A) -> CommandEnvelope {
    CommandEnvelope {
        operation: Id(id),
        command: R::Agent(request),
    }
}
fn prompt(text: &str) -> CommandEnvelope {
    agent(
        1,
        A::Input {
            prompt: PromptInput::text(text),
        },
    )
}
impl Session {
    async fn batch(&mut self) -> Batch {
        let ev = self.worker.recv().await.unwrap();
        let Event::Operations(b) = ev.kind else {
            panic!("{:?}", ev.kind)
        };
        assert!(b
            .facts
            .iter()
            .all(|f| f.key.is_none_or(|k| k.binding == ev.binding)));
        b
    }
    async fn bytes(&mut self, expected: &[u8]) {
        let mut b = vec![0; expected.len()];
        self.output.read_exact(&mut b).await.unwrap();
        assert_eq!(b, expected);
    }
    async fn event(&self, id: u8) {
        self.input
            .send(Incoming::Notification(vec![id], id))
            .await
            .unwrap()
    }
    async fn reply(&self, id: u8) {
        self.input.send(Incoming::Response(id, id)).await.unwrap()
    }
    async fn start(&mut self) -> Target {
        self.worker
            .command_sender()
            .try_send(prompt("start"))
            .unwrap();
        let key = self.batch().await.facts[0].key.unwrap();
        self.bytes(b"input").await;
        self.reply(1).await;
        self.event(1).await;
        assert!(matches!(
            self.batch().await.facts[0].fact,
            Fact::ReadinessChanged { revision: 1, .. }
        ));
        Target::Run(key.run.unwrap())
    }
}
#[tokio::test(start_paused = true)]
async fn a_proven_prelude_does_not_commit_the_queued_prompt_at_stop() {
    let mut s = slots();
    s.prompt = Handler {
        start: |_, mut lease, _| {
            Box::pin(async move {
                lease.exchange(frame(b"setup", 41)).await.unwrap();
                lease.stage_prompt(frame(b"prompt", 42)).await
            })
        },
        register: |h| {
            h.response(receipt);
            h.on_timeout(transfer);
            h.on_cleanup(transfer);
            h.transferable(|_, v, _| {
                let Cause::Transfer(key) = v.cause else {
                    unreachable!()
                };
                Ok(vec![Effect::Project(
                    key,
                    Fact::evidence(Event::Retrying(true)),
                )])
            });
            h.handle(7, |state, _, _| {
                state.refusal = Some(9);
                Ok(vec![Effect::RefuseReverse {
                    token: 9,
                    deadline: Instant::now() + Duration::from_secs(60),
                }])
            });
        },
    };
    s.interrupt = Handler {
        start: |_, lease, _| {
            Box::pin(async move {
                lease
                    .stage_and_transfer(Frame {
                        rpc: None,
                        ..frame(b"stop", 43)
                    })
                    .await
            })
        },
        register: |h| {
            h.on_timeout(transfer);
            h.on_cleanup(transfer);
            h.transferable(|_, v, _| {
                let Cause::Transfer(stop) = v.cause else {
                    unreachable!()
                };
                let prompt = v.foreground().unwrap();
                let step = v.step(prompt).unwrap();
                assert!(v.committed(prompt));
                if v.step_committed(step) {
                    return Ok(vec![]);
                }
                Ok(vec![Effect::Terminal(
                    stop,
                    Fact::Refused(Refusal::Unavailable {
                        reason: HoldReason::NoForeground,
                        observed_revision: 0,
                    }),
                )])
            });
        },
    };
    let mut a = session(Arc::new(Features::try_new(s).unwrap()), 1, 1, false);
    a.worker
        .command_sender()
        .try_send(prompt("queued after prelude"))
        .unwrap();
    let owner = a.batch().await.facts[0].key.unwrap();
    a.bytes(b"setup").await;
    // Stall the single writer with a two-byte control reply in a one-byte pipe.
    a.event(7).await;
    a.reply(41).await;
    assert!(matches!(
        a.batch().await.facts[0].fact.as_evidence(),
        Some(Event::Retrying(true))
    ));
    a.worker
        .command_sender()
        .try_submit(
            agent(2, A::Interrupt),
            Target::Prompt(owner.operation),
            None,
            None,
        )
        .unwrap();
    let stop = &a.batch().await.facts[0];
    assert_eq!(stop.key.unwrap().operation, Id(2));
    assert!(matches!(
        stop.fact,
        Fact::Refused(Refusal::Unavailable {
            reason: HoldReason::NoForeground,
            ..
        })
    ));
    a.bytes(b"!\x09").await;
    let prompt = &a.batch().await.facts[0];
    assert_eq!(prompt.key, Some(owner));
    assert!(matches!(prompt.fact, Fact::Refused(Refusal::Uncertain(_))));
    let mut trailing = vec![];
    a.output.read_to_end(&mut trailing).await.unwrap();
    assert!(
        trailing.is_empty(),
        "unexpected prompt or stop bytes: {trailing:?}"
    );
    assert!(a.worker.join().await.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_full_publication_sink_cannot_delay_stop_or_hide_unverified_cleanup() {
    let mut a = launch(
        Arc::new(Features::try_new(slots()).unwrap()),
        1,
        64,
        true,
        true,
        None,
    );
    let tx = a.worker.command_sender();
    tx.try_send(prompt("start")).unwrap();
    a.bytes(b"input").await;
    a.reply(1).await;
    a.event(1).await;
    for n in 0..e_runtime::COMMAND_CAPACITY {
        tx.try_send(agent(n as u64 + 2, A::Ping)).unwrap()
    }
    for n in 0..e_runtime::CONTROL_CAPACITY {
        tx.try_send(agent(
            200 + n as u64,
            A::CancelQuestions {
                request_id: "missing".into(),
            },
        ))
        .unwrap()
    }
    tx.try_interrupt(Id(300), Target::Prompt(Id(1))).unwrap();
    a.bytes(b"stop").await;
    let start = Instant::now();
    assert_eq!(
        a.worker.shutdown().await.unwrap_err().kind,
        RuntimeErrorKind::CleanupUnconfirmed
    );
    assert!(start.elapsed() <= Duration::from_secs(5));
    assert_eq!(a.cleaned.load(Ordering::SeqCst), 1);
}
#[tokio::test(start_paused = true)]
async fn stopped_compaction_wakes_on_selection_release_and_restores_under_its_own_authority() {
    let mut manifest = slots();
    manifest.compact = Feature::Supported(Handler {
        register: |h| {
            h.response(|_, v, _| {
                let Cause::Response(step) = v.cause else {
                    unreachable!()
                };
                let mut effects = vec![Effect::Prove(step)];
                if step.number == 2 {
                    effects.push(Effect::Restored(step.key));
                }
                Ok(effects)
            });
            h.handle(18, |state, v, _| {
                state.observed += 1;
                Ok(vec![Effect::Candidate(
                    v.foreground().unwrap(),
                    Settlement::Run,
                    vec![],
                )])
            });
        },
        start: |_, mut lease, _| {
            Box::pin(async move {
                lease
                    .restore_before_write(Restoration {
                        baseline: "saved".into(),
                        deadline: Instant::now() + Duration::from_secs(60),
                    })
                    .unwrap();
                lease.exchange(frame(b"override", 1)).await.unwrap();
                lease.selection_window(true).unwrap();
                lease.transition(|state| state.native_id = true).unwrap();
                lease.project(Fact::ControlAccepted).unwrap();
                lease
                    .wait_for(|state| (state.observed > 0).then_some(()))
                    .await
                    .unwrap();
                lease.wait_for_recovery().await.unwrap();
                lease.recover(frame(b"saved", 4)).await.unwrap();
                lease.finish(Fact::evidence(Event::NativeControlFinished))
            })
        },
    });
    manifest.model_get = Feature::Supported(Handler {
        register: |h| h.response(receipt),
        start: |_, mut lease, _| {
            Box::pin(async move {
                lease.exchange(frame(b"selection", 3)).await.unwrap();
                lease.finish(Fact::evidence(Event::NativeControlFinished))
            })
        },
    });
    let mut s = session(Arc::new(Features::try_new(manifest).unwrap()), 1, 64, false);
    let tx = s.worker.command_sender();
    let binding = s.worker.binding();
    let (revoker, auth) = Revoker::issue(binding, Id(1), Scope::Control);
    tx.try_submit(
        CommandEnvelope {
            operation: Id(1),
            command: R::NativeControl(e_runtime::shared_session::NativeControl::Compact {
                instructions: String::new(),
            }),
        },
        Target::BindingOnly,
        Some(auth),
        None,
    )
    .unwrap();
    let parent = s.batch().await.facts[0].key.unwrap();
    let target = Target::Run(parent.run.unwrap());
    s.bytes(b"override").await;
    s.reply(1).await;
    assert!(matches!(
        s.batch().await.facts[0].fact,
        Fact::ControlAccepted
    ));
    let (_, child) = Revoker::issue(binding, Id(3), Scope::Reconcile { owner: Id(1) });
    tx.try_submit(agent(3, A::ModelGet), target, Some(child), None)
        .unwrap();
    s.bytes(b"selection").await;
    tx.try_interrupt(Id(2), target).unwrap();
    s.bytes(b"stop").await;
    revoker.revoke();
    s.event(18).await;
    s.reply(2).await;
    assert_eq!(s.batch().await.facts[0].key.unwrap().operation, Id(2));
    s.reply(3).await;
    assert_eq!(s.batch().await.facts[0].key.unwrap().operation, Id(3));
    s.bytes(b"saved").await;
    s.reply(4).await;
    assert_eq!(s.batch().await.facts[0].key, Some(parent));
    s.worker.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_revoked_scope_cannot_write_the_second_step_or_release_a_partial_route() {
    let mut manifest = slots();
    manifest.decide_approval = Feature::Supported(Handler {
        register: |_| {},
        start: |_, lease, _| {
            Box::pin(lease.reply_once(b"deny".to_vec(), Instant::now() + Duration::from_secs(5)))
        },
    });
    manifest.model_set = Feature::Supported(Handler {
        register: |h| {
            h.response(receipt);
            h.handle(7, |_, v, _| {
                let owner = v.active(Slot::ModelSet).next().unwrap();
                Ok(vec![
                    Effect::Open(DecisionKey {
                        owner,
                        kind: DecisionKind::Tool,
                        request: "6".into(),
                    }),
                    Effect::Project(owner, Fact::evidence(Event::Retrying(true))),
                ])
            });
        },
        start: |_, mut lease, req| {
            Box::pin(async move {
                lease
                    .restore_before_write(Restoration {
                        baseline: "old".to_owned(),
                        deadline: Instant::now() + Duration::from_secs(30),
                    })
                    .unwrap();
                for (bytes, id) in [(b"model".as_slice(), 6), (b"effort".as_slice(), 7)] {
                    if let Err(e) = lease.exchange(frame(bytes, id)).await {
                        return lease.fail(e);
                    }
                }
                lease.finish(Fact::RouteConfirmed(req.0))
            })
        },
    });
    let mut a = session(Arc::new(Features::try_new(manifest).unwrap()), 1, 64, false);
    let tx = a.worker.command_sender();
    let (revoke, auth) = Revoker::issue(a.worker.binding(), Id(1), Scope::Control);
    tx.try_submit(
        agent(
            1,
            A::ModelSet {
                provider: "p".into(),
                model: "m".into(),
                reasoning_effort: Some("high".into()),
            },
        ),
        Target::BindingOnly,
        Some(auth),
        None,
    )
    .unwrap();
    a.bytes(b"model").await;
    tx.try_send(agent(
        2,
        A::Input {
            prompt: PromptInput::text("must wait"),
        },
    ))
    .unwrap();
    assert!(matches!(
        a.batch().await.facts[0].fact,
        Fact::Refused(Refusal::Unavailable {
            reason: HoldReason::RouteBusy,
            ..
        })
    ));
    a.input.send(Incoming::Reverse(vec![7], 6)).await.unwrap();
    let owner = a.batch().await.facts[0].key.unwrap();
    for (id, kind) in [(3, DecisionKind::Confirmation), (4, DecisionKind::Tool)] {
        let (_, auth) = Revoker::issue(
            owner.binding,
            Id(id),
            Scope::Decision(DecisionKey {
                owner,
                kind,
                request: "6".into(),
            }),
        );
        tx.try_submit(
            agent(
                id,
                A::DecideApproval {
                    key: e_runtime::ApprovalKey {
                        binding: owner.binding,
                        request_id: "6".into(),
                    },
                    decision: e_runtime::ApprovalDecision::Deny,
                },
            ),
            Target::BindingOnly,
            Some(auth),
            None,
        )
        .unwrap();
        if id == 3 {
            assert!(matches!(
                a.batch().await.facts[0].fact,
                Fact::Refused(Refusal::Failed(_))
            ))
        }
    }
    a.bytes(b"deny").await;
    let receipt = a.batch().await;
    assert_eq!(receipt.facts[0].key.unwrap().operation, Id(4));
    assert!(matches!(receipt.facts[0].fact, Fact::ReplyWritten));
    revoke.revoke();
    a.reply(6).await;
    assert!(matches!(
        a.batch().await.facts[0].fact,
        Fact::Refused(Refusal::Uncertain(_))
    ));
    assert_eq!(
        a.worker.join().await.unwrap_err().kind,
        RuntimeErrorKind::Uncertain
    );
    let mut bytes = vec![];
    a.output.read_to_end(&mut bytes).await.unwrap();
    assert!(bytes.is_empty());
}
#[tokio::test(start_paused = true)]
async fn lost_sink_reaps_even_a_worker_waiting_for_evidence() {
    let mut a = session(Arc::new(Features::try_new(slots()).unwrap()), 1, 64, false);
    a.start().await;
    drop(a.worker);
    let mut tail = vec![];
    a.output.read_to_end(&mut tail).await.unwrap();
    a.reaped.await.unwrap();
    assert_eq!(a.cleaned.load(Ordering::SeqCst), 1);
}
#[tokio::test(start_paused = true)]
async fn a_linked_withdrawal_settles_only_its_original_attempt_and_preserves_a_sibling_binding() {
    let mut manifest = slots();
    manifest.steering = Feature::Supported(Handler {
        register: |h| {
            h.response(receipt);
            h.transferable(transfer);
            h.on_timeout(transfer);
            h.on_cleanup(transfer);
            h.handle(8, |_, v, message| {
                assert_eq!(message, Some(&3));
                let key = v.active(Slot::Steer).next().unwrap();
                let record = e_runtime::agent::TimelineRecord {
                    sequence: None,
                    time_ms: None,
                    surface: None,
                    source_sequences: vec![],
                    fact: e_runtime::agent::TimelineFact::UserMessage {
                        text: "more".into(),
                        source_kind: None,
                        content: vec![],
                        source: Default::default(),
                    },
                };
                Ok(vec![Effect::Terminal(
                    key,
                    Fact::evidence(Event::SteerConsumed(record)),
                )])
            });
        },
        start: |_, lease, _| Box::pin(lease.stage_and_transfer(frame(b"steer", 3))),
    });
    manifest.withdrawal = Feature::Supported(Handler {
        register: |h| h.response(receipt),
        start: |_, lease, req| {
            Box::pin(async move {
                if !req.approved_group {
                    return lease.finish(Fact::ReviewRequired {
                        target: req.target,
                        group: true,
                    });
                }
                let mut lease = match lease.revoke_unwritten() {
                    Ok(done) => return done,
                    Err(lease) => lease,
                };
                if let Err(e) = lease.exchange(frame(b"cancel", 4)).await {
                    return lease.fail(e);
                }
                lease.finish(Fact::Withdrawn { target: req.target })
            })
        },
    });
    let table = Arc::new(Features::try_new(manifest).unwrap());
    let mut a = session(table.clone(), 1, 64, false);
    let mut b = session(table, 2, 64, false);
    let run = a.start().await;
    let other = b.start().await;
    for (peer, target) in [(&mut a, run), (&mut b, other)] {
        peer.worker
            .command_sender()
            .try_submit(
                agent(
                    2,
                    A::Steer {
                        prompt: PromptInput::text("more"),
                    },
                ),
                target,
                None,
                None,
            )
            .unwrap();
        peer.bytes(b"steer").await;
    }
    let tx = a.worker.command_sender();
    let withdraw = |id| CommandEnvelope {
        operation: Id(id),
        command: R::CancelSteer { target: Id(2) },
    };
    tx.try_submit(withdraw(3), run, None, None).unwrap();
    assert!(matches!(
        a.batch().await.facts[0].fact,
        Fact::ReviewRequired {
            target: Id(2),
            group: true
        }
    ));
    let (_revoke, auth) = Revoker::issue(
        a.worker.binding(),
        Id(4),
        Scope::Withdraw {
            target: Id(2),
            group: true,
        },
    );
    tx.try_submit(withdraw(4), run, Some(auth), None).unwrap();
    a.bytes(b"cancel").await;
    b.reply(3).await;
    b.input
        .send(Incoming::Notification(vec![8], 3))
        .await
        .unwrap();
    let consumed = b.batch().await;
    assert_eq!(consumed.facts[0].key.unwrap().operation, Id(2));
    assert!(matches!(
        consumed.facts[0].fact.as_evidence(),
        Some(Event::SteerConsumed(_))
    ));
    b.reply(3).await;
    a.reply(4).await;
    let end = a.batch().await;
    assert_eq!(end.facts[0].key.unwrap().operation, Id(4));
    assert!(matches!(
        end.facts[0].fact,
        Fact::Withdrawn { target: Id(2) }
    ));
    a.reply(3).await;
    for peer in [&mut a, &mut b] {
        peer.event(3).await;
        assert_eq!(peer.batch().await.facts[0].key.unwrap().operation, Id(1));
        peer.worker.shutdown().await.unwrap();
    }
}
#[tokio::test(start_paused = true)]
async fn verified_teardown_finalizes_one_indivisible_batch_before_stream_closure() {
    for (failed, shutdown) in [(false, false), (true, false), (false, true)] {
        let mut manifest = slots();
        manifest.prompt.register = |h| {
            h.handle(12, |state, v, msg| {
                state.refusal = msg.copied().map(u64::from);
                Ok(vec![Effect::Project(
                    v.foreground().unwrap(),
                    Fact::evidence(Event::Retrying(true)),
                )])
            });
            h.response(|_, v, msg| {
                let Cause::Response(step) = v.cause else {
                    panic!()
                };
                assert_eq!(msg, Some(&5));
                Ok(vec![
                    Effect::Prove(step),
                    Effect::RequireVerifiedTeardown(step.key),
                ])
            });
            h.transferable(transfer);
            h.on_timeout(transfer);
            h.on_cleanup(|_, v, _| {
                let Cause::Cleanup(key, true) = v.cause else {
                    panic!()
                };
                Ok(vec![
                    Effect::Project(
                        key,
                        Fact::evidence(Event::PromptCancelled {
                            request_id: "owned".into(),
                            session_id: "matched".into(),
                        }),
                    ),
                    Effect::Candidate(key, Settlement::CancelledBeforeAdmission, vec![]),
                    Effect::Terminal(key, Fact::evidence(Event::NativeControlFinished)),
                ])
            });
        };
        manifest.interrupt = Handler {
            register: |h| {
                h.observe(|_, v, msg| {
                    if matches!(v.cause, Cause::Response(_)) && *msg == 5 {
                        let stop = v.active(Slot::Interrupt).next().unwrap();
                        assert!(v.committed(stop));
                        return Ok(vec![
                            Effect::Prove(v.step(stop).unwrap()),
                            Effect::RequireVerifiedTeardown(stop),
                        ]);
                    }
                    Ok(vec![])
                });
                h.on_cleanup(|_, v, _| {
                    let Cause::Cleanup(key, true) = v.cause else {
                        panic!()
                    };
                    Ok(vec![Effect::Terminal(
                        key,
                        Fact::evidence(Event::NativeControlFinished),
                    )])
                });
                h.transferable(transfer);
                h.on_timeout(transfer);
            },
            start: |_, mut lease, _| {
                Box::pin(async move {
                    if let Err(e) = lease
                        .send_one_way(b"cancel".to_vec(), Instant::now() + Duration::from_secs(5))
                        .await
                    {
                        return lease.fail(e);
                    }
                    lease
                        .refuse_reverse(7, Instant::now() + Duration::from_secs(5))
                        .await
                        .unwrap();
                    lease.handoff()
                })
            },
        };
        let (release, gate) = tokio::sync::oneshot::channel();
        let mut a = launch(
            Arc::new(Features::try_new(manifest).unwrap()),
            1,
            64,
            failed,
            false,
            Some(gate),
        );
        a.worker.command_sender().try_send(prompt("start")).unwrap();
        let key = a.batch().await.facts[0].key;
        a.bytes(b"input").await;
        a.input.send(Incoming::Reverse(vec![12], 7)).await.unwrap();
        assert_eq!(a.batch().await.facts[0].key, key);
        a.worker
            .command_sender()
            .try_interrupt(Id(2), Target::Prompt(Id(1)))
            .unwrap();
        a.bytes(b"cancel").await;
        a.bytes(&[b'!', 7]).await;
        a.input.send(Incoming::Response(1, 5)).await.unwrap();
        let (unused, _) = mpsc::channel(1);
        drop(std::mem::replace(&mut a.input, unused));
        (&mut a.reaped).await.unwrap();
        assert!(matches!(
            a.worker.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        #[cfg(windows)]
        assert!(
            tokio::time::timeout(Duration::from_millis(1), a.output.read_u8())
                .await
                .is_err(),
            "stdin must remain open until job enumeration"
        );
        if shutdown {
            a.worker.request_shutdown();
        }
        release.send(()).unwrap();
        if failed || shutdown {
            assert_eq!(
                a.worker.join().await.unwrap_err().kind,
                if failed {
                    RuntimeErrorKind::CleanupUnconfirmed
                } else {
                    RuntimeErrorKind::Uncertain
                }
            );
            assert!(matches!(
                a.worker.recv().await.unwrap().kind,
                Event::Error(_)
            ));
        } else {
            let batch = a.batch().await;
            assert_eq!(a.cleaned.load(Ordering::SeqCst), 1);
            assert_eq!(batch.facts.len(), 3);
            assert!(batch.facts[..2].iter().all(|p| p.key == key));
            assert_eq!(batch.facts[2].key.unwrap().operation, Id(2));
            assert!(matches!(
                batch.facts[0].fact.as_evidence(),
                Some(Event::PromptCancelled { .. })
            ));
            assert!(matches!(
                batch.facts[1].fact.as_evidence(),
                Some(Event::NativeControlFinished)
            ));
            a.worker.join().await.unwrap();
        }
        assert!(a.worker.recv().await.is_none());
    }
}
fn timeline(fact: &Fact) -> Option<&TimelineFact> {
    match fact.as_evidence()? {
        Event::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => Some(&record.fact),
        _ => None,
    }
}

#[tokio::test(start_paused = true)]
async fn oversized_display_data_does_not_retire_a_healthy_run() {
    use e_runtime::agent::ActivityState;
    let mut features = slots();
    features.prompt.register = |h| {
        prompt_hooks(h);
        h.handle(22, |_, v, _| {
            let key = v.foreground().unwrap();
            let project = |fact| {
                Effect::Project(
                    key,
                    Fact::evidence(Event::Agent(AgentEvent::Timeline(TimelineEvent::Append(
                        TimelineRecord {
                            sequence: None,
                            time_ms: None,
                            surface: None,
                            source_sequences: vec![],
                            fact,
                        },
                    )))),
                )
            };
            let text = "甲🙂".repeat(900);
            Ok(vec![
                Effect::Candidate(key, Settlement::Run, vec![]),
                project(TimelineFact::ToolResult {
                    activity_id: "tool".into(),
                    output: "x".repeat(5000),
                    state: ActivityState::Failure,
                    output_truncated: false,
                    execution_metrics: None,
                    starts_thinking: false,
                    mutation_diff: None,
                    mutation_hunks: vec![],
                }),
                project(TimelineFact::AssistantChunk {
                    text: text.clone(),
                    reasoning: "r".repeat(6000),
                    turn: Some(1),
                    step: None,
                    usage: Some(TokenUsage::default()),
                }),
                project(TimelineFact::AssistantMessage {
                    saved_sequence: None,
                    text,
                    reasoning: String::new(),
                    content: vec![],
                    turn: Some(1),
                    step: None,
                    usage: None,
                }),
                Effect::Terminal(key, Fact::evidence(Event::NativeControlFinished)),
            ])
        });
    };
    let mut a = session(Arc::new(Features::try_new(features).unwrap()), 1, 64, false);
    a.start().await;
    a.event(22).await;
    let batch = a.batch().await;
    assert!(
        matches!(timeline(&batch.facts[0].fact), Some(TimelineFact::ToolResult { activity_id, state: ActivityState::Failure, output_truncated: true, .. }) if activity_id == "tool")
    );
    let mut body = String::new();
    let mut usages = 0;
    for p in &batch.facts[..batch.facts.len() - 2] {
        assert!(Peer::bytes(&p.fact) <= Peer::MAX_RECEIPT);
        if let Some(TimelineFact::AssistantChunk { text, usage, .. }) = timeline(&p.fact) {
            body.push_str(text);
            usages += usize::from(usage.is_some());
        }
    }
    assert_eq!(body, "甲🙂".repeat(900));
    assert_eq!(usages, 1);
    assert!(
        matches!(timeline(&batch.facts[batch.facts.len()-2].fact), Some(TimelineFact::AssistantMessage { text, .. }) if *text == body)
    );
    assert!(matches!(
        batch.facts.last().unwrap().fact.as_evidence(),
        Some(Event::NativeControlFinished)
    ));
    a.worker.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn joint_settlement_holds_the_entire_end_batch_until_both_receipts() {
    let mut a = session(Arc::new(Features::try_new(slots()).unwrap()), 1, 64, false);
    let run = a.start().await;
    let tx = a.worker.command_sender();
    tx.try_submit(
        agent(
            2,
            A::Steer {
                prompt: PromptInput::text("more"),
            },
        ),
        run,
        None,
        None,
    )
    .unwrap();
    a.bytes(b"steer").await;
    tx.try_interrupt(Id(3), run).unwrap();
    a.bytes(b"stop").await;
    a.event(6).await;
    a.reply(2).await;
    assert_eq!(a.batch().await.facts[0].key.unwrap().operation, Id(3));
    a.reply(3).await;
    let end = a.batch().await;
    assert_eq!(end.facts.len(), 2);
    assert!(end.facts.iter().all(|p| p.key.unwrap().operation == Id(1)));
    assert!(matches!(
        end.facts[0].fact.as_evidence(),
        Some(Event::Retrying(false))
    ));
    assert_eq!(a.batch().await.facts[0].key.unwrap().operation, Id(2));
    a.worker.shutdown().await.unwrap();
}
#[tokio::test(start_paused = true)]
async fn reader_evidence_survives_transfer_and_an_old_timer_cannot_release_another_attempt() {
    let mut manifest = slots();
    manifest.prompt = Handler {
        register: |h| {
            h.response(|state, v, msg| {
                state.observed += 1;
                receipt(state, v, msg)
            });
            h.on_timeout(transfer);
            h.on_cleanup(transfer);
            h.transferable(|state, v, _| {
                let Cause::Transfer(key) = v.cause else {
                    panic!()
                };
                assert_eq!(state.observed, 1);
                Ok(vec![
                    Effect::Candidate(key, Settlement::LocalInput, vec![]),
                    Effect::Terminal(key, Fact::evidence(Event::NativeControlFinished)),
                ])
            });
        },
        start: |_, mut lease, _| {
            Box::pin(async move {
                lease.exchange(frame(b"local", 9)).await.unwrap();
                lease.handoff()
            })
        },
    };
    let mut a = session(Arc::new(Features::try_new(manifest).unwrap()), 1, 64, false);
    let tx = a.worker.command_sender();
    tx.try_send(prompt("local")).unwrap();
    let key = a.batch().await.facts[0].key;
    a.bytes(b"local").await;
    a.reply(9).await;
    let end = a.batch().await;
    assert_eq!(end.facts[0].key, key);
    assert!(matches!(
        end.facts[0].fact.as_evidence(),
        Some(Event::NativeControlFinished)
    ));
    tokio::time::advance(Duration::from_secs(3600)).await;
    a.reply(9).await;
    tx.try_interrupt(Id(2), Target::Prompt(Id(1))).unwrap();
    let stale = a.batch().await;
    assert_eq!(stale.facts[0].key.unwrap().operation, Id(2));
    assert!(matches!(
        stale.facts[0].fact,
        Fact::Refused(Refusal::Unavailable {
            reason: HoldReason::NoForeground,
            ..
        })
    ));
    a.worker.shutdown().await.unwrap();
}
#[tokio::test(start_paused = true)]
async fn unsolicited_run_owns_stop_and_idle_reads_have_no_host_reply() {
    let mut manifest = slots();
    manifest.prompt.register = |h| {
        prompt_hooks(h);
        h.native_run(|_, msg| *msg == 20);
        h.handle(20, |state, v, _| {
            state.native_id = true;
            let key = v.foreground().unwrap();
            Ok(vec![Effect::Project(
                key,
                Fact::evidence(Event::CallbackInput {
                    task: "task".into(),
                    receipt: "receipt".into(),
                }),
            )])
        });
        h.handle(21, |_, _, _| Ok(vec![Effect::Maintain(7)]));
    };
    manifest.ping = Feature::Supported(Handler {
        register: |h| {
            h.maintenance(|_, _, token| Ok(frame(b"stats", token as u8)));
            h.response(receipt);
        },
        start: |_, lease, _| {
            Box::pin(async move { lease.finish(Fact::evidence(Event::NativeControlFinished)) })
        },
    });
    let mut s = session(Arc::new(Features::try_new(manifest).unwrap()), 1, 64, false);
    s.event(20).await;
    let start = s.batch().await;
    let key = start.facts[0].key.unwrap();
    assert!(matches!(start.facts[0].fact, Fact::NativeRun));
    assert_eq!(start.facts[1].key, Some(key));
    let tx = s.worker.command_sender();
    tx.try_send(prompt("conflict")).unwrap();
    assert!(matches!(
        s.batch().await.facts[0].fact,
        Fact::Refused(Refusal::Unavailable { .. })
    ));
    tx.try_interrupt(Id(2), Target::Run(key.run.unwrap()))
        .unwrap();
    s.bytes(b"stop").await;
    s.reply(2).await;
    assert_eq!(s.batch().await.facts[0].key.unwrap().operation, Id(2));
    s.event(3).await;
    assert_eq!(s.batch().await.facts[0].key, Some(key));
    s.event(21).await;
    s.bytes(b"stats").await;
    s.reply(7).await;
    s.event(20).await;
    let second = s.batch().await;
    assert!(matches!(second.facts[0].fact, Fact::NativeRun));
    assert_ne!(second.facts[0].key.unwrap().run, key.run);
    s.event(3).await;
    s.batch().await;
    s.worker.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn local_artifacts_need_live_authority_and_an_exact_single_claim() {
    let mut manifest = slots();
    manifest.prepare_branch = Feature::Supported(Handler {
        register: |h| {
            h.handle(17, |state, _, _| {
                state.observed += 1;
                Ok(vec![])
            })
        },
        start: |_, lease, _| {
            Box::pin(async move {
                if lease.key().operation == Id(1) {
                    lease.project(Fact::ControlAccepted).unwrap();
                    lease
                        .wait_for(|s| (s.observed > 0).then_some(()))
                        .await
                        .unwrap();
                }
                let (offer, cleanup) = BranchOffer::new(
                    lease.key(),
                    e_runtime::NativeContinuation {
                        backend: BackendId::Pi,
                        source_id: "source".into(),
                        resume_ref: "branch".into(),
                    },
                );
                lease.transition(|s| s.artifact = Some(cleanup)).unwrap();
                lease
                    .prepare_artifact(|key| async move {
                        assert_ne!(key.operation, Id(1), "revoked producer ran");
                        Ok(offer)
                    })
                    .await
            })
        },
    });
    let mut s = session(Arc::new(Features::try_new(manifest).unwrap()), 1, 64, false);
    for op in 1..=3 {
        let (revoker, auth) = Revoker::issue(s.worker.binding(), Id(op), Scope::Control);
        s.worker
            .command_sender()
            .try_submit(
                CommandEnvelope {
                    operation: Id(op),
                    command: R::PrepareBranch {
                        directory: ".".into(),
                        before_user: None,
                    },
                },
                Target::BindingOnly,
                Some(auth),
                None,
            )
            .unwrap();
        if op == 1 {
            assert!(matches!(
                s.batch().await.facts[0].fact,
                Fact::ControlAccepted
            ));
            revoker.revoke();
            s.event(17).await;
        }
        let batch = s.batch().await;
        let result = &batch.facts[0];
        if op == 1 {
            assert!(matches!(result.fact, Fact::Refused(Refusal::Failed(_))));
            continue;
        }
        let Fact::BranchOffered(offer) = &result.fact else {
            panic!()
        };
        let key = result.key.unwrap();
        assert!(offer
            .claim(Attempt {
                operation: Id(5),
                ..key
            })
            .is_none());
        if op == 2 {
            assert_eq!(offer.clone().claim(key).unwrap().resume_ref, "branch");
            assert!(offer.claim(key).is_none());
        } else {
            s.worker.request_shutdown();
            s.worker.join().await.unwrap();
            assert!(offer.claim(key).is_none());
            break;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn rejection_releases_without_admission_and_retry_keeps_its_first_deadline() {
    let mut manifest = slots();
    manifest.prompt.register = |h| {
        h.transferable(transfer);
        h.on_cleanup(transfer);
        h.on_timeout(transfer);
        h.response(|_, v, _| {
            let Cause::Response(step) = v.cause else {
                unreachable!()
            };
            if step.key.operation == Id(1) {
                return Ok(vec![Effect::RejectedBeforeAdmission(
                    step,
                    e_runtime::RuntimeError::new(RuntimeErrorKind::Rejected, "not accepted"),
                )]);
            }
            Ok(vec![
                Effect::Prove(step),
                Effect::Admit(step.key),
                Effect::ForegroundDeadline(step, None),
                Effect::Ready(step.key, Condition::Steering, true),
            ])
        });
        h.handle(2, |_, v, _| {
            let k = v.foreground().unwrap();
            Ok(vec![
                Effect::RetryDeadline(
                    v.step(k).unwrap(),
                    Some(Instant::now() + Duration::from_secs(10)),
                ),
                Effect::Project(k, Fact::evidence(Event::Retrying(true))),
            ])
        });
    };
    manifest.prompt.start = |_, lease, _| {
        Box::pin(async move {
            let id = lease.key().operation.0 as u8;
            lease
                .stage_prompt_until(
                    frame(b"body", id),
                    Some(Instant::now() + Duration::from_secs(5)),
                )
                .await
        })
    };
    let mut s = session(Arc::new(Features::try_new(manifest).unwrap()), 1, 64, false);
    for id in 1..=2 {
        let mut input = prompt("body");
        input.operation = Id(id);
        s.worker.command_sender().try_send(input).unwrap();
        assert!(matches!(s.batch().await.facts[0].fact, Fact::Reserved));
        s.bytes(b"body").await;
        s.reply(id as u8).await;
        let result = s.batch().await;
        assert_eq!(result.facts.len(), 1);
        assert!(matches!(
            (id, &result.facts[0].fact),
            (1, Fact::Refused(Refusal::Failed(_))) | (2, Fact::ReadinessChanged { .. })
        ));
    }
    tokio::time::advance(Duration::from_secs(3600)).await;
    for _ in 0..2 {
        s.event(2).await;
        assert!(matches!(
            s.batch().await.facts[0].fact.as_evidence(),
            Some(Event::Retrying(true))
        ));
        tokio::time::advance(Duration::from_secs(5)).await;
    }
    tokio::time::timeout(Duration::from_secs(1), s.reaped)
        .await
        .unwrap()
        .unwrap();
    assert!(s.worker.join().await.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_notification_only_run_can_outlive_its_write_and_retain_detached_evidence() {
    use e_runtime::agent::{
        ActivityState, AgentEvent, CatalogEvent, TimelineEvent, TimelineFact, TimelineRecord,
    };
    let mut manifest = slots();
    manifest.prompt = Handler {
        start: |_, lease, _| {
            Box::pin(lease.stage_prompt(Frame {
                bytes: b"run".to_vec(),
                rpc: None,
                deadline: Instant::now() + Duration::from_secs(5),
            }))
        },
        register: |h| {
            h.transferable(transfer);
            h.on_timeout(transfer);
            h.on_cleanup(transfer);
            h.handle(10, |_, v, _| {
                let prompt = v.foreground().unwrap();
                Ok(vec![
                    Effect::Prove(v.step(prompt).unwrap()),
                    Effect::Terminal(prompt, Fact::Detached),
                ])
            });
            h.handle(11, |_, v, _| {
                assert!(v.foreground().is_none());
                let record = TimelineRecord {
                    sequence: None,
                    time_ms: None,
                    surface: None,
                    source_sequences: vec![],
                    fact: TimelineFact::ToolPreparation {
                        id: "late".into(),
                        name: "tool".into(),
                        received_chars: 3,
                        state: ActivityState::Running,
                    },
                };
                Ok(vec![
                    Effect::Binding(Box::new(Event::Agent(AgentEvent::Timeline(
                        TimelineEvent::Append(record),
                    )))),
                    Effect::Binding(Box::new(Event::Agent(AgentEvent::Catalog(
                        CatalogEvent::Models {
                            providers: vec![],
                            current: None,
                        },
                    )))),
                ])
            });
            h.handle(12, |state, _, msg| {
                let token = u64::from(*msg.unwrap());
                state.refusal = Some(token);
                Ok(vec![Effect::RefuseReverse {
                    token,
                    deadline: Instant::now() + Duration::from_secs(5),
                }])
            });
        },
    };
    manifest.model_get = Feature::Supported(Handler {
        register: |h| h.response(receipt),
        start: |_, mut lease, _| {
            Box::pin(async move {
                lease.exchange(frame(b"read", 6)).await.unwrap();
                lease.finish(Fact::evidence(Event::NativeControlFinished))
            })
        },
    });
    let mut a = session(Arc::new(Features::try_new(manifest).unwrap()), 1, 64, false);
    let tx = a.worker.command_sender();
    tx.try_send(prompt("long")).unwrap();
    let key = a.batch().await.facts[0].key.unwrap();
    a.bytes(b"run").await;
    tx.try_send(agent(5, A::ModelGet)).unwrap();
    assert!(matches!(
        a.batch().await.facts[0].fact,
        Fact::Refused(Refusal::Unavailable {
            reason: HoldReason::Busy,
            ..
        })
    ));
    tokio::time::advance(Duration::from_secs(3600)).await;
    a.event(10).await;
    assert!(matches!(a.batch().await.facts[0].fact, Fact::Detached));
    a.input.send(Incoming::Reverse(vec![12], 6)).await.unwrap();
    a.bytes(&[b'!', 6]).await;
    tx.try_send(agent(2, A::ModelGet)).unwrap();
    a.bytes(b"read").await;
    a.event(11).await;
    let late = a.batch().await;
    assert_eq!(late.facts.len(), 2);
    assert!(late.facts.iter().all(|p| p.key.is_none()));
    assert!(matches!(
        late.facts[0].fact.as_evidence(),
        Some(Event::Agent(AgentEvent::Timeline(_)))
    ));
    tx.try_interrupt(Id(3), Target::Run(key.run.unwrap()))
        .unwrap();
    assert!(matches!(
        a.batch().await.facts[0].fact,
        Fact::Refused(Refusal::Unavailable {
            reason: HoldReason::NoForeground,
            ..
        })
    ));
    a.reply(6).await;
    assert_eq!(a.batch().await.facts[0].key.unwrap().operation, Id(2));
    tx.try_send(agent(
        4,
        A::Input {
            prompt: PromptInput::text("blocked"),
        },
    ))
    .unwrap();
    assert!(matches!(
        a.batch().await.facts[0].fact,
        Fact::Refused(Refusal::Unavailable {
            reason: HoldReason::Recovery,
            ..
        })
    ));
    a.worker.shutdown().await.unwrap();
    let mut extra = vec![];
    a.output.read_to_end(&mut extra).await.unwrap();
    assert!(extra.is_empty());
}

#[test]
fn invalid_graphs_fail_before_launch() {
    let mut s = slots();
    s.interrupt.register = |h| h.handle(1, receipt);
    assert!(Features::try_new(s).is_err());
    let mut s = slots();
    s.interrupt.register = |h| {
        h.on_cleanup(receipt);
        h.on_cleanup(receipt)
    };
    assert!(Features::try_new(s).is_err());
    let mut s = slots();
    s.interrupt.register = |h| h.transferable(receipt);
    assert!(Features::try_new(s).is_err());
    let mut s = slots();
    s.steering = Feature::Unsupported;
    s.withdrawal = Feature::Supported(Handler {
        register: |_| {},
        start: |_, _, _| unreachable!(),
    });
    assert!(Features::try_new(s).is_err());
}
#[tokio::test(start_paused = true)]
async fn shared_behavior_isolates_sessions_and_does_not_confuse_reverse_with_response() {
    let table = Arc::new(Features::try_new(slots()).unwrap());
    let mut a = session(table.clone(), 1, 64, false);
    let mut b = session(table, 2, 64, false);
    let run = a.start().await;
    b.start().await;
    let tx = a.worker.command_sender();
    tx.try_submit(
        agent(
            2,
            A::Steer {
                prompt: PromptInput::text("more"),
            },
        ),
        run,
        None,
        None,
    )
    .unwrap();
    a.bytes(b"steer").await;
    a.input.send(Incoming::Reverse(vec![2], 3)).await.unwrap();
    assert!(matches!(
        a.batch().await.facts[0].fact.as_evidence(),
        Some(Event::Retrying(true))
    ));
    tx.try_submit(
        CommandEnvelope {
            operation: Id(3),
            command: R::CancelSteer { target: Id(2) },
        },
        run,
        None,
        None,
    )
    .unwrap();
    let refusal = a.batch().await;
    assert_eq!(refusal.facts[0].key.unwrap().operation, Id(3));
    assert!(matches!(
        refusal.facts[0].fact,
        Fact::Refused(Refusal::Unsupported)
    ));
    b.event(3).await;
    assert!(matches!(
        b.batch().await.facts[0].fact.as_evidence(),
        Some(Event::Retrying(false))
    ));
    b.worker.shutdown().await.unwrap();
    a.reply(3).await;
    a.reply(3).await;
    let end = a.batch().await;
    assert_eq!(end.facts[0].key.unwrap().operation, Id(2));
    assert!(matches!(
        end.facts[0].fact.as_evidence(),
        Some(Event::SteerDeferred)
    ));
    a.event(3).await;
    assert!(matches!(
        a.batch().await.facts[0].fact.as_evidence(),
        Some(Event::Retrying(true))
    ));
    a.worker.shutdown().await.unwrap();
}
#[tokio::test(start_paused = true)]
async fn ingress_stop_overtakes_both_saturated_lanes_without_writing_the_prompt() {
    let mut a = session(Arc::new(Features::try_new(slots()).unwrap()), 1, 64, false);
    let tx = a.worker.command_sender();
    tx.try_send(prompt("start")).unwrap();
    for n in 1..e_runtime::COMMAND_CAPACITY {
        tx.try_send(agent(n as u64 + 1, A::Ping)).unwrap()
    }
    assert_eq!(
        tx.try_send(agent(100, A::Ping)),
        Err(e_runtime::SubmitError::Full)
    );
    for n in 0..e_runtime::CONTROL_CAPACITY {
        tx.try_send(agent(
            200 + n as u64,
            A::CancelQuestions {
                request_id: "missing".into(),
            },
        ))
        .unwrap()
    }
    tx.try_interrupt(Id(300), Target::Prompt(Id(1))).unwrap();
    let first = a.batch().await;
    assert_eq!(first.facts[0].key.unwrap().operation, Id(300));
    for _ in 0..e_runtime::COMMAND_CAPACITY + e_runtime::CONTROL_CAPACITY {
        assert!(matches!(a.batch().await.facts[0].fact, Fact::Refused(_)));
    }
    a.worker.shutdown().await.unwrap();
    let mut b = vec![];
    a.output.read_to_end(&mut b).await.unwrap();
    assert!(b.is_empty());
}
#[tokio::test(start_paused = true)]
async fn stop_waits_for_exact_native_identity_and_ack_does_not_release_the_run() {
    let mut a = session(Arc::new(Features::try_new(slots()).unwrap()), 1, 64, false);
    let tx = a.worker.command_sender();
    tx.try_send(prompt("start")).unwrap();
    a.batch().await;
    a.bytes(b"input").await;
    tx.try_interrupt(Id(2), Target::Prompt(Id(1))).unwrap();
    tx.try_send(agent(3, A::Ping)).unwrap();
    assert_eq!(a.batch().await.facts[0].key.unwrap().operation, Id(3));
    a.reply(1).await;
    a.event(1).await;
    a.batch().await;
    a.bytes(b"stop").await;
    a.reply(2).await;
    assert_eq!(a.batch().await.facts[0].key.unwrap().operation, Id(2));
    tx.try_send(agent(
        4,
        A::Input {
            prompt: PromptInput::text("next"),
        },
    ))
    .unwrap();
    assert!(matches!(
        a.batch().await.facts[0].fact,
        Fact::Refused(Refusal::Unavailable {
            reason: HoldReason::Stopping,
            ..
        })
    ));
    a.event(3).await;
    a.batch().await;
    a.worker.shutdown().await.unwrap();
}
#[tokio::test(start_paused = true)]
async fn a_partial_frame_is_not_extended_by_stop_and_cleanup_failure_survives_backpressure() {
    let mut a = session(Arc::new(Features::try_new(slots()).unwrap()), 1, 2, true);
    let tx = a.worker.command_sender();
    tx.try_send(prompt("start")).unwrap();
    a.batch().await;
    a.bytes(b"in").await;
    tx.try_interrupt(Id(2), Target::Prompt(Id(1))).unwrap();
    a.event(1).await;
    a.batch().await;
    let start = Instant::now();
    assert_eq!(
        a.worker.join().await.unwrap_err().kind,
        RuntimeErrorKind::CleanupUnconfirmed
    );
    assert!(start.elapsed() <= Duration::from_secs(9));
    let mut b = vec![];
    a.output.read_to_end(&mut b).await.unwrap();
    assert!(b"put".starts_with(&b));
    assert_eq!(a.cleaned.load(Ordering::SeqCst), 1);
}
#[tokio::test(start_paused = true)]
async fn reader_loss_panic_and_ambiguous_routes_always_reach_cleanup() {
    let table = Arc::new(Features::try_new(slots()).unwrap());
    for mode in ["panic", "late", "reader", "reducer", "ambiguous"] {
        let mut a = session(table.clone(), 1, 64, false);
        a.worker.command_sender().try_send(prompt(mode)).unwrap();
        let attempt = a.batch().await.facts[0].key.unwrap();
        if mode != "panic" {
            a.bytes(b"input").await;
            match mode {
                "late" => a.reply(1).await,
                "reader" => drop(a.input),
                "reducer" => a.event(4).await,
                _ => a
                    .input
                    .send(Incoming::Notification(vec![1, 2], 1))
                    .await
                    .unwrap(),
            }
        }
        assert!(a.worker.join().await.is_err(), "{mode}");
        assert_eq!(a.cleaned.load(Ordering::SeqCst), 1, "{mode}");
        let diagnostics = a.worker.dispatch_diagnostics();
        let fault = diagnostics.get().unwrap();
        assert_eq!(fault.binding, attempt.binding);
        assert_eq!(fault.operation, Some(attempt.operation));
        assert_eq!(fault.run, attempt.run);
        assert_eq!(fault.slot, Some(Slot::Prompt));
        let expected = match mode {
            "panic" | "late" => "workflow_panic",
            "reader" => "reader_eof",
            "reducer" => "transition_panic",
            "ambiguous" => "route_resolution",
            _ => unreachable!(),
        };
        assert_eq!(fault.stage, expected, "{mode}");
    }
}
