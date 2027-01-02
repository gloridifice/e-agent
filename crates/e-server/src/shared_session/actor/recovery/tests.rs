use super::*;
use e_runtime::{spawn_dispatch_runtime, RuntimeError};
use std::path::Path;
use tokio::time::timeout;

struct Peer {
    commands: mpsc::Receiver<e_runtime::CommandEnvelope>,
    events: e_runtime::RuntimeEventSender,
}

async fn conversation(
    root: &Path,
    backend: BackendId,
    cleanup: Result<(), RuntimeError>,
) -> anyhow::Result<(Actor, Peer)> {
    let workspace = root.join("workspace");
    std::fs::create_dir(&workspace)?;
    let store = Store::open(Some(root.join("state"))).await?;
    let mut actor = Actor::open(
        store,
        ConversationId::random()?,
        1,
        Some(activation::New {
            project_approval: None,
            backend,
            cwd: Some(workspace),
            executable: None,
            route: None,
        }),
        BranchLaunch::default(),
        Weak::new(),
    )
    .await?;
    actor.reserve_lease().await?;
    let peer = attach(&mut actor, cleanup).await?;
    Ok((actor, peer))
}

async fn attach(actor: &mut Actor, cleanup: Result<(), RuntimeError>) -> anyhow::Result<Peer> {
    let (log, _) = LiveTranscript::attach(
        actor.lease.clone().expect("reserved test lease"),
        actor.backend,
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
    install(actor, cleanup).await
}

async fn install(actor: &mut Actor, cleanup: Result<(), RuntimeError>) -> anyhow::Result<Peer> {
    let (observed, commands) = mpsc::channel(8);
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (idle, idle_rx) = watch::channel(true);
    let worker = spawn_dispatch_runtime(actor.allocate_binding()?, |mut endpoint| async move {
        let _ = tx.send(endpoint.events.clone());
        let _idle = idle;
        loop {
            let command = tokio::select! {
                _ = endpoint.shutdown.wait_for(|stop| *stop) => return cleanup,
                Some(command) = endpoint.ports.ordinary.recv() => command,
                Some(command) = endpoint.ports.control.recv() => command,
                Some(command) = endpoint.ports.stop.recv() => command,
            };
            observed
                .try_send(command.envelope)
                .expect("test observes dispatch");
        }
    });
    actor
        .bindings
        .install(worker, (actor.backend == BackendId::Pi).then_some(idle_rx))
        .await?;
    Ok(Peer {
        commands,
        events: rx.await?,
    })
}

async fn submit(actor: &mut Actor, text: &str) -> anyhow::Result<()> {
    actor
        .submit_ordinary(
            Some((7, actor.subscriptions.generation())),
            text.into(),
            Route {
                backend: actor.backend,
                model: None,
            },
            PromptDelivery::AfterTurn,
        )
        .await
}

async fn dispatched(received: &mut Peer) -> RuntimeCommand {
    envelope(received).await.command
}

async fn envelope(received: &mut Peer) -> e_runtime::CommandEnvelope {
    timeout(Duration::from_secs(5), received.commands.recv())
        .await
        .expect("native command deadline")
        .expect("native command")
}

use e_runtime::operation::{
    Attempt, Batch, Condition, Fact, HoldReason, Projection, Refusal, RunKey,
};

fn run_batch(binding: Binding, sequence: u64, facts: Vec<(OperationId, Fact)>) -> RuntimeEvent {
    batch(binding, sequence, Some(RunKey(1)), facts)
}

fn batch(
    binding: Binding,
    sequence: u64,
    run: Option<RunKey>,
    facts: Vec<(OperationId, Fact)>,
) -> RuntimeEvent {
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
                        run,
                    }),
                    fact,
                })
                .collect(),
        }),
    }
}

fn interaction(event: InteractionEvent) -> Fact {
    Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Interaction(event)))
}

fn status(status: AgentStatus) -> Fact {
    Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Session(
        SessionEvent::Status(status),
    )))
}

#[tokio::test]
async fn mcp_history_waits_only_for_its_dispatched_prompt() -> anyhow::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let root = tempfile::tempdir()?;
    let (mut actor, mut peer) = conversation(root.path(), BackendId::Dsh, Ok(())).await?;
    let binding = actor.binding().unwrap();
    let bridge = crate::delegation::Bridge::shared_mcp(BackendId::Dsh, false, false).await?;
    let host = bridge.host_mcp();
    actor.tasks.bridge = Some((binding, bridge));
    submit(&mut actor, "first").await?;
    actor.dispatch_queued().await?;
    dispatched(&mut peer).await;
    let prompt = actor.scheduler.prompt().unwrap();
    actor
        .native(run_batch(
            binding,
            1,
            vec![
                (prompt, Fact::Reserved),
                (
                    prompt,
                    interaction(InteractionEvent::PromptDispatched {
                        session_id: "native".into(),
                        request_id: "first".into(),
                        record_id: None,
                    }),
                ),
            ],
        ))
        .await?;

    let search = async || -> anyhow::Result<serde_json::Value> {
        let address = host
            .url
            .strip_prefix("http://")
            .unwrap()
            .strip_suffix("/mcp")
            .unwrap();
        let mut socket = tokio::net::TcpStream::connect(address).await?;
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"e_history_search","arguments":{"keyword":"missing"}}}"#;
        socket.write_all(format!("POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\n\r\n{body}",host.bearer_token,body.len()).as_bytes()).await?;
        let mut response = String::new();
        socket.read_to_string(&mut response).await?;
        Ok(serde_json::from_str(
            response.split_once("\r\n\r\n").unwrap().1,
        )?)
    };
    let run = async {
        for expire in [true, false] {
            let call = search();
            tokio::pin!(call);
            let request = tokio::select! {
                request = actor.tasks.bridge.as_mut().unwrap().1.recv() => request,
                response = &mut call => panic!("early MCP result: {response:?}"),
            };
            actor.bridge_request(binding, request).await;
            let deadline = actor
                .tasks
                .admission_deadline()
                .expect("call must await native proof");
            if expire {
                tokio::time::sleep_until(deadline).await;
            } else {
                actor
                    .native(run_batch(
                        binding,
                        2,
                        vec![
                            (
                                prompt,
                                interaction(InteractionEvent::PromptAdmission {
                                    session_id: "native".into(),
                                    request_id: "first".into(),
                                    expects_run: true,
                                }),
                            ),
                            (prompt, status(AgentStatus::Running)),
                        ],
                    ))
                    .await?;
            }
            actor.advance_bridge().await;
            let response = call.await?;
            assert_eq!(response["result"]["isError"], expire, "{response}");
            if expire {
                assert!(response.to_string().contains("active parent run"));
            } else {
                assert!(response.to_string().contains("records"));
            }
        }
        actor.stop_worker().await;
        Ok::<_, anyhow::Error>(())
    };
    timeout(Duration::from_secs(6), run).await?
}

async fn queued_steer(root: &Path) -> anyhow::Result<(Actor, Peer)> {
    queued_for(root, BackendId::Cursor).await
}

async fn queued_for(root: &Path, backend: BackendId) -> anyhow::Result<(Actor, Peer)> {
    let (mut actor, mut received) = conversation(root, backend, Ok(())).await?;
    // This fixture installs the worker without its native readiness event.
    actor.steering = true;
    submit(&mut actor, "first").await?;
    actor.dispatch_queued().await?;
    dispatched(&mut received).await;
    let prompt = actor.scheduler.prompt().unwrap();
    actor
        .native(run_batch(
            actor.binding().unwrap(),
            1,
            vec![
                (prompt, Fact::Reserved),
                (
                    prompt,
                    interaction(InteractionEvent::PromptDispatched {
                        session_id: "native".into(),
                        request_id: "first".into(),
                        record_id: None,
                    }),
                ),
                (
                    prompt,
                    if backend == BackendId::Pi {
                        Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Timeline(
                            TimelineEvent::Append(user_message("first")),
                        )))
                    } else {
                        interaction(InteractionEvent::PromptAdmission {
                            session_id: "native".into(),
                            request_id: "first".into(),
                            expects_run: true,
                        })
                    },
                ),
                (prompt, status(AgentStatus::Running)),
            ],
        ))
        .await?;
    actor
        .submit_ordinary(
            None,
            "next".into(),
            Route {
                backend: actor.backend,
                model: None,
            },
            PromptDelivery::Asap,
        )
        .await?;
    submit(&mut actor, "last").await?;
    Ok((actor, received))
}

#[tokio::test]
async fn skipped_pi_steer_survives_a_write_lock_without_fencing_the_next_input(
) -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let (mut actor, mut peer) = queued_for(root.path(), BackendId::Pi).await?;
    let binding = actor.binding().unwrap();
    let lease = actor.lease.clone().unwrap();
    let before = lease.unsettled(None).await?;
    actor.dispatch_queued().await?;
    assert!(matches!(
        dispatched(&mut peer).await,
        RuntimeCommand::Agent(AgentRequest::Steer { .. })
    ));
    let steer = actor.scheduler.steer().unwrap();
    let pending = lease
        .unsettled(None)
        .await?
        .into_iter()
        .find(|d| !before.contains(d))
        .unwrap();
    actor
        .submit_ordinary(
            None,
            "successor".into(),
            Route {
                backend: BackendId::Pi,
                model: None,
            },
            PromptDelivery::Asap,
        )
        .await?;
    let skip = || Fact::evidence(RuntimeEventKind::SteerSkipped);
    let db = rusqlite::Connection::open(actor.store.root.join("history.sqlite3"))?;
    db.execute_batch("BEGIN IMMEDIATE")?;
    actor
        .native(run_batch(binding, 2, vec![(steer, skip())]))
        .await?;
    actor.dispatch_queued().await?;
    assert!(peer.commands.is_empty());
    assert!(lease.unsettled(None).await?.contains(&pending));
    db.execute_batch("ROLLBACK")?;
    submit(&mut actor, "tail").await?;
    assert_eq!(lease.unsettled(None).await?, before);
    assert_eq!(
        lease.delivery(pending.operation).await?.unwrap().state,
        crate::storage::DeliveryState::Uncertain
    );
    actor.dispatch_queued().await?;
    assert!(
        matches!(dispatched(&mut peer).await, RuntimeCommand::Agent(AgentRequest::Steer { prompt }) if prompt.plain_text() == Some("successor"))
    );
    let next = actor.scheduler.steer().unwrap();
    assert_ne!(next, steer);
    actor
        .native(run_batch(binding, 3, vec![(steer, skip())]))
        .await?;
    assert_eq!(actor.scheduler.steer(), Some(next));
    assert_eq!(actor.binding(), Some(binding));
    Ok(())
}

fn timeline(fact: e_runtime::agent::TimelineFact) -> e_runtime::agent::TimelineRecord {
    e_runtime::agent::TimelineRecord {
        sequence: None,
        source_sequences: vec![],
        surface: None,
        time_ms: None,
        fact,
    }
}

fn user_message(text: &str) -> e_runtime::agent::TimelineRecord {
    timeline(e_runtime::agent::TimelineFact::UserMessage {
        text: text.into(),
        content: vec![],
        source_kind: Some("user".into()),
        source: Default::default(),
    })
}

fn first_settled() -> Fact {
    interaction(InteractionEvent::PromptSettlement {
        session_id: "native".into(),
        request_id: "first".into(),
        confirmed: true,
    })
}

async fn failing_steer_write(
    actor: &mut Actor,
    peer: &mut Peer,
) -> anyhow::Result<(OperationId, crate::storage::Delivery, rusqlite::Connection)> {
    let lease = actor.lease.clone().unwrap();
    let before = lease.unsettled(None).await?;
    actor.dispatch_queued().await?;
    let sent = envelope(peer).await;
    assert!(
        matches!(sent.command, RuntimeCommand::Agent(AgentRequest::Steer { prompt }) if prompt.plain_text() == Some("next"))
    );
    let delivery = lease
        .unsettled(None)
        .await?
        .into_iter()
        .find(|d| !before.contains(d))
        .unwrap();
    let db = rusqlite::Connection::open(actor.store.root.join("history.sqlite3"))?;
    db.execute_batch(&format!(
        "CREATE TRIGGER fail_steer BEFORE UPDATE OF state ON deliveries WHEN OLD.operation='{}'
         BEGIN SELECT RAISE(ABORT,'offline'); END;",
        delivery.operation.as_str()
    ))?;
    Ok((sent.operation, delivery, db))
}

#[tokio::test]
async fn consumed_steer_write_recovers_before_later_history_and_turn_settlement(
) -> anyhow::Result<()> {
    use crate::storage::DeliveryState;
    use e_runtime::agent::TimelineFact;
    let root = tempfile::tempdir()?;
    let (mut actor, mut peer) = queued_for(root.path(), BackendId::Codex).await?;
    let lease = actor.lease.clone().unwrap();
    let binding = actor.binding().unwrap();
    let prompt = actor.scheduler.foreground().unwrap().operation;
    let (out, mut updates) = mpsc::channel(32);
    actor.subscriptions.register(7, None, None, out, None);
    let (steer, delivery, db) = failing_steer_write(&mut actor, &mut peer).await?;
    let consumed = Fact::evidence(RuntimeEventKind::SteerConsumed(user_message("next")));
    let reply = Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Timeline(
        TimelineEvent::Append(timeline(TimelineFact::AssistantMessage {
            text: "reply".into(),
            reasoning: String::new(),
            content: vec![],
            turn: None,
            step: None,
            usage: None,
            saved_sequence: None,
        })),
    )));
    actor
        .native(run_batch(
            binding,
            2,
            vec![
                (steer, consumed.clone()),
                (steer, consumed),
                (prompt, reply),
                (prompt, first_settled()),
            ],
        ))
        .await?;
    actor.dispatch_queued().await?;
    assert!(peer.commands.is_empty());
    assert_eq!(
        lease.delivery(delivery.operation.clone()).await?.unwrap(),
        delivery
    );
    db.execute_batch("DROP TRIGGER fail_steer")?;
    submit(&mut actor, "tail").await?;
    assert_eq!(
        lease.delivery(delivery.operation).await?.unwrap().state,
        DeliveryState::Settled
    );
    assert!(lease.unsettled(None).await?.is_empty());
    let records = lease
        .records(lease.watermark().await?, Default::default())
        .await?;
    let texts = records
        .records
        .into_iter()
        .filter_map(|(_, r)| match r.content {
            RecordContent::User { text } | RecordContent::Assistant { text, .. } => Some(text),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(texts, ["first", "next", "reply"]);
    assert_eq!(
        std::iter::from_fn(|| updates.try_recv().ok())
            .filter(|msg| matches!(
                msg.as_ref(),
                ServerMessage::Update {
                    update: Update::SubmissionEcho { .. },
                    ..
                }
            ))
            .count(),
        1
    );
    actor.dispatch_queued().await?;
    assert!(
        matches!(dispatched(&mut peer).await, RuntimeCommand::Agent(AgentRequest::Input { prompt }) if prompt.plain_text() == Some("last"))
    );
    actor.stop_worker().await;
    assert!(peer.commands.recv().await.is_none());
    Ok(())
}

#[tokio::test]
async fn confirmed_steer_survives_parent_exit_during_history_outage() -> anyhow::Result<()> {
    use crate::storage::{DeliveryKind, DeliveryState};
    for settled in [false, true] {
        let root = tempfile::tempdir()?;
        let (mut actor, mut peer) = queued_for(root.path(), BackendId::Codex).await?;
        actor
            .cancel_submission(actor.submission_projection()[1].id)
            .await?;
        let lease = actor.lease.clone().unwrap();
        let binding = actor.binding().unwrap();
        let prompt = actor.scheduler.foreground().unwrap().operation;
        let (steer, delivery, db) = failing_steer_write(&mut actor, &mut peer).await?;
        let consumed = Fact::evidence(RuntimeEventKind::SteerConsumed(user_message("next")));
        let mut facts = vec![(steer, consumed.clone())];
        if settled {
            facts.push((prompt, first_settled()));
        }
        actor.native(run_batch(binding, 2, facts)).await?;
        actor.retire("parent exited").await;
        assert!(peer.commands.recv().await.is_none());
        assert_eq!(
            lease.delivery(delivery.operation.clone()).await?,
            Some(delivery.clone())
        );
        assert!(!actor.shutdown_idle());
        assert!(submit(&mut actor, "blocked").await.is_err());
        assert!(actor.submission_projection().is_empty());
        if !settled {
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(60)).await;
            assert!(
                actor.shutdown_idle(),
                "persistent write errors must allow shutdown"
            );
            tokio::time::resume();
        }
        db.execute_batch("DROP TRIGGER fail_steer")?;
        if settled {
            actor.reconcile_history().await?;
            assert!(actor.shutdown_idle());
            assert!(lease.requires_fresh_binding().await?);
        }
        submit(&mut actor, "fresh").await?;
        let saved = lease.delivery(delivery.operation).await?.unwrap();
        assert_eq!(
            saved.state,
            if settled {
                DeliveryState::Settled
            } else {
                DeliveryState::Accepted
            }
        );
        let mut replacement = attach(&mut actor, Ok(())).await?;
        actor
            .native(run_batch(binding, 3, vec![(steer, consumed)]))
            .await?;
        actor.dispatch_queued().await?;
        assert!(
            matches!(dispatched(&mut replacement).await, RuntimeCommand::Agent(AgentRequest::Input { prompt }) if prompt.plain_text() == Some("fresh"))
        );
        actor.stop_worker().await;
        assert!(replacement.commands.recv().await.is_none());
        let records = lease
            .records(lease.watermark().await?, Default::default())
            .await?;
        let users = records
            .records
            .into_iter()
            .filter_map(|(_, r)| match r.content {
                RecordContent::User { text } => Some((text, r.binding, r.run)),
                _ => None,
            })
            .collect::<Vec<_>>();
        let DeliveryKind::Input { run } = delivery.kind else {
            unreachable!()
        };
        assert_eq!(users.len(), 2);
        assert_eq!(users[1], ("next".into(), delivery.binding, Some(run)));
    }
    Ok(())
}

#[tokio::test]
async fn late_unwritten_steer_write_preserves_the_original_submission_after_run_end(
) -> anyhow::Result<()> {
    use e_runtime::agent::TimelineFact;
    for backend in [BackendId::Codex, BackendId::Pi] {
        let root = tempfile::tempdir()?;
        let (mut actor, mut peer) = queued_for(root.path(), backend).await?;
        let binding = actor.binding().unwrap();
        let prompt = actor.scheduler.foreground().unwrap().operation;
        let id = actor.submission_projection()[0].id;
        let (steer, delivery, db) = failing_steer_write(&mut actor, &mut peer).await?;
        let end = Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Timeline(
            TimelineEvent::Append(timeline(TimelineFact::RunFinished)),
        )));
        actor
            .native(run_batch(
                binding,
                2,
                vec![
                    (prompt, end),
                    (prompt, status(AgentStatus::Idle)),
                    (prompt, first_settled()),
                ],
            ))
            .await?;
        let refusal = || {
            Fact::Refused(Refusal::Unavailable {
                reason: HoldReason::NoForeground,
                observed_revision: 0,
            })
        };
        actor
            .native(batch(
                binding,
                3,
                Some(RunKey(99)),
                vec![(steer, refusal())],
            ))
            .await?;
        // The operation alone is not a run identity, even after the foreground retired.
        let unscoped = Fact::evidence(RuntimeEventKind::SteerConsumed(user_message("next")));
        actor
            .native(batch(binding, 4, None, vec![(steer, unscoped)]))
            .await?;
        actor.dispatch_queued().await?;
        assert_eq!(
            actor.submission_projection()[0].phase,
            SubmissionPhase::Steering
        );
        actor
            .native(run_batch(binding, 5, vec![(steer, refusal())]))
            .await?;
        actor.dispatch_queued().await?;
        assert!(peer.commands.is_empty());
        db.execute_batch("DROP TRIGGER fail_steer")?;
        submit(&mut actor, "tail").await?;
        assert_eq!(
            actor
                .lease
                .as_ref()
                .unwrap()
                .delivery(delivery.operation)
                .await?
                .unwrap()
                .state,
            crate::storage::DeliveryState::Rejected
        );
        actor.dispatch_queued().await?;
        assert!(
            matches!(dispatched(&mut peer).await, RuntimeCommand::Agent(AgentRequest::Input { prompt }) if prompt.plain_text() == Some("next"))
        );
        assert_eq!(actor.submission_projection()[0].id, id);
        actor.stop_worker().await;
        assert!(peer.commands.recv().await.is_none());
    }
    Ok(())
}

#[tokio::test]
async fn steer_write_repair_never_revives_withdrawn_or_stopped_input() -> anyhow::Result<()> {
    for stop in [true, false] {
        let root = tempfile::tempdir()?;
        let (mut actor, mut peer) = queued_for(root.path(), BackendId::Pi).await?;
        let binding = actor.binding().unwrap();
        let (out, _updates) = mpsc::channel(32);
        actor.subscriptions.register(7, None, None, out, None);
        actor.subscriptions.take_control(7)?;
        let (target, delivery, db) = failing_steer_write(&mut actor, &mut peer).await?;
        let receipt = if stop {
            control(&mut actor, 8, Action::StopMain).await;
            assert!(matches!(
                dispatched(&mut peer).await,
                RuntimeCommand::Agent(AgentRequest::Interrupt)
            ));
            (target, Fact::evidence(RuntimeEventKind::SteerDeferred))
        } else {
            let submission = actor.submission_projection()[0].id;
            control(
                &mut actor,
                8,
                Action::WithdrawAsap {
                    submission,
                    confirmation: None,
                },
            )
            .await;
            let withdrawal = envelope(&mut peer).await;
            assert!(
                matches!(withdrawal.command, RuntimeCommand::CancelSteer {target: op} if op == target)
            );
            (withdrawal.operation, Fact::Withdrawn { target })
        };
        actor.native(run_batch(binding, 2, vec![receipt])).await?;
        db.execute_batch("DROP TRIGGER fail_steer")?;
        submit(&mut actor, "tail").await?;
        assert_eq!(
            actor
                .lease
                .as_ref()
                .unwrap()
                .delivery(delivery.operation)
                .await?
                .unwrap()
                .state,
            crate::storage::DeliveryState::Rejected
        );
        let queued = actor.submission_projection();
        let expected = if stop {
            vec!["tail"]
        } else {
            vec!["last", "tail"]
        };
        assert_eq!(
            queued.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
            expected
        );
        actor.stop_worker().await;
        assert!(peer.commands.recv().await.is_none());
    }
    Ok(())
}

async fn control(actor: &mut Actor, id: u64, action: Action) {
    actor
        .message(
            7,
            ClientMessage::Act {
                generation: actor.subscriptions.generation(),
                id,
                binding: actor.binding(),
                action,
            },
            None,
        )
        .await;
}

#[tokio::test]
async fn stale_assignment_stop_preserves_the_new_run_and_its_queued_prompts() -> anyhow::Result<()>
{
    let root = tempfile::tempdir()?;
    let (mut actor, mut peer) = queued_steer(root.path()).await?;
    let (tx, mut replies) = mpsc::channel(16);
    actor.subscriptions.register(7, None, None, tx, None);
    actor.subscriptions.take_control(7)?;
    let pending = actor.submission_projection();
    assert_eq!(pending.len(), 2);
    control(
        &mut actor,
        8,
        Action::StopAssignment {
            task: e_runtime::bot::Stop {
                task: "a".repeat(32),
                owner: "b".repeat(32),
                dispatch: "c".repeat(32),
            },
        },
    )
    .await;
    assert!(std::iter::from_fn(|| replies.try_recv().ok()).any(|msg| {
        matches!(&*msg, ServerMessage::Reply { id: 8, error: Some(message) } if message.contains("Assignment changed"))
    }));
    assert_eq!(actor.submission_projection(), pending);
    control(&mut actor, 9, Action::StopMain).await;
    assert!(matches!(
        dispatched(&mut peer).await,
        RuntimeCommand::Agent(AgentRequest::Interrupt)
    ));
    assert!(actor.submission_projection().is_empty());
    Ok(())
}

#[tokio::test]
async fn overloaded_dispatch_preserves_stop_and_shutdown_without_preparing_a_delivery(
) -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let (mut actor, mut peer) = queued_steer(root.path()).await?;
    let sender = actor.bindings.worker().unwrap().command_sender();
    let mut permits = Vec::new();
    for lane in [e_runtime::Lane::Ordinary, e_runtime::Lane::Control] {
        while let Ok(permit) = sender.try_reserve(lane) {
            permits.push(permit);
        }
        assert!(matches!(
            sender.try_reserve(lane),
            Err(e_runtime::SubmitError::Full)
        ));
    }
    for _ in 0..e_runtime::EVENT_CAPACITY {
        peer.events
            .send(
                None,
                RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Status(
                    AgentStatus::Running,
                ))),
            )
            .await?;
    }
    actor.dispatch_queued().await?;
    let rows = actor.submission_projection();
    assert_eq!(rows[0].phase, SubmissionPhase::Waiting);
    assert!(
        peer.commands.try_recv().is_err(),
        "overloaded steering must not write"
    );
    assert_eq!(
        actor.lease.as_ref().unwrap().unsettled(None).await?.len(),
        1
    );
    let (tx, mut replies) = mpsc::channel(16);
    actor.subscriptions.register(7, None, None, tx, None);
    actor.subscriptions.take_control(7)?;
    control(&mut actor, 8, Action::StopMain).await;
    assert!(matches!(
        dispatched(&mut peer).await,
        RuntimeCommand::Agent(AgentRequest::Interrupt)
    ));
    assert!(actor.submission_projection().is_empty());
    assert!(std::iter::from_fn(|| replies.try_recv().ok())
        .any(|msg| matches!(*msg, ServerMessage::Reply { id: 8, error: None })));
    timeout(Duration::from_secs(5), actor.stop_worker()).await?;
    assert!(!actor.bindings.cleanup_unconfirmed());
    Ok(())
}

#[tokio::test]
async fn review_cannot_outlive_a_retired_binding() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let (mut actor, mut peer) = queued_steer(root.path()).await?;
    actor.dispatch_queued().await?;
    dispatched(&mut peer).await;
    let old = actor.binding().unwrap();
    let target = actor.scheduler.steer().unwrap();
    let submission = actor.scheduler.head().unwrap().id;
    let (tx, mut replies) = mpsc::channel(64);
    actor.subscriptions.register(7, None, None, tx, None);
    actor.subscriptions.take_control(7)?;
    control(
        &mut actor,
        8,
        Action::WithdrawAsap {
            submission,
            confirmation: None,
        },
    )
    .await;
    assert!(
        matches!(dispatched(&mut peer).await, RuntimeCommand::CancelSteer { target: t } if t == target)
    );
    let attempt = actor.scheduler.withdrawal_attempt().unwrap();
    actor
        .native(run_batch(
            old,
            2,
            vec![(
                attempt,
                Fact::ReviewRequired {
                    target,
                    group: true,
                },
            )],
        ))
        .await?;
    let token = std::iter::from_fn(|| replies.try_recv().ok())
        .find_map(|msg| match msg.as_ref() {
            ServerMessage::WithdrawalRequired { id: 8, review } => Some(review.token),
            _ => None,
        })
        .expect("private approval");
    actor.retire("worker lost during approval").await;
    submit(&mut actor, "replacement").await?;
    let mut replacement = install(&mut actor, Ok(())).await?;
    assert_ne!(actor.binding(), Some(old));
    actor
        .native(run_batch(
            old,
            3,
            vec![(attempt, Fact::Withdrawn { target })],
        ))
        .await?;
    control(
        &mut actor,
        10,
        Action::WithdrawAsap {
            submission,
            confirmation: Some(token),
        },
    )
    .await;
    let answers: Vec<_> = std::iter::from_fn(|| replies.try_recv().ok())
        .filter_map(|msg| match msg.as_ref() {
            ServerMessage::Reply { id, error } => Some((*id, error.is_some())),
            ServerMessage::WithdrawalRequired { .. } => panic!("leaked old review"),
            _ => None,
        })
        .collect();
    assert_eq!(answers, [(10, true)]);
    assert_eq!(
        actor
            .submission_projection()
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>(),
        ["last", "replacement"]
    );
    actor.stop_worker().await;
    assert!(replacement.commands.recv().await.is_none());
    Ok(())
}

#[tokio::test]
async fn stop_overtakes_withdrawal_before_the_initial_reply() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let (mut actor, mut received) = queued_steer(root.path()).await?;
    actor.dispatch_queued().await?;
    assert!(matches!(
        dispatched(&mut received).await,
        RuntimeCommand::Agent(AgentRequest::Steer { .. })
    ));
    let target = actor.scheduler.steer().unwrap();
    let submission = actor.scheduler.head().unwrap().id;
    let (tx, mut replies) = mpsc::channel(32);
    actor.subscriptions.register(7, None, None, tx, None);
    actor.subscriptions.take_control(7)?;
    control(
        &mut actor,
        8,
        Action::WithdrawAsap {
            submission,
            confirmation: None,
        },
    )
    .await;
    assert!(
        matches!(dispatched(&mut received).await, RuntimeCommand::CancelSteer{target:t} if t==target)
    );
    let withdrawal = actor.scheduler.withdrawal_attempt().unwrap();
    control(&mut actor, 9, Action::StopMain).await;
    assert!(matches!(
        dispatched(&mut received).await,
        RuntimeCommand::Agent(AgentRequest::Interrupt)
    ));
    actor
        .native(run_batch(
            actor.binding().unwrap(),
            2,
            vec![(
                withdrawal,
                Fact::ReviewRequired {
                    target,
                    group: true,
                },
            )],
        ))
        .await?;
    let mut answers = Vec::new();
    while let Ok(message) = replies.try_recv() {
        match message.as_ref() {
            ServerMessage::Reply { id, error } => answers.push((*id, error.is_some())),
            ServerMessage::WithdrawalRequired { .. } => panic!("stopped review was revived"),
            _ => (),
        }
    }
    assert_eq!(answers, [(8, true), (9, false)]);
    assert_eq!(
        actor.lease.as_ref().unwrap().unsettled(None).await?.len(),
        2
    );
    actor.stop_worker().await;
    Ok(())
}

async fn completed_command(actor: &Actor, epoch: i64) -> anyhow::Result<TaskId> {
    use crate::storage::{
        CallbackIdentity, CallbackPolicy, RunId, TaskAdmission, TaskChildState::*,
    };
    let lease = actor.lease.as_ref().unwrap();
    let id = TaskId::random()?;
    lease
        .queue_command(TaskAdmission {
            id: id.clone(),
            parent_binding: actor.log.as_ref().unwrap().task_parent().0,
            parent_epoch: epoch,
            parent_run: Some(RunId::random()?),
            target_agent: "command".into(),
            workspace: actor.cwd.clone(),
            prompt_summary: "fixture".into(),
            callback: CallbackPolicy::Portable(CallbackIdentity {
                label: "command".into(),
                backend: "pi".into(),
                model: None,
                branch: None,
            }),
        })
        .await?;
    lease
        .transition_task_child(id.clone(), Queued, Running, None, None)
        .await?;
    lease
        .transition_task_child(id.clone(), Running, Completed, Some("marker".into()), None)
        .await?;
    Ok(id)
}

fn successful_turn_end() -> Fact {
    let end = timeline(e_runtime::agent::TimelineFact::TurnEnd {
        reason: Some("completed".into()),
        error_message: None,
        error_code: None,
    });
    Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Timeline(
        TimelineEvent::Append(end),
    )))
}

#[tokio::test]
async fn bundled_input_write_survives_parent_exit_without_reclaiming_old_results(
) -> anyhow::Result<()> {
    use crate::storage::{DeliveryState, TaskDeliveryState};
    for retired_claim in [false, true] {
        let root = tempfile::tempdir()?;
        let (mut actor, mut peer) = conversation(root.path(), BackendId::Codex, Ok(())).await?;
        let lease = actor.lease.clone().unwrap();
        let task = completed_command(&actor, 1).await?;
        actor.restore_returns().await?;
        submit(&mut actor, "first").await?;
        actor.dispatch_queued().await?;
        let sent = envelope(&mut peer).await;
        assert!(
            matches!(sent.command, RuntimeCommand::Agent(AgentRequest::Input { prompt }) if prompt.plain_text().unwrap().contains("marker"))
        );
        let op = sent.operation;
        let input = lease.unsettled(None).await?.remove(0);
        let db = rusqlite::Connection::open(actor.store.root.join("history.sqlite3"))?;
        db.execute_batch("CREATE TRIGGER fail_input BEFORE UPDATE OF state ON deliveries BEGIN SELECT RAISE(ABORT,'offline'); END;")?;
        actor
            .native(run_batch(
                actor.binding().unwrap(),
                1,
                vec![
                    (op, Fact::Reserved),
                    (
                        op,
                        interaction(InteractionEvent::PromptDispatched {
                            session_id: "native".into(),
                            request_id: "first".into(),
                            record_id: None,
                        }),
                    ),
                    (
                        op,
                        interaction(InteractionEvent::PromptAdmission {
                            session_id: "native".into(),
                            request_id: "first".into(),
                            expects_run: true,
                        }),
                    ),
                    (op, successful_turn_end()),
                    (op, first_settled()),
                ],
            ))
            .await?;
        if retired_claim {
            lease.retire_return_endpoint(vec![]).await?;
        }
        actor.retire("exit after settlement").await;
        db.execute_batch("DROP TRIGGER fail_input")?;
        submit(&mut actor, "fresh").await?;
        let saved = lease.delivery(input.operation).await?.unwrap();
        assert_eq!(
            saved.state,
            if retired_claim {
                DeliveryState::Accepted
            } else {
                DeliveryState::Settled
            }
        );
        assert_eq!(
            lease.task(task.clone()).await?.unwrap().delivery_state,
            if retired_claim {
                TaskDeliveryState::Unreconciled
            } else {
                TaskDeliveryState::Consumed
            }
        );
        let history = lease.recent_records(None).await?;
        let [(_, LocalRecord::Captured(user)), (_, LocalRecord::Captured(batch))] =
            history.entries.as_slice()
        else {
            panic!("expected only the original input and its callback group");
        };
        assert!(matches!(&user.content, RecordContent::User { text } if text == "first"));
        assert!(
            matches!(&batch.content, RecordContent::CallbackBatch { rows } if rows.len() == 1 && rows[0].task == task.as_str())
        );
        let mut replacement = attach(&mut actor, Ok(())).await?;
        actor.dispatch_queued().await?;
        assert!(
            matches!(dispatched(&mut replacement).await, RuntimeCommand::Agent(AgentRequest::Input { prompt }) if prompt.plain_text() == Some("fresh"))
        );
        actor.stop_worker().await;
        assert!(replacement.commands.recv().await.is_none());
    }
    Ok(())
}

#[tokio::test]
async fn a_local_settlement_outage_does_not_invalidate_a_confirmed_callback() -> anyhow::Result<()>
{
    use crate::storage::TaskDeliveryState;
    let root = tempfile::tempdir()?;
    let (mut actor, mut peer) = conversation(root.path(), BackendId::Codex, Ok(())).await?;
    let binding = actor.binding().unwrap();
    let bridge = crate::delegation::Bridge::shared_mcp(BackendId::Codex, false, false).await?;
    let lease = actor.lease.clone().unwrap();
    let id = completed_command(&actor, bridge.task_epoch() as i64).await?;
    actor.tasks.bridge = Some((binding, bridge));
    actor.refresh_returns().await?;
    actor.offer_task_result().await?;
    let delivery = envelope(&mut peer).await;
    assert!(
        matches!(delivery.command, RuntimeCommand::Agent(AgentRequest::Input { prompt }) if prompt.plain_text().unwrap().contains("marker"))
    );
    let op = delivery.operation;
    actor
        .native(run_batch(
            binding,
            1,
            vec![
                (op, Fact::Reserved),
                (
                    op,
                    interaction(InteractionEvent::PromptDispatched {
                        session_id: "native".into(),
                        request_id: "callback".into(),
                        record_id: None,
                    }),
                ),
                (
                    op,
                    interaction(InteractionEvent::PromptAdmission {
                        session_id: "native".into(),
                        request_id: "callback".into(),
                        expects_run: true,
                    }),
                ),
            ],
        ))
        .await?;
    let db = rusqlite::Connection::open(root.path().join("state/history.sqlite3"))?;
    db.execute_batch("CREATE TRIGGER fail_final BEFORE UPDATE OF state ON deliveries WHEN NEW.state=4 BEGIN SELECT RAISE(ABORT, 'offline'); END;")?;
    actor
        .native(run_batch(
            binding,
            2,
            vec![
                (op, successful_turn_end()),
                (
                    op,
                    interaction(InteractionEvent::PromptSettlement {
                        session_id: "native".into(),
                        request_id: "callback".into(),
                        confirmed: true,
                    }),
                ),
            ],
        ))
        .await?;
    assert!(actor.log.as_ref().unwrap().persistence_pending());
    db.execute_batch("DROP TRIGGER fail_final")?;
    assert_eq!(
        lease.task(id).await?.unwrap().delivery_state,
        TaskDeliveryState::Consumed
    );
    submit(&mut actor, "next").await?;
    actor.dispatch_queued().await?;
    assert!(
        matches!(dispatched(&mut peer).await, RuntimeCommand::Agent(AgentRequest::Input { prompt }) if prompt.plain_text() == Some("next"))
    );
    actor.stop_worker().await;
    assert!(peer.commands.recv().await.is_none());
    Ok(())
}

#[test]
fn stalled_preview_preserves_tool_outcome_and_next_input() -> anyhow::Result<()> {
    use crate::storage::{LocalRecord, RecordContent};
    use e_runtime::{
        agent::ActivityState,
        shared_session::{ObservationStatus, ToolStatus},
        tool_observation::{Operation, Shell, ToolCall, ToolResult},
    };
    async fn exercise(root: &Path) -> anyhow::Result<()> {
        let (mut actor, mut peer) = queued_steer(root).await?;
        let binding = actor.binding().unwrap();
        let prompt = actor.scheduler.foreground().unwrap().operation;
        let (release, stalled) = tokio::sync::oneshot::channel::<()>();
        let blocker = tokio::task::spawn_blocking(move || stalled.blocking_recv());
        let (out, mut updates) = mpsc::channel(128);
        actor.subscriptions.register(9, None, None, out, None);
        let (slow, _unread) = mpsc::channel(1);
        actor.subscriptions.register(10, None, None, slow, None);
        let mut facts = Vec::new();
        let tool = |fact| {
            Fact::evidence(RuntimeEventKind::CapturedTool {
                record: timeline(fact),
                payload: serde_json::json!({"body":"private-marker"}),
            })
        };
        for n in 0..12 {
            let id = format!("cmd-{n}");
            let call = ToolCall::command(Shell::Bash, Some("echo test"), None)
                .invoke(&id, ActivityState::Running)
                .fact();
            let result = ToolResult::default().project(id, ActivityState::Failure, false);
            facts.extend([(prompt, tool(call)), (prompt, tool(result))]);
        }
        facts.push((prompt, first_settled()));
        let event = run_batch(binding, 2, facts);
        actor.native(event).await?;
        actor.dispatch_queued().await?;
        let next = dispatched(&mut peer).await;
        assert!(
            matches!(next, RuntimeCommand::Agent(AgentRequest::Input { prompt })
                    if prompt.plain_text() == Some("next"))
        );
        let page = actor.lease.as_ref().unwrap().recent_records(None).await?;
        let mut outcomes = Vec::new();
        for (_, entry) in page.entries {
            if let LocalRecord::Captured(record) = entry {
                if let RecordContent::ToolSummary { facts, preview, .. } = record.content {
                    assert_eq!(facts.status, ToolStatus::Failed);
                    assert_eq!(facts.operation, Some(Operation::Command));
                    outcomes.push(preview.is_some());
                }
            }
        }
        assert_eq!(
            outcomes.len(),
            12,
            "lost tool outcome while the preview writer was stalled"
        );
        assert!(outcomes.contains(&true) && outcomes.contains(&false));
        let mut notices = 0;
        while let Ok(message) = updates.try_recv() {
            assert!(!serde_json::to_string(message.as_ref())?.contains("private-marker"));
            let ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Session(SessionEvent::ExtensionStatus { key, text })),
                ..
            } = message.as_ref()
            else {
                continue;
            };
            if key == ObservationStatus::KEY
                && ObservationStatus::from_status(text.as_deref())
                    .is_some_and(ObservationStatus::is_preview_omission)
            {
                notices += 1;
            }
        }
        assert_eq!(notices, 1);
        assert_eq!(actor.binding(), Some(binding));
        std::fs::write(actor.store.root.join("snapshots"), b"not a directory")?;
        drop(release);
        let _ = blocker.await?;
        assert_eq!(
            tool_preview::failure(&mut actor.previews).await,
            Some(binding)
        );
        actor.stop_worker().await;
        Ok(())
    }

    let root = tempfile::tempdir()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()?;
    runtime.block_on(async { timeout(Duration::from_secs(10), exercise(root.path())).await? })
}

#[tokio::test]
async fn only_the_matching_receipt_repairs_a_missing_display_end() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let (mut actor, mut received) = queued_steer(root.path()).await?;
    let binding = actor.binding().unwrap();
    let prompt = actor.scheduler.foreground().unwrap().operation;
    let receipt = |sequence, request_id: &str| {
        run_batch(
            binding,
            sequence,
            vec![(
                prompt,
                interaction(InteractionEvent::PromptSettlement {
                    session_id: "native".into(),
                    request_id: request_id.into(),
                    confirmed: true,
                }),
            )],
        )
    };
    actor.native(receipt(2, "another-request")).await?;
    assert_eq!(
        actor.lease.as_ref().unwrap().unsettled(None).await?.len(),
        1
    );
    actor.native(receipt(3, "first")).await?;
    actor.native(receipt(3, "first")).await?;
    actor.dispatch_queued().await?;
    assert!(
        matches!(dispatched(&mut received).await, RuntimeCommand::Agent(AgentRequest::Input { prompt }) if prompt.plain_text() == Some("next"))
    );
    assert_eq!(
        actor.lease.as_ref().unwrap().unsettled(None).await?.len(),
        1
    );
    actor.stop_worker().await;
    Ok(())
}

#[tokio::test]
async fn lost_observer_ack_during_link_repair_never_repeats_the_next_input() -> anyhow::Result<()> {
    use e_runtime::{shared_session::ObservationStatus, ObservationLink};
    let root = tempfile::tempdir()?;
    let (mut actor, mut peer) = queued_steer(root.path()).await?;
    let binding = actor.binding().unwrap();
    let queued = actor.submission_projection()[0].id;
    let prompt = actor.scheduler.foreground().unwrap().operation;
    let receipt = run_batch(
        binding,
        2,
        vec![(
            prompt,
            interaction(InteractionEvent::PromptSettlement {
                session_id: "native".into(),
                request_id: "first".into(),
                confirmed: true,
            }),
        )],
    );
    peer.events.report_link(ObservationLink::Recovering {
        episode: 1,
        attempt: 2,
        limit: 3,
    });
    assert!(matches!(actor.bindings.next().await, Event::Health));
    assert_eq!(
        actor.observation_status(),
        ObservationStatus::Reconnecting { attempt: 2, max: 3 }
    );
    peer.events.send(None, receipt.kind).await?;
    let Event::Native(Some(event)) = actor.bindings.next().await else {
        panic!("lost receipt")
    };
    // Replace just the consumer after delivery but before the service acknowledges it.
    drop(actor.bindings.worker().unwrap().observe(None).unwrap());
    actor.native(event).await?;
    let Event::Native(Some(event)) = actor.bindings.next().await else {
        panic!("lost unacknowledged suffix")
    };
    actor.native(event).await?;
    actor.dispatch_queued().await?;
    assert!(peer.commands.is_empty());
    assert_eq!(actor.submission_projection()[0].id, queued);
    peer.events.report_link(ObservationLink::Restored);
    assert!(matches!(actor.bindings.next().await, Event::Health));
    actor.dispatch_queued().await?;
    actor.dispatch_queued().await?;
    assert!(
        matches!(dispatched(&mut peer).await, RuntimeCommand::Agent(AgentRequest::Input { prompt }) if prompt.plain_text() == Some("next"))
    );
    actor.stop_worker().await;
    assert!(peer.commands.recv().await.is_none());
    Ok(())
}

#[tokio::test]
async fn refused_steer_closes_only_its_delivery_and_waits_for_new_readiness() -> anyhow::Result<()>
{
    let root = tempfile::tempdir()?;
    let (mut actor, mut received) = queued_steer(root.path()).await?;
    let binding = actor.binding().unwrap();
    let batch = |sequence, facts| run_batch(binding, sequence, facts);
    let prompt = actor.scheduler.foreground().unwrap().operation;
    let ready = |revision| Fact::ReadinessChanged {
        condition: Condition::Steering,
        revision,
        ready: true,
    };
    let id = actor.scheduler.head().unwrap().id;
    for (sequence, refusal) in [
        (
            2,
            Refusal::Unavailable {
                reason: HoldReason::NotReady(Condition::Steering),
                observed_revision: 0,
            },
        ),
        (5, Refusal::Unsupported),
    ] {
        actor.dispatch_queued().await?;
        assert!(matches!(
            dispatched(&mut received).await,
            RuntimeCommand::Agent(AgentRequest::Steer { .. })
        ));
        let steer = actor.scheduler.steer().unwrap();
        if sequence == 5 {
            let (tx, mut replies) = mpsc::channel(16);
            actor.subscriptions.register(7, None, None, tx, None);
            actor.subscriptions.take_control(7)?;
            let withdraw = || Action::WithdrawAsap {
                submission: id,
                confirmation: None,
            };
            control(&mut actor, 8, withdraw()).await;
            assert!(
                matches!(dispatched(&mut received).await, RuntimeCommand::CancelSteer {target} if target==steer)
            );
            let child = actor.scheduler.withdrawal_attempt().unwrap();
            while let Ok(msg) = replies.try_recv() {
                assert!(!matches!(*msg, ServerMessage::Reply { .. }));
            }
            actor
                .native(batch(
                    3,
                    vec![
                        (steer, Fact::SteerNonRecallable),
                        (child, Fact::Refused(Refusal::Unsupported)),
                    ],
                ))
                .await?;
            assert!(matches!(
                *replies.try_recv()?,
                ServerMessage::Reply {
                    id: 8,
                    error: Some(_)
                }
            ));
            assert_eq!(
                actor.submission_projection()[0].phase,
                SubmissionPhase::Dispatched
            );
            assert_eq!(
                actor.lease.as_ref().unwrap().unsettled(None).await?.len(),
                2
            );
            control(&mut actor, 9, withdraw()).await;
            assert!(
                matches!(dispatched(&mut received).await,RuntimeCommand::CancelSteer{target} if target==steer)
            );
            let late = actor.scheduler.withdrawal_attempt().unwrap();
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(16)).await;
            actor
                .native(batch(
                    4,
                    vec![(
                        late,
                        Fact::ReviewRequired {
                            target: steer,
                            group: true,
                        },
                    )],
                ))
                .await?;
            tokio::time::resume();
            let mut timeouts = 0;
            while let Ok(msg) = replies.try_recv() {
                match msg.as_ref() {
                    ServerMessage::Reply {
                        id: 9,
                        error: Some(message),
                    } if message.contains("timed out") => timeouts += 1,
                    ServerMessage::WithdrawalRequired { .. } | ServerMessage::Reply { .. } => {
                        panic!("late review answered an expired private request")
                    }
                    _ => (),
                }
            }
            assert_eq!(timeouts, 1);
            assert_eq!(
                actor.submission_projection()[0].phase,
                SubmissionPhase::Dispatched
            );
        }
        actor
            .native(batch(
                sequence,
                vec![(prompt, ready(sequence)), (steer, Fact::Refused(refusal))],
            ))
            .await?;
        assert_eq!(actor.scheduler.head().unwrap().id, id);
        assert_eq!(
            actor.lease.as_ref().unwrap().unsettled(None).await?.len(),
            1
        );
    }
    actor
        .native(batch(
            6,
            vec![(prompt, ready(5)), (prompt, status(AgentStatus::Running))],
        ))
        .await?;
    actor.dispatch_queued().await?;
    assert_eq!(
        actor
            .submission_projection()
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>(),
        ["next", "last"]
    );
    assert!(actor.scheduler.steer().is_none());
    actor
        .native(batch(
            7,
            vec![
                (prompt, status(AgentStatus::Idle)),
                (
                    prompt,
                    interaction(InteractionEvent::PromptSettlement {
                        session_id: "native".into(),
                        request_id: "first".into(),
                        confirmed: true,
                    }),
                ),
            ],
        ))
        .await?;
    actor.dispatch_queued().await?;
    assert!(
        matches!(dispatched(&mut received).await,RuntimeCommand::Agent(AgentRequest::Input{prompt}) if prompt.plain_text()==Some("next"))
    );
    assert_eq!(actor.scheduler.head().unwrap().id, id);
    actor.stop_worker().await;
    Ok(())
}

#[tokio::test]
async fn stop_all_before_acp_echo_preserves_unknown_delivery_but_discards_waiting_work(
) -> anyhow::Result<()> {
    for backend in [BackendId::Cursor, BackendId::Antigravity] {
        let root = tempfile::tempdir()?;
        let (mut actor, mut received) = conversation(root.path(), backend, Ok(())).await?;
        submit(&mut actor, "attempted").await?;
        actor.dispatch_queued().await?;
        assert!(matches!(
            dispatched(&mut received).await,
            RuntimeCommand::Agent(AgentRequest::Input { .. })
        ));
        submit(&mut actor, "must drop").await?;
        actor.stop_all().await?;
        assert!(matches!(
            dispatched(&mut received).await,
            RuntimeCommand::Agent(AgentRequest::Interrupt)
        ));

        actor.retire("fixture omitted the echo").await;
        actor.stop_all().await?; // a retired Uncertain head cannot be withdrawn
        let queue = actor.submission_projection();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].phase, SubmissionPhase::Uncertain);
        submit(&mut actor, "only new input").await?;
        let queue = actor.submission_projection();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].text, "only new input");
        assert!(actor.bindings.fresh());
    }
    Ok(())
}

#[tokio::test]
async fn stop_all_discards_unsent_input_during_native_model_confirmation() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let backend = BackendId::Cursor;
    let (mut actor, mut received) = conversation(root.path(), backend, Ok(())).await?;
    let model = ModelSelection {
        provider: "fixture".into(),
        model: "new-model".into(),
        reasoning_effort: None,
    };
    actor
        .submit_ordinary(
            None,
            "never dispatch".into(),
            Route {
                backend,
                model: Some(model.clone()),
            },
            PromptDelivery::AfterTurn,
        )
        .await?;
    actor.dispatch_queued().await?;
    assert!(matches!(
        dispatched(&mut received).await,
        RuntimeCommand::Agent(AgentRequest::ModelSet { .. })
    ));
    let operation = actor.operations.route().expect("model operation").operation;
    let binding = actor.binding().unwrap();
    let key = ApprovalKey {
        binding,
        request_id: "background".into(),
    };
    let review = e_runtime::ApprovalReview {
        key: key.clone(),
        action: e_runtime::ApprovalAction::Command,
        scope: e_runtime::ApprovalScope::Once,
        fields: vec![e_runtime::ApprovalField {
            label: "Command".into(),
            value: "fixture".into(),
        }],
        automation: Some(e_runtime::ToolOperation::Native),
        reason: None,
        policy_reason: None,
        child_task: None,
    };
    actor
        .native(batch(
            binding,
            1,
            None,
            vec![(
                OperationId(0),
                interaction(InteractionEvent::Approval {
                    id: key.request_id.clone(),
                    capability: e_runtime::agent::ToolCapability::Generic,
                    label: "Background command".into(),
                    reason: String::new(),
                    review: Some(review),
                }),
            )],
        ))
        .await?;
    assert!(
        matches!(dispatched(&mut received).await, RuntimeCommand::Agent(AgentRequest::DecideApproval { key: k, decision:e_runtime::ApprovalDecision::Approve }) if k == key)
    );
    actor
        .native(batch(
            binding,
            2,
            None,
            vec![
                (
                    OperationId(0),
                    interaction(InteractionEvent::ApprovalWithdrawn { key }),
                ),
                (
                    operation,
                    Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Catalog(
                        CatalogEvent::Models {
                            providers: vec![],
                            current: Some(model.clone()),
                        },
                    ))),
                ),
            ],
        ))
        .await?;
    actor.dispatch_queued().await?;
    assert!(received.commands.is_empty());
    actor.stop_all().await?;
    assert!(actor.submission_projection().is_empty());
    actor
        .native(batch(
            binding,
            3,
            None,
            vec![(operation, Fact::RouteConfirmed(model.clone()))],
        ))
        .await?;
    actor.dispatch_queued().await?;
    assert!(actor
        .lease
        .as_ref()
        .unwrap()
        .unsettled(None)
        .await?
        .is_empty());
    assert_eq!(actor.send_model, Some(model));
    actor.stop_worker().await;
    Ok(())
}

#[tokio::test]
async fn lost_control_disposition_neither_replies_twice_nor_releases_input() -> anyhow::Result<()> {
    use e_runtime::shared_session::NativeControl;
    let root = tempfile::tempdir()?;
    let (mut actor, mut peer) = conversation(root.path(), BackendId::Codex, Ok(())).await?;
    let binding = actor.binding().unwrap();
    let (tx, mut replies) = mpsc::channel(32);
    actor.subscriptions.register(7, None, None, tx, None);
    actor.subscriptions.take_control(7)?;
    let compact = || NativeControl::Compact {
        instructions: String::new(),
    };
    control(&mut actor, 8, Action::NativeControl { control: compact() }).await;
    assert!(
        matches!(dispatched(&mut peer).await,RuntimeCommand::NativeControl(NativeControl::Compact{instructions}) if instructions.is_empty())
    );
    let operation = actor.operations.control().unwrap().operation;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(16)).await;
    actor.expire_private();
    tokio::time::resume();
    submit(&mut actor, "held prompt").await?;
    actor.dispatch_queued().await?;
    assert!(peer.commands.is_empty());
    actor
        .native(batch(
            binding,
            1,
            None,
            vec![
                (operation, Fact::ControlAccepted),
                (operation, Fact::ControlUnconfirmed),
            ],
        ))
        .await?;
    actor.dispatch_queued().await?;
    assert!(peer.commands.is_empty());
    let mut errors = Vec::new();
    let mut held = false;
    while let Ok(msg) = replies.try_recv() {
        match msg.as_ref() {
            ServerMessage::Reply { id, error } => {
                assert_eq!(*id, 8);
                errors.push(error.clone().unwrap());
            }
            ServerMessage::Update {
                update: Update::Failure(message),
                ..
            } => held |= message.contains("held"),
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Session(SessionEvent::ControlPending(false))),
                ..
            } => panic!("lost reply released barrier"),
            _ => (),
        }
    }
    assert!(held && matches!(&errors[..],[e] if e.contains("timed out")));
    actor
        .native(batch(
            binding,
            2,
            None,
            vec![(
                operation,
                Fact::evidence(RuntimeEventKind::NativeControlFinished),
            )],
        ))
        .await?;
    actor.settle_control().await?;
    actor.dispatch_queued().await?;
    assert!(
        matches!(dispatched(&mut peer).await,RuntimeCommand::Agent(AgentRequest::Input{prompt}) if prompt.plain_text() == Some("held prompt"))
    );
    assert!(!std::iter::from_fn(|| replies.try_recv().ok())
        .any(|msg| matches!(*msg, ServerMessage::Reply { .. })));
    actor.stop_worker().await;
    Ok(())
}

#[tokio::test]
async fn pi_loss_preserves_confirmed_exit_but_never_reports_a_channel_close_as_cancellation(
) -> anyhow::Result<()> {
    use crate::delegation::{command, Parent};
    use crate::storage::{
        CallbackIdentity, CallbackPolicy, TaskChildState, TaskDeliveryState, TaskId,
    };
    let root = tempfile::tempdir()?;
    let (mut actor, _peer) = conversation(root.path(), BackendId::Pi, Ok(())).await?;
    let lease = actor.lease.clone().unwrap();
    let parent = Parent {
        binding: actor.log.as_ref().unwrap().task_parent().0,
        epoch: 1,
        run: None,
    };
    let finished = TaskId::random()?;
    let lost = TaskId::random()?;
    for id in [&finished, &lost] {
        let spec = command::Spec {
            id: id.clone(),
            cwd: actor.cwd.clone(),
            command: "fixture".into(),
            timeout: 30,
            log: command::log_path(&actor.store.root, &actor.id, id),
        };
        let policy = CallbackPolicy::Portable(CallbackIdentity {
            label: "Probe".into(),
            backend: "pi".into(),
            model: None,
            branch: None,
        });
        actor
            .tasks
            .coordinator
            .start_command(&lease, &parent, spec, policy)
            .await?;
        let done = id == &finished;
        actor
            .tasks
            .coordinator
            .pi_output(id, "log tail".into(), true, done, done.then_some(7))
            .await?;
    }
    actor.retire("Pi worker exited").await;
    while actor.tasks.coordinator.has_live_children() {
        let progress = timeout(Duration::from_secs(3), actor.tasks.coordinator.next(None)).await?;
        actor.task_progress(progress).await?;
    }
    let row = lease.task(lost).await?.unwrap();
    assert_eq!(
        (row.child_state, row.delivery_state),
        (TaskChildState::Uncertain, TaskDeliveryState::Unreconciled)
    );
    let page = lease.ready_returns(None, true, 0, None, 4).await?;
    assert!(
        matches!(page.rows.as_slice(),[r] if r.task.id==finished && r.task.child_state==TaskChildState::Failed)
    );
    let data: serde_json::Value =
        serde_json::from_str(page.rows[0].task.result_summary.as_ref().unwrap())?;
    assert_eq!(data["exit_code"], 7);
    assert_eq!(data["output"], "log tail");
    Ok(())
}

#[tokio::test]
async fn cold_dsh_send_keeps_queue_and_watch_private_until_the_complete_bundle_fits(
) -> anyhow::Result<()> {
    use crate::storage::{
        CallbackIdentity, CallbackPolicy, TaskAdmission, TaskChildState::*, TaskDeliveryState,
        TaskId, WATCH_TARGET,
    };
    use e_runtime::agent::{ModelDescriptor, ModelProvider};
    let root = tempfile::tempdir()?;
    let (mut original, _) = conversation(root.path(), BackendId::Dsh, Ok(())).await?;
    let lease = original.lease.clone().unwrap();
    let binding = original.log.as_ref().unwrap().task_parent().0;
    let entry = |id: TaskId, kind: &str| TaskAdmission {
        id,
        parent_binding: binding.clone(),
        parent_epoch: 1,
        parent_run: None,
        target_agent: kind.into(),
        workspace: original.cwd.clone(),
        prompt_summary: serde_json::json!({"conversation_id":"private target"}).to_string(),
        callback: CallbackPolicy::Portable(CallbackIdentity {
            label: "fixture".into(),
            backend: "pi".into(),
            model: None,
            branch: None,
        }),
    };
    let watch = TaskId::random()?;
    lease
        .queue_watch(entry(watch.clone(), WATCH_TARGET))
        .await?;
    lease
        .transition_task_child(
            watch.clone(),
            Running,
            Completed,
            Some("private notification".into()),
            None,
        )
        .await?;
    let oversized = TaskId::random()?;
    let command = TaskId::random()?;
    for (id, body) in [
        (&oversized, "x".repeat(5000)),
        (&command, "failed </e_command_result>".into()),
    ] {
        lease.queue_command(entry(id.clone(), "command")).await?;
        lease
            .transition_task_child(id.clone(), Queued, Running, None, None)
            .await?;
        lease
            .transition_task_child(id.clone(), Running, Failed, Some(body), None)
            .await?;
    }
    let (store, id) = (original.store.clone(), original.id.clone());
    original.stop_worker().await;
    drop(lease);
    drop(original);
    let mut actor = Actor::open(store, id, 2, None, BranchLaunch::default(), Weak::new()).await?;
    let lease = actor.lease.clone().unwrap();
    let (out, _updates) = mpsc::channel(16);
    let cold = actor.join(1, None, None, None, out).await?;
    let restored: Vec<_> = cold
        .initial
        .iter()
        .flat_map(|frame| match frame.as_ref() {
            ServerMessage::SnapshotChildTasks { tasks, .. } => tasks.as_slice(),
            ServerMessage::Update {
                update: Update::ChildTask(task),
                ..
            } => std::slice::from_ref(task),
            _ => &[],
        })
        .map(|task| task.task.as_str())
        .collect();
    assert_eq!(
        restored,
        [watch.as_str(), oversized.as_str(), command.as_str()]
    );
    actor.subscriptions.leave(1, true);
    let mut peer = attach(&mut actor, Ok(())).await?;
    actor.models = vec![ModelProvider {
        id: "test".into(),
        name: "test".into(),
        models: vec![ModelDescriptor {
            id: "small".into(),
            name: "small".into(),
            description: None,
            context_window: Some(1024),
            reasoning: None,
        }],
    }];
    actor.live_model = Some(ModelSelection {
        provider: "test".into(),
        model: "small".into(),
        reasoning_effort: None,
    });
    actor
        .submit_ordinary(
            None,
            "automatic".into(),
            Route {
                backend: BackendId::Dsh,
                model: None,
            },
            PromptDelivery::Asap,
        )
        .await?;
    actor.dispatch_queued().await?;
    assert!(peer.commands.is_empty());
    submit(&mut actor, "withdraw me").await?;
    let first = actor.scheduler.head().unwrap().id;
    actor.cancel_submission(first).await?;
    actor.dispatch_queued().await?;
    assert!(peer.commands.is_empty());
    submit(&mut actor, "Only summarize").await?;
    actor.dispatch_queued().await?;
    assert_eq!(
        actor.scheduler.head().unwrap().phase,
        SubmissionPhase::Failed
    );
    assert!(peer.commands.is_empty() && lease.unsettled(None).await?.is_empty());
    assert_eq!(
        lease
            .ready_returns(None, true, 0, None, 10)
            .await?
            .rows
            .len(),
        3
    );
    actor.discard_queued_callback(oversized.as_str()).await?;
    submit(&mut actor, "short").await?;
    let selected = actor.scheduler.head().unwrap().id;
    actor
        .edit_submission(7, selected, "short".into(), "Only summarize".into())
        .await?;
    actor.dispatch_queued().await?;
    let RuntimeCommand::Agent(AgentRequest::Input { prompt }) = dispatched(&mut peer).await else {
        panic!("expected ordinary input")
    };
    let wire = prompt.plain_text().unwrap();
    assert!(
        wire.starts_with("Only summarize")
            && !wire.contains("private")
            && !wire.contains("automatic")
    );
    assert_eq!(wire.matches(command.as_str()).count(), 1);
    assert_eq!(wire.matches("</e_command_result>").count(), 1);
    assert_eq!(
        actor
            .submission_projection()
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>(),
        ["Only summarize", "automatic"]
    );
    assert_eq!(
        lease.task(watch).await?.unwrap().delivery_state,
        TaskDeliveryState::Pending
    );
    assert_eq!(
        lease.task(command.clone()).await?.unwrap().delivery_state,
        TaskDeliveryState::Delivered
    );
    actor.retire("lost after dispatch").await;
    assert_eq!(
        lease.task(command).await?.unwrap().delivery_state,
        TaskDeliveryState::Unreconciled
    );
    Ok(())
}

#[tokio::test]
async fn cold_unknown_delivery_survives_failure_and_another_controller_send() -> anyhow::Result<()>
{
    let root = tempfile::tempdir()?;
    let (mut actor, mut peer) = conversation(root.path(), BackendId::Dsh, Ok(())).await?;
    submit(&mut actor, "lost reply").await?;
    actor.dispatch_queued().await?;
    dispatched(&mut peer).await;
    let old = actor
        .lease
        .as_ref()
        .unwrap()
        .unsettled(None)
        .await?
        .remove(0);
    use crate::storage::{RunId, TaskAdmission, TaskChildState::*, TaskId};
    let task = TaskId::random()?;
    let lease = actor.lease.as_ref().unwrap();
    lease
        .queue_command(TaskAdmission {
            callback: crate::storage::CallbackPolicy::Endpoint,
            id: task.clone(),
            parent_binding: old.binding.clone(),
            parent_epoch: 1,
            parent_run: Some(RunId::random()?),
            target_agent: "command".into(),
            prompt_summary: "old command".into(),
            workspace: root.path().into(),
        })
        .await?;
    lease
        .transition_task_child(task.clone(), Queued, Running, None, None)
        .await?;
    lease
        .transition_task_child(
            task.clone(),
            Running,
            Completed,
            Some("previous result".into()),
            None,
        )
        .await?;
    let (store, id) = (actor.store.clone(), actor.id.clone());
    actor.retire("connection lost").await;
    drop(actor);
    let mut actor = Actor::open(store, id, 2, None, BranchLaunch::default(), Weak::new()).await?;
    assert_eq!(actor.recovery_state(), RecoveryState::CleanupUnconfirmed);
    let lease = actor.lease.clone().unwrap();
    assert!(lease.has_unsettled_tasks().await?);
    let previous = lease.task(task.clone()).await?.unwrap().delivery_state;
    std::fs::remove_dir(&actor.cwd)?;
    submit(&mut actor, "first new request").await?;
    actor.dispatch_queued().await?;
    let failure = actor.scheduler.head().unwrap();
    assert_eq!(failure.phase, SubmissionPhase::Failed);
    assert!(failure
        .display
        .as_ref()
        .unwrap()
        .failure
        .as_deref()
        .unwrap()
        .contains("Saved workspace is unavailable"));
    std::fs::create_dir(&actor.cwd)?;
    submit(&mut actor, "second new request").await?;
    assert!(actor.bindings.fresh());
    let mut replacement = attach(&mut actor, Ok(())).await?;
    actor.dispatch_queued().await?;
    assert!(
        matches!(dispatched(&mut replacement).await, RuntimeCommand::Agent(AgentRequest::Input{prompt}) if prompt.plain_text()==Some("second new request"))
    );
    actor.dispatch_queued().await?;
    assert!(replacement.commands.is_empty());
    assert_eq!(lease.delivery(old.operation.clone()).await?, Some(old));
    assert_eq!(lease.task(task).await?.unwrap().delivery_state, previous);
    actor.stop_worker().await;
    Ok(())
}

#[tokio::test]
async fn force_end_keeps_unknown_outcome_but_allows_new_controller_input() -> anyhow::Result<()> {
    for (backend, cleaned) in [
        (BackendId::Cursor, true),
        (BackendId::Cursor, false),
        (BackendId::Dsh, true),
        (BackendId::Dsh, false),
    ] {
        let root = tempfile::tempdir()?;
        let cleanup = if cleaned {
            Ok(())
        } else {
            Err(RuntimeError::new(
                RuntimeErrorKind::CleanupUnconfirmed,
                "test worker has no cleanup proof",
            ))
        };
        let (mut actor, mut received) = conversation(root.path(), backend, cleanup).await?;
        submit(&mut actor, "possibly delivered").await?;
        actor.dispatch_queued().await?;
        assert!(matches!(
            dispatched(&mut received).await,
            RuntimeCommand::Agent(AgentRequest::Input { .. })
        ));
        submit(&mut actor, "discard on force end").await?;
        let binding = actor.binding();
        let (out, mut updates) = mpsc::channel(32);
        let joined = actor.join(1, None, None, None, out.clone()).await?;
        let ServerMessage::Attached { control, .. } = joined.initial[0].as_ref() else {
            panic!("missing attach")
        };
        let generation = control.generation;
        let force = |id, binding| ClientMessage::Act {
            generation,
            id,
            binding,
            action: Action::ForceEnd,
        };
        let reply = async |updates: &mut mpsc::Receiver<Wire>, request| {
            timeout(Duration::from_secs(5), async {
                while let Some(message) = updates.recv().await {
                    if let ServerMessage::Reply { id, error } = message.as_ref() {
                        assert_eq!(*id, request);
                        return error.clone();
                    }
                }
                panic!("missing force-end reply");
            })
            .await
            .unwrap()
        };
        actor.message(1, force(11, None), None).await;
        assert!(reply(&mut updates, 11)
            .await
            .unwrap()
            .contains("Stale native binding"));
        assert_eq!(actor.binding(), binding);
        actor.message(1, force(12, binding), None).await;
        assert_eq!(reply(&mut updates, 12).await.is_none(), cleaned);
        assert!(
            received.commands.recv().await.is_none(),
            "force ends the owned worker; no queued input is dispatched"
        );
        assert!(actor.binding().is_none());
        assert_eq!(actor.submission_projection().len(), 1);
        assert_eq!(
            actor.submission_projection()[0].phase,
            SubmissionPhase::Uncertain
        );
        let lease = actor.lease.as_ref().unwrap();
        assert_eq!(
            lease.unsettled(None).await?.is_empty(),
            backend == BackendId::Dsh && cleaned
        );
        assert!(
            lease.recent_records(None).await?.entries.is_empty(),
            "force end must not invent a user echo or terminal outcome"
        );
        assert_eq!(
            actor.recovery_state(),
            if cleaned {
                RecoveryState::FreshSend
            } else {
                RecoveryState::CleanupUnconfirmed
            }
        );
        submit(&mut actor, "new only").await?;
        assert!(actor.bindings.fresh());
        assert_eq!(actor.submission_projection().len(), 1);
        assert_eq!(actor.submission_projection()[0].text, "new only");
        assert!(actor.facts().check(Operation::Dispatch).is_ok());
    }
    Ok(())
}

mod observation;
