#![cfg(feature = "local")]

use e_runtime::{
    spawn_runtime, Binding, OperationId, RuntimeError, RuntimeErrorKind, RuntimeEventKind,
    EVENT_CAPACITY,
};

#[tokio::test]
async fn admitted_stop_overtakes_full_commands_but_never_targets_a_successor() {
    use e_runtime::{
        spawn_runtime_with_main_stop, AgentRequest, CommandEnvelope, RuntimeCommand,
        COMMAND_CAPACITY,
    };
    for active in [OperationId(1), OperationId(2)] {
        let (release, wait) = tokio::sync::oneshot::channel();
        let mut worker = spawn_runtime_with_main_stop(
            Binding {
                instance: 1,
                epoch: 2,
            },
            move |mut ep, mut stop| async move {
                wait.await.unwrap();
                let result = stop.recv(&mut ep.commands, Some(active)).await;
                if active == OperationId(1) {
                    assert!(matches!(
                        result,
                        Ok(Some(CommandEnvelope {
                            operation: OperationId(1000),
                            command: RuntimeCommand::Agent(AgentRequest::Interrupt)
                        }))
                    ));
                } else {
                    assert!(matches!(result, Err(OperationId(1000))));
                }
                assert_eq!(ep.commands.try_recv().unwrap().operation, OperationId(3));
                Ok(())
            },
        );
        let sender = worker.command_sender();
        for i in 0..COMMAND_CAPACITY {
            sender
                .try_send(CommandEnvelope {
                    operation: OperationId(3 + i as u64),
                    command: RuntimeCommand::Agent(AgentRequest::Ping),
                })
                .unwrap();
        }
        assert_eq!(sender.capacity(), 0);
        worker
            .try_stop_admitted(OperationId(1000), OperationId(1))
            .unwrap();
        assert!(worker
            .try_stop_admitted(OperationId(1001), OperationId(1))
            .is_err());
        release.send(()).unwrap();
        worker.shutdown().await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn terminal_failure_follows_a_full_event_queue_without_blocking_exit() {
    let mut worker = spawn_runtime(
        Binding {
            instance: 1,
            epoch: 1,
        },
        |ep| async move {
            for id in 0..EVENT_CAPACITY {
                ep.events
                    .send(
                        Some(OperationId(id as u64)),
                        RuntimeEventKind::Retrying(true),
                    )
                    .await?;
            }
            drop(ep.commands);
            Err(RuntimeError::new(
                RuntimeErrorKind::CleanupUnconfirmed,
                "cleanup failed",
            ))
        },
    );
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        worker.command_sender().closed(),
    )
    .await
    .unwrap();
    for id in 0..EVENT_CAPACITY {
        assert_eq!(
            worker.try_recv().unwrap().operation,
            Some(OperationId(id as u64))
        );
    }
    let failure = worker
        .try_recv()
        .expect("missing worker failure behind full queue");
    assert_eq!(failure.operation, None);
    assert!(
        matches!(failure.kind, RuntimeEventKind::Error(e) if e.kind == RuntimeErrorKind::CleanupUnconfirmed)
    );
    assert!(worker.recv().await.is_none());
    assert_eq!(
        worker.shutdown().await.unwrap_err().kind,
        RuntimeErrorKind::CleanupUnconfirmed
    );
}
