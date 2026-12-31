use super::super::{AttachedSession, LiveTranscript, ServerMessage};
use super::*;
use crate::storage::{
    ConversationId, Store, TaskAdmission, TaskChildState::*, TaskDeliveryState::*,
};
use e_runtime::agent::timeline::TimelineRecord;
use e_runtime::operation::{Attempt, Batch, Fact, Projection, RunKey};
use e_runtime::{
    DispatchEndpoint, ObservationLink, RuntimeCommand, RuntimeEvent, RuntimeEventKind,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::{timeout, Duration},
};

async fn attached(
    temp: &tempfile::TempDir,
    backend: BackendId,
) -> anyhow::Result<(Actor, Binding)> {
    let store = Store::open(Some(temp.path().join("state"))).await?;
    let mut actor = Actor::open(
        store,
        ConversationId::random()?,
        1,
        Some(activation::New {
            project_approval: None,
            backend,
            cwd: Some(temp.path().into()),
            executable: None,
            route: None,
        }),
        Default::default(),
        Default::default(),
    )
    .await?;
    actor.reserve_lease().await?;
    let lease = actor.lease.clone().unwrap();
    let binding = actor.allocate_binding()?;
    let (log, _) = LiveTranscript::attach(
        lease,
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
        None,
        "test".into(),
        None,
        None,
    )
    .await?;
    actor.log = Some(log);
    Ok((actor, binding))
}

async fn ready_callback(
    temp: &tempfile::TempDir,
    backend: BackendId,
) -> anyhow::Result<(Actor, TaskId, DispatchEndpoint, rusqlite::Connection)> {
    let (mut actor, binding) = attached(temp, backend).await?;
    let (send, peer) = oneshot::channel();
    let (idle, idle_rx) = watch::channel(true);
    let worker = e_runtime::spawn_dispatch_runtime(binding, |endpoint| async move {
        let _idle = idle;
        let mut shutdown = endpoint.shutdown.clone();
        let _ = send.send(endpoint);
        let _ = shutdown.wait_for(|stop| *stop).await;
        Ok(())
    });
    actor
        .bindings
        .install(worker, (backend == BackendId::Pi).then_some(idle_rx))
        .await?;
    let bridge = if backend == BackendId::Pi {
        Bridge::shared_pi(false, false).await?
    } else {
        Bridge::shared_mcp(backend, false, false).await?
    };
    actor.tasks.bridge = Some((binding, bridge));
    let task = child(&mut actor, BackendId::Pi, Some("done")).await?;
    let db = rusqlite::Connection::open(actor.store.root.join("history.sqlite3"))?;
    Ok((actor, task, peer.await?, db))
}

mod queued;

async fn child(
    actor: &mut Actor,
    backend: BackendId,
    result: Option<&str>,
) -> anyhow::Result<TaskId> {
    let parent = actor.task_parent()?;
    let lease = actor.lease.as_ref().unwrap();
    let task = TaskId::random()?;
    lease
        .queue_task(TaskAdmission {
            callback: actor.callback_policy("worker", backend, None, None),
            id: task.clone(),
            parent_binding: parent.binding,
            parent_epoch: parent.epoch as i64,
            parent_run: Some(RunId::random()?),
            target_agent: backend.name().into(),
            prompt_summary: "check".into(),
            workspace: actor.cwd.clone(),
        })
        .await?;
    lease
        .transition_task_child(task.clone(), Queued, Running, None, None)
        .await?;
    if let Some(result) = result {
        lease
            .transition_task_child(task.clone(), Running, Completed, Some(result.into()), None)
            .await?;
    }
    actor.tasks.started = true;
    actor.tasks.displays.rows.push(ChildTaskStatus {
        task: task.as_str().into(),
        label: "worker".into(),
        backend,
        model: None,
        worktree_branch: None,
        command_log: None,
        watch_target: None,
        command: false,
        retrying: false,
        started_unix_ms: 1,
        finished_unix_ms: result.map(|_| 2),
    });
    actor.refresh_returns().await?;
    Ok(task)
}

const REJECT_CONSUMPTION: &str =
    "CREATE TRIGGER fail_write BEFORE UPDATE OF delivery_state ON app_tasks
    WHEN OLD.delivery_state='Delivered' AND NEW.delivery_state='Consumed'
    BEGIN SELECT RAISE(ABORT,'receipt unavailable'); END;";

fn timeline(fact: TimelineFact) -> AgentEvent {
    AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
        sequence: None,
        time_ms: None,
        surface: None,
        source_sequences: Vec::new(),
        fact,
    }))
}

fn codex_callback_batch(binding: Binding, operation: OperationId) -> Batch {
    let owner = Attempt {
        binding,
        operation,
        run: Some(RunKey(1)),
    };
    let fact = |event| Fact::evidence(RuntimeEventKind::Agent(event));
    let facts = [
        Fact::Reserved,
        fact(AgentEvent::Interaction(
            InteractionEvent::PromptDispatched {
                session_id: "native".into(),
                request_id: "callback".into(),
                record_id: None,
            },
        )),
        fact(AgentEvent::Interaction(InteractionEvent::PromptAdmission {
            session_id: "native".into(),
            request_id: "callback".into(),
            expects_run: true,
        })),
        fact(timeline(TimelineFact::TurnEnd {
            reason: Some("completed".into()),
            error_message: None,
            error_code: None,
        })),
        fact(AgentEvent::Interaction(
            InteractionEvent::PromptSettlement {
                session_id: "native".into(),
                request_id: "callback".into(),
                confirmed: true,
            },
        )),
    ];
    Batch {
        sequence: 1,
        facts: facts
            .into_iter()
            .map(|fact| Projection {
                key: Some(owner),
                fact,
            })
            .collect(),
    }
}

async fn recover_callback_write(
    fault: &str,
    expected: crate::storage::TaskDeliveryState,
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut actor, task, peer, db) = ready_callback(&temp, BackendId::Codex).await?;
    let mut ports = peer.ports;
    let (out, mut live) = mpsc::channel(32);
    actor.join(7, None, None, None, out).await?;
    actor.offer_task_result().await?;
    let sent = ports.ordinary.try_recv()?.envelope;
    assert!(
        matches!(sent.command, RuntimeCommand::Agent(AgentRequest::Input { prompt })
        if prompt.plain_text().unwrap().contains(task.as_str()))
    );
    let binding = actor.binding().unwrap();
    db.execute_batch(fault)?;
    actor
        .native(RuntimeEvent {
            binding,
            operation: None,
            kind: RuntimeEventKind::Operations(codex_callback_batch(binding, sent.operation)),
        })
        .await?;
    let lease = actor.lease.clone().unwrap();
    assert!(lease.unsettled(None).await?.is_empty());
    assert_eq!(
        lease.task(task.clone()).await?.unwrap().delivery_state,
        expected
    );
    assert!(actor.tasks.active_callback().is_none());
    let mut entries = 0;
    while let Ok(frame) = live.try_recv() {
        if let ServerMessage::Update {
            update: Update::CallbackEntered(rows),
            ..
        } = frame.as_ref()
        {
            assert!(matches!(rows.as_slice(), [row] if row.task == task.as_str()));
            entries += 1;
        }
    }
    assert_eq!(entries, 1, "local history failure must not hide entry");
    db.execute_batch("DROP TRIGGER fail_write")?;
    actor
        .native(RuntimeEvent {
            binding,
            operation: None,
            kind: RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Status(
                AgentStatus::Idle,
            ))),
        })
        .await?;
    actor.offer_task_result().await?;
    assert_eq!(
        lease.task(task.clone()).await?.unwrap().delivery_state,
        Consumed
    );
    while let Ok(frame) = live.try_recv() {
        assert!(!matches!(
            frame.as_ref(),
            ServerMessage::Update {
                update: Update::CallbackEntered(_),
                ..
            }
        ));
    }
    assert!(ports.ordinary.is_empty() && ports.stop.is_empty());
    assert_eq!(actor.binding(), Some(binding));
    let (store, id) = (actor.store.clone(), actor.id.clone());
    actor.stop_worker().await;
    drop(lease);
    drop(actor);
    let reopened = Actor::open(store, id, 2, None, Default::default(), Default::default()).await?;
    let lease = reopened.lease.as_ref().unwrap();
    assert_eq!(
        lease.task(task.clone()).await?.unwrap().delivery_state,
        Consumed
    );
    let (history, _) = super::super::page(Some(lease), None).await?;
    let ServerMessage::History { entries, .. } = history.as_ref() else {
        unreachable!()
    };
    use e_runtime::shared_session::HistoryFact;
    assert!(
        matches!(entries.as_slice(), [batch, notice] if
        matches!(&batch.fact, HistoryFact::CallbackBatch(rows) if rows.len() == 1 && rows[0].task == task.as_str())
        && matches!(notice.fact, HistoryFact::CallbackSilent)),
        "{}",
        serde_json::to_string(entries)?
    );
    Ok(())
}

#[tokio::test]
async fn callback_write_retries_only_the_confirmed_ledger_transition() -> anyhow::Result<()> {
    recover_callback_write(REJECT_CONSUMPTION, Delivered).await
}

#[tokio::test]
async fn callback_write_keeps_live_entry_and_repairs_history_in_order() -> anyhow::Result<()> {
    recover_callback_write(
        "CREATE TRIGGER fail_write BEFORE INSERT ON records
        WHEN json_extract(NEW.body,'$.kind')='callback_batch'
        BEGIN SELECT RAISE(ABORT,'batch unavailable'); END;",
        Consumed,
    )
    .await
}

async fn send_pi(actor: &mut Actor, text: &str) -> anyhow::Result<()> {
    actor
        .submit_ordinary(
            Some((7, actor.subscriptions.generation())),
            text.into(),
            Route {
                backend: BackendId::Pi,
                model: None,
            },
            e_runtime::prompt_queue::PromptDelivery::AfterTurn,
        )
        .await?;
    actor.dispatch_queued().await
}

async fn pi_request(actor: &mut Actor, action: Action) -> oneshot::Receiver<Response> {
    let (reply, response) = oneshot::channel();
    let request = Request {
        caller: Caller::Pi {
            session_id: "native".into(),
        },
        action,
        reply,
    };
    actor
        .bridge_request(actor.binding().unwrap(), request)
        .await;
    response
}

async fn offer_pi(
    actor: &mut Actor,
    db: &rusqlite::Connection,
    task: &TaskId,
) -> anyhow::Result<String> {
    let mut offered = pi_request(actor, Action::Receive).await;
    actor.offer_task_result().await?;
    offered.try_recv()?;
    Ok(callback_attempt(db, task)?)
}

#[tokio::test]
async fn idle_pi_expiry_holds_unsent_results_for_the_next_user_input() -> anyhow::Result<()> {
    for settled in [false, true] {
        let temp = tempfile::tempdir()?;
        let (mut actor, first, mut peer, db) = ready_callback(&temp, BackendId::Pi).await?;
        let sibling = child(&mut actor, BackendId::Codex, Some("second")).await?;
        let lease = actor.lease.clone().unwrap();
        let (out, _live) = mpsc::channel(32);
        actor.join(7, None, None, None, out).await?;
        let receipt = offer_pi(&mut actor, &db, &first).await?;
        assert_eq!(callback_attempt(&db, &sibling)?, receipt);
        let later = child(&mut actor, BackendId::Pi, Some("later")).await?;
        let mut next = pi_request(&mut actor, Action::Receive).await;
        if settled {
            actor.tasks.coordinator.start_pi_followup();
            actor.observe_pi_callback(first.as_str(), &receipt).await?;
            pi_request(&mut actor, fixture_command("child-return"))
                .await
                .try_recv()?;
            assert_eq!(
                lease.active_commands().await?,
                0,
                "child batch granted command access"
            );
            actor.settle_pi_callback().await?;
        }
        tokio::time::pause();
        let progress = timeout(Duration::from_secs(61), actor.tasks.coordinator.next(None)).await?;
        tokio::time::resume();
        assert!(matches!(progress, Progress::ReceiptExpired));
        actor.task_progress(progress).await?;
        actor.offer_task_result().await?;
        assert!(peer.ports.ordinary.is_empty());
        assert!(
            matches!(next.try_recv(), Err(oneshot::error::TryRecvError::Empty)),
            "an expired idle handoff must not wake Pi for a second result"
        );
        assert_eq!(
            lease.task(later.clone()).await?.unwrap().delivery_state,
            Pending
        );
        send_pi(&mut actor, "only summarize").await?;
        let RuntimeCommand::Agent(AgentRequest::Input { prompt }) =
            peer.ports.ordinary.try_recv()?.envelope.command
        else {
            panic!("expected direct input")
        };
        let wire = prompt.plain_text().unwrap();
        assert!(wire.starts_with("only summarize") && !wire.contains(first.as_str()));
        assert!(!wire.contains(sibling.as_str()));
        assert_eq!(
            lease.task(sibling).await?.unwrap().delivery_state,
            Unreconciled
        );
        assert_eq!(wire.matches(later.as_str()).count(), 1);
        assert!(peer.ports.ordinary.is_empty());
        assert_eq!(
            lease.task(first).await?.unwrap().delivery_state,
            Unreconciled
        );
        actor.stop_worker().await;
    }
    Ok(())
}

const REJECT_CLAIM: &str = "CREATE TRIGGER fail_write BEFORE UPDATE OF delivery_state ON app_tasks
    WHEN OLD.delivery_state='Pending' AND NEW.delivery_state='Delivered'
    BEGIN SELECT RAISE(ABORT,'reservation unavailable'); END;";

async fn automatic_offer_after_fault(
    backend: BackendId,
    steering: bool,
    fault: Option<&str>,
) -> anyhow::Result<()> {
    use super::super::{batches, lifecycle, presence, serve, Command};
    let temp = tempfile::tempdir()?;
    let (mut actor, task, mut peer, mut db) = ready_callback(&temp, backend).await?;
    let lease = actor.lease.clone().unwrap();
    let (out, mut live) = mpsc::channel(32);
    actor.join(7, None, None, None, out).await?;
    if steering {
        batches::tests::start_run(&mut actor, &mut peer).await?;
    }
    let mut receiver = if backend == BackendId::Pi {
        Some(pi_request(&mut actor, Action::Receive).await)
    } else {
        None
    };
    let wait = Duration::from_secs(5);
    let (tx, commands) = mpsc::channel(1);
    let mut run = Box::pin(serve(
        actor,
        commands,
        Default::default(),
        presence::channel(watch::channel(()).0).0,
        lifecycle::Lifecycle::new().actor(1).unwrap(),
    ));
    tx.try_send(Command::SessionCreated("wake".into())).unwrap();
    let unwritten = if let Some(trigger) = fault {
        db.execute_batch(trigger)?;
        None
    } else {
        Some(
            timeout(wait, async {
                // Keep SQLite from completing the claim in the same poll that submits it.
                // The leased read queues behind that poll's work on the storage thread.
                loop {
                    let lock =
                        db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                    assert!(futures_util::poll!(&mut run).is_pending());
                    lock.rollback()?;
                    if lease.task(task.clone()).await?.unwrap().delivery_state == Delivered {
                        break;
                    }
                }
                let attempt = callback_attempt(&db, &task)?;
                peer.events.report_link(ObservationLink::Recovering {
                    episode: 1,
                    attempt: 1,
                    limit: 3,
                });
                Ok::<_, anyhow::Error>(attempt)
            })
            .await??,
        )
    };
    let runner = tokio::spawn(run);
    // A second dequeue proves the actor handled the failed offer, including its error policy.
    let barrier = async || -> anyhow::Result<()> {
        tx.send(Command::SessionCreated("barrier".into()))
            .await
            .unwrap();
        drop(timeout(wait, tx.reserve()).await?.unwrap());
        Ok(())
    };
    barrier().await?;
    assert!(peer.ports.ordinary.is_empty());
    if let Some(receiver) = &mut receiver {
        assert!(matches!(
            receiver.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
    }
    let ready = lease.ready_returns(None, true, 0, None, 1).await?;
    assert!(matches!(ready.rows.as_slice(), [row] if row.task.id == task));
    if !steering {
        assert!(lease.unsettled(None).await?.is_empty());
    }
    if fault.is_some() {
        let advance = async || {
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(3)).await;
            tokio::time::resume();
        };
        advance().await;
        barrier().await?;
        barrier().await?;
        db.execute_batch("DROP TRIGGER fail_write")?;
        advance().await;
    } else {
        peer.events.report_link(ObservationLink::Restored);
    }
    if let Some(receiver) = receiver {
        timeout(wait, receiver)
            .await
            .context("Pi did not receive the callback after repair")??;
    } else {
        let sent = timeout(wait, peer.ports.ordinary.recv())
            .await
            .context("callback did not resume after repair")?
            .unwrap()
            .envelope;
        let prompt = match sent.command {
            RuntimeCommand::Agent(AgentRequest::Steer { prompt }) if steering => prompt,
            RuntimeCommand::Agent(AgentRequest::Input { prompt }) if !steering => prompt,
            _ => panic!("wrong callback mode"),
        };
        assert_eq!(
            prompt.plain_text().unwrap().matches(task.as_str()).count(),
            1
        );
        if !steering {
            peer.events
                .publish_batch(codex_callback_batch(peer.events.binding(), sent.operation))
                .await?;
            timeout(wait, async {
                while lease.task(task.clone()).await?.unwrap().delivery_state != Consumed {
                    tokio::task::yield_now().await;
                }
                Ok::<_, anyhow::Error>(())
            })
            .await??;
        }
    }
    if steering || backend == BackendId::Pi {
        assert_eq!(
            lease.task(task.clone()).await?.unwrap().delivery_state,
            Delivered
        );
    }
    if let Some(previous) = unwritten {
        assert_ne!(callback_attempt(&db, &task)?, previous);
    }
    drop(tx);
    timeout(wait, runner).await??;
    let mut entries = 0;
    let mut warnings = 0;
    while let Ok(frame) = live.try_recv() {
        let ServerMessage::Update { update, .. } = frame.as_ref() else {
            continue;
        };
        match update {
            Update::CallbackEntered(rows) => {
                assert!(matches!(rows.as_slice(), [row] if row.task == task.as_str()));
                entries += 1;
            }
            Update::Failure(message) => panic!("unexpected callback failure: {message}"),
            Update::Agent(AgentEvent::Session(SessionEvent::ExtensionStatus { key, .. }))
                if key == e_runtime::shared_session::ObservationStatus::KEY =>
            {
                warnings += 1
            }
            _ => (),
        }
    }
    if fault.is_some() {
        assert_eq!(warnings, 1, "the storage outage should produce one warning");
    }
    assert_eq!(
        entries,
        usize::from(!steering && backend == BackendId::Codex)
    );
    assert!(peer.ports.ordinary.is_empty() && peer.ports.stop.is_empty());
    Ok(())
}

#[tokio::test]
async fn automatic_offer_resumes_after_link_loss_during_claim() -> anyhow::Result<()> {
    automatic_offer_after_fault(BackendId::Codex, false, None).await
}

#[tokio::test]
async fn automatic_offer_resumes_after_reservation_outage() -> anyhow::Result<()> {
    automatic_offer_after_fault(BackendId::Codex, false, Some(REJECT_CLAIM)).await
}

#[tokio::test]
async fn idle_pi_link_loss_during_claim_keeps_the_receiver_for_repair() -> anyhow::Result<()> {
    automatic_offer_after_fault(BackendId::Pi, false, None).await
}

#[tokio::test]
async fn automatic_offer_keeps_the_pi_receiver_until_repair() -> anyhow::Result<()> {
    automatic_offer_after_fault(BackendId::Pi, false, Some(REJECT_CLAIM)).await
}

#[tokio::test]
async fn automatic_offer_can_still_steer_after_link_repair() -> anyhow::Result<()> {
    automatic_offer_after_fault(BackendId::Codex, true, None).await
}

#[tokio::test]
async fn automatic_offer_can_still_steer_after_reservation_outage() -> anyhow::Result<()> {
    automatic_offer_after_fault(BackendId::Codex, true, Some(REJECT_CLAIM)).await
}

#[tokio::test]
async fn automatic_offer_resumes_after_input_fence_outage() -> anyhow::Result<()> {
    automatic_offer_after_fault(
        BackendId::Codex,
        false,
        Some(
            "CREATE TRIGGER fail_write BEFORE UPDATE OF state ON deliveries
        WHEN OLD.state=0 AND NEW.state=1 BEGIN SELECT RAISE(ABORT,'fence unavailable'); END;",
        ),
    )
    .await
}

#[tokio::test]
async fn automatic_offer_backs_off_under_pressure_and_rechecks_pause() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut actor, task, mut peer, _) = ready_callback(&temp, BackendId::Codex).await?;
    let sender = actor.bindings.worker().unwrap().command_sender();
    let mut permits = Vec::new();
    while let Ok(permit) = sender.try_reserve(e_runtime::Lane::Ordinary) {
        permits.push(permit);
    }
    tokio::time::pause();
    actor.offer_task_result().await?;
    drop(permits);
    actor.offer_task_result().await?;
    assert!(
        peer.ports.ordinary.is_empty(),
        "unrelated events must not spin on the offer"
    );
    actor.set_callbacks_paused(true)?;
    tokio::time::advance(Duration::from_secs(3)).await;
    actor.offer_task_result().await?;
    assert!(peer.ports.ordinary.is_empty());
    actor
        .act(e_runtime::shared_session::Action::ResumeCallbacks)
        .await?;
    actor.offer_task_result().await?;
    assert!(matches!(peer.ports.ordinary.try_recv()?.envelope.command,
        RuntimeCommand::Agent(AgentRequest::Input { prompt }) if prompt.plain_text().unwrap().contains(task.as_str())));
    assert!(peer.ports.ordinary.is_empty());
    actor.stop_worker().await;
    Ok(())
}

fn callback_attempt(db: &rusqlite::Connection, task: &TaskId) -> rusqlite::Result<String> {
    db.query_row(
        "SELECT attempt FROM app_returns WHERE task=?",
        [task.as_str()],
        |row| row.get(0),
    )
}

#[tokio::test]
async fn callback_write_pi_matched_evidence_cannot_expire() -> anyhow::Result<()> {
    for receipt_first in [false, true] {
        let temp = tempfile::tempdir()?;
        let (mut actor, task, peer, db) = ready_callback(&temp, BackendId::Pi).await?;
        let ports = peer.ports;
        let parent = actor.task_parent()?;
        let receipt = offer_pi(&mut actor, &db, &task).await?;
        let mut next = pi_request(&mut actor, Action::Receive).await;
        actor.tasks.coordinator.start_pi_followup();
        actor.observe_pi_callback(task.as_str(), &receipt).await?;
        let acknowledge = async |actor: &mut Actor| -> anyhow::Result<()> {
            let response = actor
                .bridge_action(
                    &parent,
                    &Caller::Pi {
                        session_id: "native".into(),
                    },
                    Action::Receipt {
                        task_id: task.as_str().into(),
                        receipt: receipt.clone(),
                    },
                )
                .await?;
            assert_eq!(response["status"], "accepted");
            Ok(())
        };
        let lease = actor.lease.clone().unwrap();
        if receipt_first {
            acknowledge(&mut actor).await?;
        } else {
            actor.settle_pi_callback().await?;
        }
        actor.offer_task_result().await?;
        assert_eq!(
            lease.task(task.clone()).await?.unwrap().delivery_state,
            Delivered
        );
        db.execute_batch(REJECT_CONSUMPTION)?;
        if receipt_first {
            actor.settle_pi_callback().await?;
        } else {
            acknowledge(&mut actor).await?;
        }
        assert_eq!(
            lease.task(task.clone()).await?.unwrap().delivery_state,
            Delivered
        );
        tokio::time::pause();
        assert!(
            timeout(Duration::from_secs(16), actor.tasks.coordinator.next(None))
                .await
                .is_err(),
            "a matched receipt cannot expire while only the local transaction is pending"
        );
        tokio::time::resume();
        db.execute_batch("DROP TRIGGER fail_write")?;
        actor.offer_task_result().await?;
        assert_eq!(
            lease.task(task.clone()).await?.unwrap().delivery_state,
            Consumed
        );
        assert!(matches!(
            next.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(ports.ordinary.is_empty() && ports.stop.is_empty());
        actor.stop_worker().await;
    }
    Ok(())
}

const REJECT_TERMINAL: &str = "CREATE TRIGGER fail_end BEFORE UPDATE OF child_state ON app_tasks
    WHEN NEW.child_state IN ('Completed','Failed','Cancelled')
    BEGIN SELECT RAISE(ABORT,'terminal write unavailable'); END;";

fn fixture_command(call: &str) -> Action {
    Action::Command {
        command: "fixture".into(),
        cwd: None,
        timeout: None,
        label: None,
        call_id: call.into(),
    }
}

async fn finish_command(actor: &mut Actor, parent: &Parent, code: i32) -> anyhow::Result<TaskId> {
    let response = actor
        .bridge_action(
            parent,
            &Caller::Pi {
                session_id: "native".into(),
            },
            fixture_command(&format!("call-{code}")),
        )
        .await?;
    assert_eq!(response["execute"], true);
    let id = TaskId::parse(response["task_id"].as_str().unwrap())?;
    actor
        .tasks
        .coordinator
        .pi_output(&id, format!("output {code}"), true, true, Some(code))
        .await?;
    Ok(id)
}

#[tokio::test]
async fn idle_pi_command_authority_requires_a_matching_live_callback() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut actor, seed, _peer, db) = ready_callback(&temp, BackendId::Pi).await?;
    actor.discard_queued_callback(seed.as_str()).await?;
    let lease = actor.lease.clone().unwrap();
    let mut parent = actor.task_parent()?;
    parent.run = Some(RunId::random()?);
    let task = finish_command(&mut actor, &parent, 0).await?;
    let progress = timeout(Duration::from_secs(3), actor.tasks.coordinator.next(None)).await?;
    actor.task_progress(progress).await?;
    let receipt = offer_pi(&mut actor, &db, &task).await?;
    pi_request(&mut actor, fixture_command("before-start"))
        .await
        .try_recv()?;
    assert_eq!(
        lease.active_commands().await?,
        0,
        "a pending offer granted command access"
    );
    actor.tasks.coordinator.start_pi_followup();
    let stale = crate::storage::OperationId::random()?;
    actor
        .observe_pi_callback(task.as_str(), stale.as_str())
        .await?;
    pi_request(&mut actor, fixture_command("wrong-receipt"))
        .await
        .try_recv()?;
    assert_eq!(lease.active_commands().await?, 0);
    actor.observe_pi_callback(task.as_str(), &receipt).await?;
    pi_request(&mut actor, fixture_command("entered"))
        .await
        .try_recv()?;
    assert_eq!(lease.active_commands().await?, 1);
    actor.settle_pi_callback().await?;
    pi_request(&mut actor, fixture_command("settled"))
        .await
        .try_recv()?;
    assert_eq!(
        lease.active_commands().await?,
        1,
        "a missing receipt extended command access"
    );
    actor.retire("parent exited").await;
    actor.stop_tasks().await
}

fn pi_run_batch(binding: Binding, sequence: u64, facts: Vec<(OperationId, Fact)>) -> RuntimeEvent {
    RuntimeEvent {
        binding,
        operation: None,
        kind: RuntimeEventKind::Operations(Batch {
            sequence,
            facts: facts
                .into_iter()
                .map(|(operation, fact)| Projection {
                    key: Some(Attempt {
                        binding,
                        operation,
                        run: Some(RunKey(1)),
                    }),
                    fact,
                })
                .collect(),
        }),
    }
}

async fn start_pi_steering(
    actor: &mut Actor,
    peer: &mut DispatchEndpoint,
) -> anyhow::Result<OperationId> {
    use e_runtime::operation::Condition;
    let agent = |event| Fact::evidence(RuntimeEventKind::Agent(event));
    actor.steering = true;
    send_pi(actor, "start").await?;
    let parent = peer.ports.ordinary.try_recv()?.envelope.operation;
    actor
        .native(pi_run_batch(
            actor.binding().unwrap(),
            1,
            vec![
                (parent, Fact::Reserved),
                (
                    parent,
                    agent(AgentEvent::Interaction(
                        InteractionEvent::PromptDispatched {
                            request_id: "start".into(),
                            session_id: "native".into(),
                            record_id: None,
                        },
                    )),
                ),
                (parent, agent(timeline(TimelineFact::RunStarted))),
                (
                    parent,
                    agent(timeline(TimelineFact::UserMessage {
                        text: "start".into(),
                        content: vec![],
                        source_kind: Some("user".into()),
                        source: Default::default(),
                    })),
                ),
                (
                    parent,
                    agent(AgentEvent::Session(SessionEvent::Status(
                        AgentStatus::Running,
                    ))),
                ),
                (
                    parent,
                    Fact::ReadinessChanged {
                        condition: Condition::Steering,
                        revision: 1,
                        ready: true,
                    },
                ),
            ],
        ))
        .await?;
    Ok(parent)
}

#[tokio::test]
async fn unresolved_pi_callback_holds_the_next_result_but_quarantined_skip_does_not(
) -> anyhow::Result<()> {
    for outcome in [
        RuntimeEventKind::SteerSkipped,
        RuntimeEventKind::SteerUnresolved,
    ] {
        let temp = tempfile::tempdir()?;
        let (mut actor, first, mut peer, _) = ready_callback(&temp, BackendId::Pi).await?;
        let lease = actor.lease.clone().unwrap();
        let agent = |event| Fact::evidence(RuntimeEventKind::Agent(event));
        let sibling = child(&mut actor, BackendId::Codex, Some("second")).await?;
        let parent = start_pi_steering(&mut actor, &mut peer).await?;
        let mut ports = peer.ports;
        actor.offer_task_result().await?;
        let steer = ports.ordinary.try_recv()?.envelope;
        assert!(
            matches!(steer.command, RuntimeCommand::Agent(AgentRequest::Steer { prompt })
            if prompt.plain_text().unwrap().contains(first.as_str()) && prompt.plain_text().unwrap().contains(sibling.as_str()))
        );
        let owner = actor.task_parent()?;
        let later = finish_command(&mut actor, &owner, 0).await?;
        let progress = timeout(Duration::from_secs(3), actor.tasks.coordinator.next(None)).await?;
        actor.task_progress(progress).await?;
        let mut idle = pi_request(&mut actor, Action::Receive).await;
        let skipped = matches!(outcome, RuntimeEventKind::SteerSkipped);
        actor
            .native(pi_run_batch(
                actor.binding().unwrap(),
                2,
                vec![
                    (
                        parent,
                        agent(timeline(TimelineFact::TurnEnd {
                            reason: Some("stop".into()),
                            error_message: None,
                            error_code: None,
                        })),
                    ),
                    (steer.operation, Fact::evidence(outcome)),
                    (parent, agent(timeline(TimelineFact::RunFinished))),
                    (
                        parent,
                        agent(AgentEvent::Interaction(
                            InteractionEvent::PromptSettlement {
                                session_id: "native".into(),
                                request_id: "start".into(),
                                confirmed: true,
                            },
                        )),
                    ),
                ],
            ))
            .await?;
        actor.offer_task_result().await?;
        assert_eq!(
            lease.task(first.clone()).await?.unwrap().delivery_state,
            Unreconciled
        );
        assert_eq!(
            lease.task(sibling).await?.unwrap().delivery_state,
            Unreconciled
        );
        assert!(ports.ordinary.is_empty());
        if skipped {
            idle.try_recv()?;
            assert_eq!(lease.task(later).await?.unwrap().delivery_state, Delivered);
        } else {
            assert!(
                matches!(idle.try_recv(), Err(oneshot::error::TryRecvError::Empty)),
                "parent success must not wake Pi with another result after unresolved Steering"
            );
            assert_eq!(
                lease.task(later.clone()).await?.unwrap().delivery_state,
                Pending
            );
            send_pi(&mut actor, "only summarize").await?;
            let RuntimeCommand::Agent(AgentRequest::Input { prompt }) =
                ports.ordinary.try_recv()?.envelope.command
            else {
                panic!("expected direct input")
            };
            let wire = prompt.plain_text().unwrap();
            assert!(wire.starts_with("only summarize") && !wire.contains(first.as_str()));
            assert!(wire.contains(later.as_str()));
            assert_eq!(wire.matches("<e_command_result>").count(), 1);
            assert!(ports.ordinary.is_empty());
        }
        actor.stop_worker().await;
    }
    Ok(())
}

#[tokio::test]
async fn producer_write_keeps_confirmed_pi_exits_across_retirement() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut actor, seed, peer, db) = ready_callback(&temp, BackendId::Pi).await?;
    let ports = peer.ports;
    actor.discard_queued_callback(seed.as_str()).await?;
    let lease = actor.lease.clone().unwrap();
    let mut parent = actor.task_parent()?;
    parent.run = Some(RunId::random()?);
    db.execute_batch(REJECT_TERMINAL)?;
    let mut exits = Vec::new();
    for (code, state) in [(0, Completed), (7, Failed)] {
        let id = finish_command(&mut actor, &parent, code).await?;
        let progress = timeout(Duration::from_secs(3), actor.tasks.coordinator.next(None)).await?;
        actor.task_progress(progress).await?;
        let row = actor
            .tasks
            .snapshot()
            .into_iter()
            .find(|r| r.task == id.as_str())
            .unwrap();
        exits.push((id.clone(), code, state, row.finished_unix_ms.unwrap()));
        std::fs::write(actor.command_log(&id), "changed after exit")?;
    }
    actor.retire("parent exited").await;
    assert!(!actor.shutdown_idle());
    assert!(lease
        .ready_returns(None, true, 0, None, 8)
        .await?
        .rows
        .is_empty());
    db.execute_batch("DROP TRIGGER fail_end")?;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(3)).await;
    actor.offer_task_result().await?;
    tokio::time::resume();
    assert!(actor.shutdown_idle());
    assert!(ports.ordinary.is_empty() && ports.stop.is_empty());
    let ready = lease.ready_returns(None, true, 0, None, 8).await?;
    assert_eq!(ready.rows.len(), exits.len());
    for (id, code, state, finished) in exits {
        let task = &ready.rows.iter().find(|r| r.task.id == id).unwrap().task;
        assert_eq!(task.child_state, state);
        assert!(parent.owns(task));
        assert_eq!(task.parent_run, parent.run);
        let summary: Value = serde_json::from_str(task.result_summary.as_ref().unwrap())?;
        assert_eq!(summary["exit_code"], code);
        assert_eq!(summary["output"], format!("output {code}"));
        let row = actor
            .tasks
            .snapshot()
            .into_iter()
            .find(|r| r.task == id.as_str())
            .unwrap();
        assert_eq!(row.finished_unix_ms, Some(finished));
    }
    actor.stop_tasks().await?;
    assert_eq!(
        lease
            .ready_returns(None, true, 0, None, 8)
            .await?
            .rows
            .len(),
        2
    );
    Ok(())
}

#[tokio::test]
async fn producer_write_cancelled_child_stays_private() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut actor, seed, peer, db) = ready_callback(&temp, BackendId::Pi).await?;
    let ports = peer.ports;
    actor.discard_queued_callback(seed.as_str()).await?;
    let lease = actor.lease.clone().unwrap();
    let parent = actor.task_parent()?;
    let id = TaskId::random()?;
    let binding = actor.allocate_binding()?;
    let launch = NativeLaunch::defaults(BackendId::Codex, actor.cwd.clone())
        .with_executable(Some(temp.path().join("absent.exe")));
    db.execute_batch(REJECT_TERMINAL)?;
    actor
        .tasks
        .coordinator
        .start(
            &lease,
            &parent,
            ChildLaunch {
                launch: Launch::Native(launch, None),
                binding,
                task: ChildTask::new(id.clone(), None, "cancel before launch".into())?,
                callback: crate::storage::CallbackPolicy::Endpoint,
            },
        )
        .await?;
    actor.tasks.coordinator.stop();
    let progress = timeout(Duration::from_secs(3), actor.tasks.coordinator.next(None)).await?;
    actor.task_progress(progress).await?;
    assert_eq!(
        lease.task(id.clone()).await?.unwrap().child_state,
        Cancelling
    );
    db.execute_batch("DROP TRIGGER fail_end")?;
    actor.offer_task_result().await?;
    let ready = lease
        .ready_returns(Some(parent.destination(true)), true, 0, None, 8)
        .await?;
    assert!(
        matches!(ready.rows.as_slice(), [row] if row.task.id == id && row.task.child_state == Cancelled)
    );
    assert!(lease
        .ready_returns(None, true, 0, None, 8)
        .await?
        .rows
        .is_empty());
    actor.retire("private endpoint closed").await;
    assert_eq!(lease.task(id).await?.unwrap().delivery_state, Unreconciled);
    assert!(ports.ordinary.is_empty() && ports.stop.is_empty());
    Ok(())
}

#[tokio::test]
async fn producer_write_stop_all_suppresses_late_results_and_permanent_faults_allow_shutdown(
) -> anyhow::Result<()> {
    for (before_join, permanent) in [(false, false), (true, false), (false, true)] {
        let temp = tempfile::tempdir()?;
        let (mut actor, seed, peer, db) = ready_callback(&temp, BackendId::Pi).await?;
        let ports = peer.ports;
        actor.discard_queued_callback(seed.as_str()).await?;
        let lease = actor.lease.clone().unwrap();
        let mut parent = actor.task_parent()?;
        parent.run = Some(RunId::random()?);
        db.execute_batch(REJECT_TERMINAL)?;
        let id = finish_command(&mut actor, &parent, 7).await?;
        let progress = timeout(Duration::from_secs(3), actor.tasks.coordinator.next(None)).await?;
        if before_join {
            actor.stop_all().await?;
        }
        actor.task_progress(progress).await?;
        if !before_join {
            actor.stop_all().await?;
        }
        assert!(actor.tasks.snapshot().is_empty());
        if permanent {
            tokio::time::pause();
            for _ in 0..10 {
                tokio::time::advance(Duration::from_secs(3)).await;
                actor.offer_task_result().await?;
            }
            tokio::time::resume();
            assert!(
                actor.shutdown_idle(),
                "failed local writes must not pin the actor forever"
            );
        } else {
            db.execute_batch("DROP TRIGGER fail_end")?;
        }
        actor.offer_task_result().await?;
        assert!(ports.ordinary.is_empty() && ports.stop.is_empty());
        actor.stop_worker().await;
        timeout(Duration::from_secs(2), actor.stop_tasks()).await??;
        assert!(!actor.bindings.cleanup_unconfirmed());
        let task = lease.task(id).await?.unwrap();
        assert_eq!(task.child_state, if permanent { Uncertain } else { Failed });
        assert_eq!(task.delivery_state, Unreconciled);
        assert!(task.dismissed_unix_ms.is_some());
        assert!(lease
            .ready_returns(None, true, 0, None, 8)
            .await?
            .rows
            .is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn watch_write_preserves_the_pinned_end_but_not_a_cancelled_return() -> anyhow::Result<()> {
    use crate::shared_session::{
        actor::work::{End, Phase},
        presence, Service, Session,
    };
    let temp = tempfile::tempdir()?;
    let (mut actor, task, peer, db) = ready_callback(&temp, BackendId::Codex).await?;
    let ports = peer.ports;
    actor.discard_queued_callback(task.as_str()).await?;
    let service = Service::new(actor.store.clone());
    actor.registry = std::sync::Arc::downgrade(&service.0);
    let target = ConversationId::random()?;
    let _saved = actor
        .store
        .create(target.clone(), temp.path().into(), "target".into())
        .await?;
    let (publisher, presence) = presence::channel(watch::channel(()).0);
    let (tx, mut rx) = mpsc::channel(1);
    service.0.sessions.lock().unwrap().entries.insert(
        target.clone(),
        Session {
            tx,
            retiring: false,
            task: tokio::spawn(async move {
                rx.recv().await;
            }),
            presence,
            bot_results: Default::default(),
        },
    );
    db.execute_batch(
        "CREATE TRIGGER fail_end BEFORE UPDATE OF child_state ON app_tasks
        WHEN NEW.child_state IN ('Failed','Completed')
        BEGIN SELECT RAISE(ABORT,'offline'); END;",
    )?;
    for through in [41, 42] {
        let (tx, rx) = watch::channel(None);
        publisher.work.send_replace(Phase::Busy(rx));
        let watch = actor
            .session_watch(&actor.task_parent()?, target.clone(), "review".into())
            .await?;
        tx.send_replace(Some(End {
            outcome: Outcome::Uncertain,
            through: Some(through),
            at: tokio::time::Instant::now(),
        }));
        drop(tx);
        let (id, end) = actor.tasks.watches.next().await;
        assert_eq!(watch["watch_id"], id.as_str());
        actor.tasks.watches.finish(id.clone(), end);
        actor.offer_task_result().await?;
        assert!(
            timeout(Duration::from_millis(10), actor.tasks.watches.next())
                .await
                .is_err()
        );
        if through == 41 {
            actor.cancel_child(id.as_str()).await?;
        }
    }
    actor.retire("parent exited").await;
    assert!(
        !actor.shutdown_idle(),
        "detached retirement would lose the watch outcome"
    );
    db.execute_batch("DROP TRIGGER fail_end")?;
    actor.offer_task_result().await?;
    actor.offer_task_result().await?;
    let lease = actor.lease.clone().unwrap();
    let ready = lease.ready_returns(None, true, 0, None, 8).await?;
    assert_eq!(ready.rows.len(), 1);
    let result: Value = serde_json::from_str(ready.rows[0].task.result_summary.as_ref().unwrap())?;
    assert!(
        actor.shutdown_idle(),
        "persisted watch does not need a live owner"
    );
    assert_eq!(result["through"], 42);
    assert_eq!(result["outcome"], "uncertain");
    assert!(lease
        .ready_returns(None, false, 0, None, 8)
        .await?
        .rows
        .is_empty());
    assert!(ports.ordinary.is_empty());
    actor.stop_tasks().await?;
    assert_eq!(
        lease
            .ready_returns(None, true, 0, None, 8)
            .await?
            .rows
            .len(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn long_native_results_wait_for_settlement_without_replay() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut actor, binding) = attached(&temp, BackendId::Pi).await?;
    let lease = actor.lease.clone().unwrap();
    let parent = Parent {
        binding: actor.log.as_ref().unwrap().task_parent().0,
        epoch: 1,
        run: None,
    };
    tokio::time::pause();
    let run = RunId::random()?;
    let queue = async |child: bool| -> anyhow::Result<TaskId> {
        let id = TaskId::random()?;
        let admission = TaskAdmission {
            callback: crate::storage::CallbackPolicy::Endpoint,
            id: id.clone(),
            parent_binding: parent.binding.clone(),
            parent_epoch: 1,
            parent_run: Some(run.clone()),
            target_agent: if child { "pi" } else { "command" }.into(),
            prompt_summary: "test".into(),
            workspace: temp.path().into(),
        };
        if child {
            lease.queue_task(admission).await?;
        } else {
            lease.queue_command(admission).await?;
        }
        lease
            .transition_task_child(id.clone(), Queued, Running, None, None)
            .await?;
        lease
            .transition_task_child(id.clone(), Running, Completed, Some("ok".into()), None)
            .await?;
        Ok(id)
    };
    use e_runtime::RuntimeEventKind::{SteerSkipped, SteerUnresolved};
    for (n, confirmed, missing_echo, expected) in [
        (1, Some(true), None, Consumed),
        (2, Some(false), None, Unreconciled),
        (3, None, None, Unreconciled),
        (4, Some(true), Some(SteerUnresolved), Consumed),
        (5, Some(true), Some(SteerSkipped), Consumed),
    ] {
        let id = queue(false).await?;
        let op = OperationId(n);
        let owner = Attempt {
            binding,
            operation: op,
            run: Some(RunKey(n)),
        };
        actor.scheduler.reserve_run(owner);
        let mode = if confirmed.is_some() {
            Delivery::Steer
        } else {
            Delivery::Input
        };
        assert!(actor
            .tasks
            .offer(&lease, &parent, BackendId::Pi, mode, false, None)
            .await?
            .is_some());
        actor.callback_sent(
            mode,
            if mode == Delivery::Steer {
                OperationId(n + 10)
            } else {
                op
            },
        );
        if mode == Delivery::Steer {
            actor.enter_steered_callback().await?;
            assert_eq!(actor.tasks.active_callback(), Some(&id));
        }
        let tasks = &mut actor.tasks;
        let deadline = tasks.receiver_deadline;
        assert!(
            timeout(
                Duration::from_secs(16 * 60),
                tasks.coordinator.next(deadline)
            )
            .await
            .is_err(),
            "elapsed time alone must not retire a running callback"
        );
        assert_eq!(
            lease.task(id.clone()).await?.unwrap().delivery_state,
            Delivered
        );
        if let Some(confirmed) = confirmed {
            let mut attempts = vec![];
            let continue_run = !matches!(missing_echo, Some(SteerUnresolved));
            if let Some(event) = missing_echo {
                let commands = vec![queue(false).await?, queue(false).await?];
                let skip = matches!(event, SteerSkipped);
                attempts.push((commands, Some(event)));
                if skip {
                    attempts.push((vec![queue(true).await?], Some(SteerSkipped)));
                }
            }
            if continue_run {
                attempts.push((vec![queue(false).await?], None));
            }
            let mut active = id.clone();
            for (index, (members, outcome)) in attempts.into_iter().enumerate() {
                let steer = OperationId(n * 100 + index as u64);
                let prompt = actor
                    .tasks
                    .offer(&lease, &parent, BackendId::Pi, mode, false, None)
                    .await?
                    .unwrap();
                for member in &members {
                    assert!(prompt.plain_text().unwrap().contains(member.as_str()));
                }
                actor.callback_sent(mode, steer);
                assert_eq!(actor.tasks.active_callback(), Some(&id));
                if let Some(event) = outcome {
                    actor
                        .reduce_batch(
                            binding,
                            Batch {
                                sequence: actor.batch_sequence + 1,
                                facts: vec![Projection {
                                    key: Some(Attempt {
                                        operation: steer,
                                        ..owner
                                    }),
                                    fact: Fact::evidence(event),
                                }],
                            },
                        )
                        .await?;
                    for member in members {
                        let task = lease.task(member).await?.unwrap();
                        assert_eq!(task.delivery_state, Unreconciled);
                        assert_eq!(task.result_summary.as_deref(), Some("ok"));
                    }
                    assert_eq!(actor.tasks.active_callback(), Some(&id));
                } else {
                    actor.enter_steered_callback().await?;
                    active = members[0].clone();
                }
            }
            let end = AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                sequence: None,
                time_ms: None,
                surface: None,
                source_sequences: vec![],
                fact: TimelineFact::TurnEnd {
                    reason: Some("stop".into()),
                    error_message: None,
                    error_code: None,
                },
            }));
            let settlement = AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                session_id: "native".into(),
                request_id: n.to_string(),
                confirmed,
            });
            actor.observe_task_result(Some(op), &end).await?;
            actor
                .observe_task_result(Some(OperationId(99)), &settlement)
                .await?;
            assert_eq!(actor.tasks.active_callback(), Some(&active));
            actor.observe_task_result(Some(op), &settlement).await?;
            assert_eq!(lease.task(active).await?.unwrap().delivery_state, expected);
            actor.scheduler.release_run(owner);
        } else {
            actor
                .reduce_batch(
                    binding,
                    Batch {
                        sequence: actor.batch_sequence + 1,
                        facts: vec![Projection {
                            key: Some(owner),
                            fact: Fact::Detached,
                        }],
                    },
                )
                .await?;
        }
        assert!(!actor.tasks.delivering());
        assert_eq!(lease.task(id).await?.unwrap().delivery_state, expected);
        assert!(actor
            .tasks
            .offer(&lease, &parent, BackendId::Pi, mode, false, None)
            .await?
            .is_none());
    }
    Ok(())
}
