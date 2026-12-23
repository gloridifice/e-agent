#![cfg(feature = "local")]

use e_runtime::{
    spawn_dispatch_runtime, Binding, OperationId, RuntimeError, RuntimeErrorKind, RuntimeEventKind,
    EVENT_CAPACITY,
};

#[tokio::test(start_paused = true)]
async fn terminal_failure_follows_a_full_event_queue_without_blocking_exit() {
    let mut worker = spawn_dispatch_runtime(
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
            drop(ep.ports);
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
