use super::*;
use e_runtime::{spawn_runtime, RuntimeError};
use std::path::Path;
use tokio::time::timeout;

async fn conversation(
    root: &Path,
    backend: BackendId,
    cleanup: Result<(), RuntimeError>,
) -> anyhow::Result<(Actor, mpsc::Receiver<RuntimeCommand>)> {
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
    let (log, _) = LiveTranscript::attach(
        actor.lease.clone().expect("reserved test lease"),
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
    let (observed, received) = mpsc::channel(8);
    let worker = spawn_runtime(actor.allocate_binding()?, |mut endpoint| async move {
        loop {
            tokio::select! {
                _ = endpoint.shutdown.wait_for(|stop| *stop) => return cleanup,
                Some(command) = endpoint.commands.recv() => {
                    observed.try_send(command.command).expect("test observes dispatch");
                }
            }
        }
    });
    actor.bindings.install(worker, None).await?;
    Ok((actor, received))
}

async fn submit(actor: &mut Actor, id: u64, text: &str) -> anyhow::Result<Option<ServerMessage>> {
    actor
        .submit_ordinary(
            id,
            None,
            text.into(),
            Route {
                backend: actor.backend,
                model: None,
            },
            PromptDelivery::AfterTurn,
        )
        .await
}

async fn dispatched(received: &mut mpsc::Receiver<RuntimeCommand>) -> RuntimeCommand {
    timeout(Duration::from_secs(5), received.recv())
        .await
        .expect("native command deadline")
        .expect("native command")
}

#[tokio::test]
async fn stop_all_before_acp_echo_preserves_unknown_delivery_but_discards_waiting_work(
) -> anyhow::Result<()> {
    for backend in [BackendId::Cursor, BackendId::Antigravity] {
        let root = tempfile::tempdir()?;
        let (mut actor, mut received) = conversation(root.path(), backend, Ok(())).await?;
        submit(&mut actor, 1, "attempted").await?;
        actor.dispatch_queued().await?;
        assert!(matches!(
            dispatched(&mut received).await,
            RuntimeCommand::Agent(AgentRequest::Input { .. })
        ));
        submit(&mut actor, 2, "must drop").await?;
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
        let fresh = submit(&mut actor, 3, "only new input").await?;
        assert!(matches!(
            fresh,
            Some(ServerMessage::RecoveryRequired { id: 3 })
        ));
        actor.confirm_recovery(3, false, (1, 1)).await?;
        assert_eq!(actor.submission_projection()[0].text, "attempted");
        assert!(matches!(
            submit(&mut actor, 4, "only new input").await?,
            Some(ServerMessage::RecoveryRequired { id: 4 })
        ));
        actor.confirm_recovery(4, true, (1, 1)).await?;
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
            1,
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
    actor.stop_all().await?;
    assert!(actor.submission_projection().is_empty());
    actor
        .confirm_live_model(
            Some(operation),
            &AgentEvent::Catalog(CatalogEvent::Models {
                providers: vec![],
                current: Some(model.clone()),
            }),
        )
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
async fn force_end_releases_only_verified_cleanup_and_does_not_settle_delivery(
) -> anyhow::Result<()> {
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
        submit(&mut actor, 1, "possibly delivered").await?;
        actor.dispatch_queued().await?;
        assert!(matches!(
            dispatched(&mut received).await,
            RuntimeCommand::Agent(AgentRequest::Input { .. })
        ));
        submit(&mut actor, 2, "discard on force end").await?;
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
            received.recv().await.is_none(),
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
        let next = submit(&mut actor, 13, "new only").await;
        if cleaned {
            assert!(matches!(
                next?,
                Some(ServerMessage::RecoveryRequired { id: 13 })
            ));
        } else {
            assert!(next.is_err());
        }
    }
    Ok(())
}
