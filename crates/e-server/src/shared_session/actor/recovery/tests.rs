use super::*;
use e_runtime::{spawn_dispatch_runtime, RuntimeError};
use std::path::Path;
use tokio::time::timeout;

struct Peer {
    commands: mpsc::Receiver<RuntimeCommand>,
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
                .try_send(command.envelope.command)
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
    let bridge = crate::delegation::Bridge::shared_mcp(BackendId::Dsh, false).await?;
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
    let (mut actor, mut received) = conversation(root, BackendId::Cursor, Ok(())).await?;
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

#[tokio::test]
async fn refused_steer_closes_only_its_delivery_and_waits_for_new_readiness() -> anyhow::Result<()>
{
    let root = tempfile::tempdir()?;
    let (mut actor, mut received) = queued_steer(root.path()).await?;
    let binding = actor.binding().unwrap();
    let batch = |sequence, facts| run_batch(binding, sequence, facts);
    let prompt = actor.scheduler.foreground.unwrap().operation;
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
    actor.settle_control()?;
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
