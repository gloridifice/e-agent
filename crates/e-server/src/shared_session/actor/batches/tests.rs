use super::*;
use crate::storage::{
    CallbackIdentity, CallbackPolicy, ReturnMode, TaskAdmission, TaskChildState::*,
    TaskDeliveryState::*,
};
use e_runtime::{
    operation::{Condition, RunKey},
    DispatchEndpoint, ObservationLink,
};

async fn attach(
    actor: &mut Actor,
    backend: BackendId,
    native: Option<e_runtime::NativeContinuation>,
) -> anyhow::Result<DispatchEndpoint> {
    let (log, _) = LiveTranscript::attach(
        actor.lease.clone().unwrap(),
        backend,
        &AttachedSession {
            id: "native".into(),
            status: AgentStatus::Idle,
            protocol_version: None,
            max_frame_bytes: None,
            provider: None,
            model: None,
            mode: None,
            title: None,
            workspace: None,
        },
        native,
        "test".into(),
        None,
        None,
    )
    .await?;
    let binding = actor.allocate_binding()?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let worker = e_runtime::spawn_dispatch_runtime(binding, |endpoint| async move {
        let mut shutdown = endpoint.shutdown.clone();
        let _ = tx.send(endpoint);
        let _ = shutdown.wait_for(|stop| *stop).await;
        Ok(())
    });
    actor.log = Some(log);
    actor.bindings.install(worker, None).await?;
    actor.publish_confirmed_route(route(backend), None)?;
    let bridge = crate::delegation::Bridge::shared_mcp(backend, false, false).await?;
    actor.tasks.bridge = Some((binding, bridge));
    actor.refresh_returns().await?;
    Ok(rx.await?)
}

fn route(backend: BackendId) -> Route {
    Route {
        backend,
        model: None,
    }
}

async fn submit(actor: &mut Actor, backend: BackendId, text: &str) -> anyhow::Result<()> {
    actor
        .submit_ordinary(
            Some((7, actor.subscriptions.generation())),
            text.into(),
            route(backend),
            PromptDelivery::AfterTurn,
        )
        .await
}

async fn observe(
    actor: &mut Actor,
    operation: OperationId,
    run: Option<RunKey>,
    facts: Vec<Fact>,
) -> anyhow::Result<()> {
    let binding = actor.binding().unwrap();
    let key = Some(Attempt {
        binding,
        operation,
        run,
    });
    let facts = facts
        .into_iter()
        .map(|fact| Projection { key, fact })
        .collect();
    actor
        .native(RuntimeEvent {
            binding,
            operation: None,
            kind: RuntimeEventKind::Operations(Batch {
                sequence: actor.batch_sequence + 1,
                facts,
            }),
        })
        .await
}

pub(in crate::shared_session::actor) async fn start_run(
    actor: &mut Actor,
    peer: &mut DispatchEndpoint,
) -> anyhow::Result<RunKey> {
    actor.steering = true;
    submit(actor, BackendId::Codex, "start").await?;
    actor.dispatch_queued().await?;
    let prompt = peer.ports.ordinary.try_recv()?.envelope.operation;
    let run = RunKey(1);
    let interaction =
        |event| Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Interaction(event)));
    let facts = vec![
        Fact::Reserved,
        interaction(InteractionEvent::PromptDispatched {
            request_id: "start".into(),
            session_id: "native".into(),
            record_id: None,
        }),
        interaction(InteractionEvent::PromptAdmission {
            request_id: "start".into(),
            session_id: "native".into(),
            expects_run: true,
        }),
        Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Session(
            SessionEvent::Status(AgentStatus::Running),
        ))),
        Fact::ReadinessChanged {
            condition: Condition::Steering,
            revision: 1,
            ready: true,
        },
    ];
    observe(actor, prompt, Some(run), facts).await?;
    Ok(run)
}

#[tokio::test]
async fn native_seal_requires_a_completed_run_and_can_follow_its_receipt() -> anyhow::Result<()> {
    use e_runtime::agent::{TimelineEvent, TimelineFact, TimelineRecord};
    let timeline = |fact| {
        Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Timeline(
            TimelineEvent::Append(TimelineRecord {
                sequence: None,
                time_ms: None,
                surface: None,
                source_sequences: Vec::new(),
                fact,
            }),
        )))
    };
    let seal = [7; 32];
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case {
        Inline,
        Incomplete,
        Duplicate,
        Deferred,
        Superseded,
        Compacting,
    }
    for case in [
        Case::Inline,
        Case::Incomplete,
        Case::Duplicate,
        Case::Deferred,
        Case::Superseded,
        Case::Compacting,
    ] {
        let root = tempfile::tempdir()?;
        let mut actor = Actor::open(
            Store::open(Some(root.path().join("state"))).await?,
            ConversationId::random()?,
            1,
            Some(activation::New {
                project_approval: None,
                backend: BackendId::Codex,
                cwd: Some(root.path().into()),
                executable: None,
                route: None,
            }),
            Default::default(),
            Weak::new(),
        )
        .await?;
        actor.reserve_lease().await?;
        let mut peer = attach(
            &mut actor,
            BackendId::Codex,
            Some(e_runtime::NativeContinuation {
                backend: BackendId::Codex,
                resume_ref: "native".into(),
                source_id: "native".into(),
            }),
        )
        .await?;
        let run = start_run(&mut actor, &mut peer).await?;
        let operation = actor.scheduler.foreground().unwrap().operation;
        let mut facts = vec![timeline(TimelineFact::TurnEnd {
            reason: Some("completed".into()),
            error_message: None,
            error_code: None,
        })];
        if case != Case::Incomplete {
            facts.push(timeline(TimelineFact::RunFinished));
        }
        facts.push(Fact::evidence(RuntimeEventKind::Agent(
            AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                request_id: "start".into(),
                session_id: "native".into(),
                confirmed: true,
            }),
        )));
        let deferred = matches!(case, Case::Deferred | Case::Superseded | Case::Compacting);
        if !deferred {
            facts.push(Fact::evidence(RuntimeEventKind::NativeContextSeal(seal)));
        }
        if case == Case::Duplicate {
            facts.push(Fact::evidence(RuntimeEventKind::NativeContextSeal(seal)));
        }
        observe(&mut actor, operation, Some(run), facts).await?;
        let binding = actor.log.as_ref().unwrap().task_parent().0;
        let lease = actor.lease.clone().unwrap();
        assert!(lease.unsettled(None).await?.is_empty());
        if deferred {
            assert!(lease.native_context_seal(binding.clone()).await?.is_none());
            if case == Case::Superseded {
                submit(&mut actor, BackendId::Codex, "next").await?;
                actor.dispatch_queued().await?;
                assert_ne!(
                    peer.ports.ordinary.try_recv()?.envelope.operation,
                    operation
                );
            } else if case == Case::Compacting {
                let (tx, _rx) = mpsc::channel(16);
                actor.subscriptions.register(7, None, None, tx, None);
                actor.subscriptions.take_control(7)?;
                actor
                    .native_control(
                        (7, actor.subscriptions.generation()),
                        2,
                        e_runtime::shared_session::NativeControl::Compact {
                            instructions: String::new(),
                        },
                    )
                    .await?;
                assert!(matches!(
                    peer.ports.ordinary.try_recv()?.envelope.command,
                    RuntimeCommand::NativeControl(
                        e_runtime::shared_session::NativeControl::Compact { .. }
                    )
                ));
            }
            for op in [OperationId(operation.0 + 100), operation] {
                assert!(lease.native_context_seal(binding.clone()).await?.is_none());
                Box::pin(actor.native(RuntimeEvent {
                    binding: actor.binding().unwrap(),
                    operation: Some(op),
                    kind: RuntimeEventKind::NativeContextSeal(seal),
                }))
                .await?;
            }
        }
        assert_eq!(
            lease.native_context_seal(binding).await?,
            matches!(case, Case::Inline | Case::Deferred).then_some(seal),
            "{case:?}",
        );
    }
    Ok(())
}

fn non_write() -> Fact {
    Fact::Refused(Refusal::Unavailable {
        reason: HoldReason::Recovery,
        observed_revision: 0,
    })
}

struct Flight {
    actor: Actor,
    lease: Conversation,
    peer: DispatchEndpoint,
    task: TaskId,
    operation: OperationId,
    run: Option<RunKey>,
    _root: tempfile::TempDir,
}

async fn completed_child(actor: &Actor) -> anyhow::Result<TaskId> {
    let lease = actor.lease.as_ref().unwrap();
    let task = TaskId::random()?;
    let (parent_binding, parent_run) = actor.log.as_ref().unwrap().task_parent();
    lease
        .queue_task(TaskAdmission {
            id: task.clone(),
            parent_binding,
            parent_run,
            parent_epoch: actor.tasks.bridge.as_ref().unwrap().1.task_epoch() as i64,
            callback: CallbackPolicy::Portable(CallbackIdentity {
                label: "check".into(),
                backend: "pi".into(),
                model: None,
                branch: None,
            }),
            target_agent: "pi".into(),
            prompt_summary: "check".into(),
            workspace: actor.cwd.clone(),
        })
        .await?;
    lease
        .transition_task_child(task.clone(), Queued, Running, None, None)
        .await?;
    lease
        .transition_task_child(task.clone(), Running, Completed, Some("ok".into()), None)
        .await?;
    Ok(task)
}

async fn in_flight(mode: ReturnMode) -> anyhow::Result<Flight> {
    let root = tempfile::tempdir()?;
    let mut actor = Actor::open(
        Store::open(Some(root.path().join("state"))).await?,
        ConversationId::random()?,
        1,
        Some(activation::New {
            project_approval: None,
            backend: BackendId::Codex,
            cwd: Some(root.path().into()),
            executable: None,
            route: None,
        }),
        Default::default(),
        Weak::new(),
    )
    .await?;
    actor.reserve_lease().await?;
    let lease = actor.lease.clone().unwrap();
    let mut peer = attach(&mut actor, BackendId::Codex, None).await?;
    let run = if mode == ReturnMode::Steer {
        Some(start_run(&mut actor, &mut peer).await?)
    } else {
        None
    };
    let task = completed_child(&actor).await?;
    if mode == ReturnMode::Input {
        actor.restore_returns().await?;
        actor.set_callbacks_paused(true)?;
        submit(&mut actor, BackendId::Codex, "summarize").await?;
        submit(&mut actor, BackendId::Codex, "later").await?;
        actor.dispatch_queued().await?;
    } else {
        actor.refresh_returns().await?;
        actor.offer_task_result().await?;
    }
    let attempt = peer.ports.ordinary.try_recv()?.envelope;
    let prompt = match attempt.command {
        RuntimeCommand::Agent(AgentRequest::Steer { prompt }) if mode == ReturnMode::Steer => {
            prompt
        }
        RuntimeCommand::Agent(AgentRequest::Input { prompt }) if mode != ReturnMode::Steer => {
            prompt
        }
        _ => panic!("wrong delivery mode"),
    };
    assert!(prompt.plain_text().unwrap().contains(task.as_str()));
    assert_eq!(
        lease.task(task.clone()).await?.unwrap().delivery_state,
        Delivered
    );
    peer.events.report_link(ObservationLink::Recovering {
        episode: 1,
        attempt: 1,
        limit: 3,
    });
    Ok(Flight {
        actor,
        lease,
        peer,
        task,
        operation: attempt.operation,
        run,
        _root: root,
    })
}

impl Flight {
    async fn refuse_offline(&mut self, fact: Fact) -> anyhow::Result<rusqlite::Connection> {
        let db = rusqlite::Connection::open(self.actor.store.root.join("history.sqlite3"))?;
        db.execute_batch(
            "CREATE TRIGGER fail_release BEFORE UPDATE OF delivery_state ON app_tasks
            WHEN OLD.delivery_state='Delivered' AND NEW.delivery_state='Pending'
            BEGIN SELECT RAISE(ABORT,'offline'); END;
            CREATE TRIGGER fail_rejection BEFORE UPDATE OF state ON deliveries
            BEGIN SELECT RAISE(ABORT,'offline'); END;",
        )?;
        observe(&mut self.actor, self.operation, self.run, vec![fact]).await?;
        self.actor.offer_task_result().await?;
        assert_eq!(
            self.lease
                .task(self.task.clone())
                .await?
                .unwrap()
                .delivery_state,
            Delivered
        );
        assert!(self
            .actor
            .discard_queued_callback(self.task.as_str())
            .await
            .is_err());
        Ok(db)
    }

    async fn refuse(&mut self, fact: Fact) -> anyhow::Result<()> {
        observe(&mut self.actor, self.operation, self.run, vec![fact]).await?;
        self.actor.offer_task_result().await?;
        self.actor.dispatch_queued().await?;
        assert!(self.peer.ports.ordinary.is_empty());
        assert_eq!(
            self.lease
                .task(self.task.clone())
                .await?
                .unwrap()
                .delivery_state,
            Pending
        );
        Ok(())
    }

    async fn switch(&mut self, portable: bool) -> anyhow::Result<()> {
        self.actor.retire("link lost").await;
        submit(&mut self.actor, BackendId::Dsh, "only summarize").await?;
        self.peer = attach(&mut self.actor, BackendId::Dsh, None).await?;
        self.actor.dispatch_queued().await?;
        let fresh = self.peer.ports.ordinary.try_recv()?.envelope;
        let RuntimeCommand::Agent(AgentRequest::Input { prompt }) = fresh.command else {
            panic!("expected ordinary input")
        };
        let wire = prompt.plain_text().unwrap();
        assert!(wire.starts_with("only summarize"));
        assert_eq!(
            wire.matches(self.task.as_str()).count(),
            usize::from(portable)
        );
        assert_eq!(
            self.lease
                .task(self.task.clone())
                .await?
                .unwrap()
                .delivery_state,
            if portable { Delivered } else { Unreconciled }
        );
        self.actor.stop_worker().await;
        Ok(())
    }
}

#[tokio::test]
async fn unwritten_combined_input_keeps_the_queue_and_returns() -> anyhow::Result<()> {
    let mut f = in_flight(ReturnMode::Input).await?;
    f.refuse(non_write()).await?;
    assert!(f.actor.tasks.callbacks_paused);
    assert_eq!(f.actor.tasks.snapshot()[0].task, f.task.as_str());
    let queue = f.actor.submission_projection();
    assert_eq!(
        queue.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
        ["summarize", "later"]
    );
    f.switch(true).await
}

#[tokio::test]
async fn stop_all_suppression_wins_over_a_late_non_write() -> anyhow::Result<()> {
    let mut f = in_flight(ReturnMode::Input).await?;
    f.actor.stop_children().await?;
    observe(&mut f.actor, f.operation, None, vec![non_write()]).await?;
    assert!(f.actor.tasks.snapshot().is_empty());
    assert!(f
        .lease
        .task(f.task)
        .await?
        .unwrap()
        .dismissed_unix_ms
        .is_some());
    f.actor.stop_worker().await;
    Ok(())
}

#[tokio::test]
async fn unwritten_idle_callback_can_follow_the_user() -> anyhow::Result<()> {
    let mut f = in_flight(ReturnMode::Idle).await?;
    f.refuse(non_write()).await?;
    f.switch(true).await
}

#[tokio::test]
async fn callback_release_survives_a_local_write_failure_without_widening_scope(
) -> anyhow::Result<()> {
    for (mode, fact, portable) in [
        (ReturnMode::Input, non_write(), true),
        (ReturnMode::Idle, non_write(), true),
        (ReturnMode::Steer, non_write(), true),
        (
            ReturnMode::Steer,
            Fact::evidence(RuntimeEventKind::SteerDeferred),
            false,
        ),
    ] {
        let mut f = in_flight(mode).await?;
        let db = f.refuse_offline(fact).await?;
        db.execute_batch("DROP TRIGGER fail_release; DROP TRIGGER fail_rejection")?;
        f.actor.offer_task_result().await?;
        if mode != ReturnMode::Steer {
            assert!(f.lease.unsettled(None).await?.is_empty());
        }
        assert_eq!(
            f.lease.task(f.task.clone()).await?.unwrap().delivery_state,
            Pending
        );
        assert!(f.peer.ports.ordinary.is_empty() && f.peer.ports.stop.is_empty());
        f.switch(portable).await?;
    }
    Ok(())
}

#[tokio::test]
async fn pending_release_survives_retirement_but_stop_all_wins() -> anyhow::Result<()> {
    for stop in [true, false] {
        let mut f = in_flight(ReturnMode::Idle).await?;
        let db = f.refuse_offline(non_write()).await?;
        if stop {
            f.actor.stop_children().await?;
        } else {
            f.actor.retire("link lost").await;
        }
        db.execute_batch("DROP TRIGGER fail_release; DROP TRIGGER fail_rejection")?;
        f.actor.offer_task_result().await?;
        let row = f.lease.task(f.task).await?.unwrap();
        assert_eq!(
            row.delivery_state,
            if stop { Unreconciled } else { Pending }
        );
        assert_eq!(row.dismissed_unix_ms.is_some(), stop);
        assert!(f.peer.ports.ordinary.is_empty());
        f.actor.stop_worker().await;
    }
    Ok(())
}

#[tokio::test]
async fn repair_overtaking_an_idle_non_write_allows_one_fresh_offer() -> anyhow::Result<()> {
    let mut f = in_flight(ReturnMode::Idle).await?;
    let sibling = completed_child(&f.actor).await?;
    f.peer.events.report_link(ObservationLink::Restored);
    observe(&mut f.actor, f.operation, None, vec![non_write()]).await?;
    f.actor.offer_task_result().await?;
    f.actor.offer_task_result().await?;
    let next = f.peer.ports.ordinary.try_recv()?.envelope;
    assert_ne!(next.operation, f.operation);
    let RuntimeCommand::Agent(AgentRequest::Input { prompt }) = next.command else {
        panic!("expected a fresh callback")
    };
    let wire = prompt.plain_text().unwrap();
    assert_eq!(wire.matches(f.task.as_str()).count(), 1);
    assert_eq!(wire.matches(sibling.as_str()).count(), 1);
    assert!(f.peer.ports.ordinary.is_empty());
    let later = completed_child(&f.actor).await?;
    f.actor.refresh_returns().await?;

    // A negative native reply to the fresh offer is not another non-write.
    let rejected = e_runtime::RuntimeError::new(RuntimeErrorKind::Rejected, "native rejection");
    observe(
        &mut f.actor,
        next.operation,
        Some(RunKey(1)),
        vec![Fact::Reserved, Fact::Refused(Refusal::Failed(rejected))],
    )
    .await?;
    assert_eq!(
        f.lease.task(f.task.clone()).await?.unwrap().delivery_state,
        Unreconciled
    );
    f.actor.offer_task_result().await?;
    assert!(
        f.peer.ports.ordinary.is_empty(),
        "a rejected callback woke the next result"
    );
    submit(&mut f.actor, BackendId::Codex, "summarize").await?;
    f.actor.dispatch_queued().await?;
    let RuntimeCommand::Agent(AgentRequest::Input { prompt }) =
        f.peer.ports.ordinary.try_recv()?.envelope.command
    else {
        panic!("expected ordinary input")
    };
    let wire = prompt.plain_text().unwrap();
    assert!(wire.starts_with("summarize") && !wire.contains(f.task.as_str()));
    assert!(!wire.contains(sibling.as_str()));
    assert_eq!(
        f.lease.task(sibling).await?.unwrap().delivery_state,
        Unreconciled
    );
    assert_eq!(wire.matches(later.as_str()).count(), 1);
    f.actor.stop_worker().await;
    Ok(())
}

#[tokio::test]
async fn only_an_unwritten_steer_can_follow_the_user() -> anyhow::Result<()> {
    for (fact, portable) in [
        (Fact::evidence(RuntimeEventKind::SteerDeferred), false),
        (non_write(), true),
    ] {
        let mut f = in_flight(ReturnMode::Steer).await?;
        if portable {
            let parent = f.actor.scheduler.foreground().unwrap().operation;
            observe(&mut f.actor, parent, f.run, vec![Fact::Detached]).await?;
            observe(
                &mut f.actor,
                f.operation,
                Some(RunKey(99)),
                vec![non_write()],
            )
            .await?;
            assert_eq!(
                f.lease.task(f.task.clone()).await?.unwrap().delivery_state,
                Delivered
            );
        }
        f.refuse(fact).await?;
        f.switch(portable).await?;
    }
    Ok(())
}
