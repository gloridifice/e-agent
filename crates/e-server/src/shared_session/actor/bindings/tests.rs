use super::*;
use e_runtime::spawn_dispatch_runtime;

#[tokio::test]
async fn uncertain_source_retirement_does_not_authorize_candidate_dispatch() -> anyhow::Result<()> {
    let mut bindings = Bindings::open(None).await?;
    let source = spawn_dispatch_runtime(
        Binding {
            instance: 1,
            epoch: 1,
        },
        |mut endpoint| async move {
            let _ = endpoint.shutdown.wait_for(|stop| *stop).await;
            Err(RuntimeError::new(
                RuntimeErrorKind::Uncertain,
                "source work not settled",
            ))
        },
    );
    bindings.install(source, None).await?;
    let candidate = spawn_dispatch_runtime(
        Binding {
            instance: 1,
            epoch: 2,
        },
        |mut endpoint| async move {
            let _ = endpoint.shutdown.wait_for(|stop| *stop).await;
            Ok(())
        },
    );
    let destination = candidate.binding();
    assert!(bindings.install(candidate, None).await.is_err());
    assert_eq!(
        bindings.worker().map(RuntimeHandle::binding),
        Some(destination)
    );
    assert!(!bindings.cleanup_unconfirmed());
    bindings.stop().await?;
    Ok(())
}

#[tokio::test]
async fn process_cleanup_not_run_error_controls_the_recovery_hold() -> anyhow::Result<()> {
    use crate::shared_session::actor::eligibility::Hold;

    let tmp = tempfile::tempdir()?;
    for (instance, kind) in [
        RuntimeErrorKind::Uncertain,
        RuntimeErrorKind::CleanupUnconfirmed,
    ]
    .into_iter()
    .enumerate()
    {
        let backend = BackendId::Codex;
        let store = Store::open(Some(tmp.path().join(format!("state-{instance}")))).await?;
        let mut actor = Actor::open(
            store,
            ConversationId::random()?,
            instance as u64 + 1,
            Some(activation::New {
                project_approval: None,
                backend,
                cwd: Some(tmp.path().to_owned()),
                executable: None,
                route: None,
            }),
            BranchLaunch::default(),
            Weak::new(),
        )
        .await?;
        let worker = spawn_dispatch_runtime(
            Binding {
                instance: instance as u64 + 1,
                epoch: 1,
            },
            |mut endpoint| async move {
                let _ = endpoint.shutdown.wait_for(|stop| *stop).await;
                Err(RuntimeError::new(kind, "same diagnostic"))
            },
        );
        actor.bindings.install(worker, None).await?;
        actor.retire("native binding stopped").await;

        let blocks_recovery = kind == RuntimeErrorKind::CleanupUnconfirmed;
        assert_eq!(actor.shutdown_idle(), !blocks_recovery);
        assert_eq!(
            actor.facts().check(Operation::Dispatch),
            if blocks_recovery {
                Err(Hold::Cleanup)
            } else {
                Ok(())
            }
        );
        let result = actor
            .submit_ordinary(
                None,
                "synthetic recovery input".into(),
                Route {
                    backend,
                    model: None,
                },
                PromptDelivery::AfterTurn,
            )
            .await;
        assert_eq!(result.is_err(), blocks_recovery);
        assert_eq!(actor.scheduler.is_empty(), blocks_recovery);
        assert_eq!(actor.bindings.fresh(), !blocks_recovery);
    }
    Ok(())
}
