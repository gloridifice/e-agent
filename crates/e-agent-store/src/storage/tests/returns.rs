use super::*;
use TaskChildState::*;
use TaskDeliveryState::*;

async fn bind(chat: &Conversation, old: Option<BindingId>) -> Result<BindingId> {
    let id = BindingId::random()?;
    chat.add_binding(Binding {
        id: id.clone(),
        agent_instance: "pi".into(),
        compatibility: "test".into(),
        native: None,
    })
    .await?;
    chat.activate(old, id.clone(), RecordId::random()?).await?;
    Ok(id)
}

async fn command(
    chat: &Conversation,
    binding: &BindingId,
    root: &std::path::Path,
) -> Result<TaskId> {
    let task = TaskId::random()?;
    chat.queue_command(TaskAdmission {
        id: task.clone(),
        parent_binding: binding.clone(),
        parent_epoch: 1,
        parent_run: None,
        target_agent: "command".into(),
        prompt_summary: "fixture".into(),
        workspace: root.into(),
        callback: CallbackPolicy::Portable(CallbackIdentity {
            label: "Build".into(),
            backend: "pi".into(),
            model: None,
            branch: None,
        }),
    })
    .await?;
    chat.transition_task_child(task.clone(), Queued, Running, None, None)
        .await?;
    Ok(task)
}

#[tokio::test]
async fn callback_cutoff_attempt_fences_and_late_stop_survive_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let state = dir.path().join("state");
    let store = Store::open(Some(state.clone())).await?;
    let id = ConversationId::random()?;
    let chat = store
        .create(id.clone(), dir.path().into(), "Commands".into())
        .await?;
    let binding = bind(&chat, None).await?;
    let destination = ReturnDestination {
        binding: binding.clone(),
        epoch: 1,
        watches: false,
    };
    let create = async || command(&chat, &binding, dir.path()).await;
    let a = create().await?;
    let b = create().await?;
    let c = create().await?;
    let finish = async |task: &TaskId| {
        chat.transition_task_child(task.clone(), Running, Failed, None, Some("nonzero".into()))
            .await
    };
    finish(&b).await?;
    let first = chat.ready_returns(None, false, 0, None, 1).await?;
    finish(&a).await?;
    assert!(chat
        .ready_returns(None, false, first.rows[0].sequence, Some(first.through), 8)
        .await?
        .rows
        .is_empty());
    let reserve = async |ids| {
        chat.claim_returns(ids, destination.clone(), ReturnMode::Steer)
            .await
    };
    assert!(reserve(vec![a.clone(), b.clone()]).await.is_err());
    let batch = reserve(vec![b.clone(), a.clone()]).await?;
    assert!(chat.discard_pending_callback(a.clone()).await?.is_empty());
    chat.finish_returns(vec![batch.clone()], ReturnEvidence::Unwritten)
        .await?;
    let retry = reserve(vec![b.clone()]).await?;
    assert!(chat
        .finish_returns(vec![batch], ReturnEvidence::Consumed)
        .await
        .is_err());
    chat.finish_returns(vec![retry], ReturnEvidence::SameEndpointOnly)
        .await?;
    let snapshot = chat.ready_returns(None, false, 0, None, 8).await?;
    assert_eq!(snapshot.rows.len(), 1);
    assert_eq!(snapshot.rows[0].task.id, a);
    let new = bind(&chat, Some(binding.clone())).await?;
    assert_eq!(chat.task(b).await?.unwrap().delivery_state, Unreconciled);
    let destination = ReturnDestination {
        binding: new.clone(),
        epoch: 2,
        watches: false,
    };
    let input = Delivery {
        operation: OperationId::random()?,
        binding: new,
        kind: DeliveryKind::Input {
            run: RunId::random()?,
        },
        state: DeliveryState::Prepared,
    };
    finish(&c).await?;
    chat.prepare_return_delivery(
        input,
        None,
        vec![a.clone()],
        destination.clone(),
        snapshot.through,
    )
    .await?;
    drop(chat);
    drop(store);
    let store = Store::open(Some(state)).await?;
    let chat = store.acquire(id).await?;
    chat.recover_tasks().await?;
    let row = chat.task(a).await?.unwrap();
    assert_eq!(row.parent_binding, binding);
    assert_eq!(row.delivery_state, Unreconciled);
    assert_eq!(
        chat.ready_returns(None, false, 0, None, 1).await?.rows[0]
            .task
            .id,
        c
    );
    let live = command(&chat, &destination.binding, dir.path()).await?;
    let held = chat
        .claim_returns(vec![c.clone()], destination, ReturnMode::Steer)
        .await?;
    chat.suppress_returns(false).await?;
    assert_eq!(chat.active_commands().await?, 1);
    chat.finish_returns(vec![held], ReturnEvidence::Unwritten)
        .await?;
    chat.transition_task_child(live.clone(), Running, Completed, Some("late".into()), None)
        .await?;
    chat.recover_tasks().await?;
    for task in [live, c] {
        let row = chat.task(task).await?.unwrap();
        assert_eq!(row.delivery_state, Unreconciled);
        assert!(row.dismissed_unix_ms.is_some());
    }
    assert!(chat
        .ready_returns(None, false, 0, None, 1)
        .await?
        .rows
        .is_empty());
    Ok(())
}

#[tokio::test]
async fn delegation_batch_recovery_keeps_members_together_without_replaying_attempts() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let state = dir.path().join("state");
    let store = Store::open(Some(state.clone())).await?;
    let id = ConversationId::random()?;
    let chat = store
        .create(id.clone(), dir.path().into(), "Group".into())
        .await?;
    let binding = bind(&chat, None).await?;
    let a = TaskId::random()?;
    let b = TaskId::random()?;
    let c = TaskId::random()?;
    let d = TaskId::random()?;
    let batch = TaskId::random()?;
    let admission = |id: TaskId| TaskAdmission {
        id,
        parent_binding: binding.clone(),
        parent_epoch: 1,
        parent_run: None,
        target_agent: "pi".into(),
        prompt_summary: "fixture".into(),
        workspace: dir.path().into(),
        callback: CallbackPolicy::Portable(CallbackIdentity {
            label: "Review".into(),
            backend: "pi".into(),
            model: None,
            branch: None,
        }),
    };
    // The first slot fits, but the entire request does not. No partial reservation.
    let blockers = (0..ACTIVE_TASK_LIMIT - 1)
        .map(|_| TaskId::random())
        .collect::<Result<Vec<_>>>()?;
    for blocker in &blockers {
        chat.queue_task(admission(blocker.clone())).await?;
    }
    assert!(matches!(
        chat.queue_task_batch(
            batch.clone(),
            vec![admission(a.clone()), admission(b.clone())]
        )
        .await,
        Err(Error::Limit(_))
    ));
    assert!(chat.task(a.clone()).await?.is_none());
    for blocker in blockers {
        chat.transition_task_child(blocker, Queued, Uncertain, None, None)
            .await?;
    }
    chat.queue_task_batch(
        batch.clone(),
        vec![admission(a.clone()), admission(b.clone())],
    )
    .await?;
    chat.transition_task_child(
        b.clone(),
        Queued,
        Failed,
        None,
        Some("Startup failed".into()),
    )
    .await?;
    assert!(chat
        .ready_returns(None, false, 0, None, 8)
        .await?
        .rows
        .is_empty());
    let x = TaskId::random()?;
    let y = TaskId::random()?;
    chat.queue_task_batch(
        TaskId::random()?,
        vec![admission(x.clone()), admission(y.clone())],
    )
    .await?;
    for member in [&x, &y] {
        chat.transition_task_child(
            member.clone(),
            Queued,
            Failed,
            None,
            Some("Startup failed".into()),
        )
        .await?;
    }
    let discarded = chat.discard_pending_callback(y.clone()).await?;
    assert!(discarded.len() == 2 && discarded.contains(&x) && discarded.contains(&y));

    chat.queue_task_batch(
        TaskId::random()?,
        vec![admission(c.clone()), admission(d.clone())],
    )
    .await?;
    chat.transition_task_child(
        d.clone(),
        Queued,
        Failed,
        None,
        Some("Startup failed".into()),
    )
    .await?;
    let fresh = bind(&chat, Some(binding.clone())).await?;
    chat.transition_task_child(a.clone(), Queued, Running, None, None)
        .await?;
    chat.transition_task_child(
        a.clone(),
        Running,
        Completed,
        Some("Child finished".into()),
        None,
    )
    .await?;
    drop(chat);
    drop(store);

    let store = Store::open(Some(state.clone())).await?;
    let chat = store.acquire(id.clone()).await?;
    chat.recover_tasks().await?;
    let unconfirmed = chat.task(c).await?.unwrap();
    assert_eq!(
        (unconfirmed.child_state, unconfirmed.delivery_state),
        (Uncertain, Unreconciled)
    );
    let finished = chat.task(d).await?.unwrap();
    assert_eq!(
        (finished.child_state, finished.delivery_state),
        (Failed, Unreconciled)
    );
    let ready = chat.ready_returns(None, false, 0, None, 8).await?;
    assert_eq!(
        ready
            .rows
            .iter()
            .map(|row| (&row.task.id, row.task.child_state))
            .collect::<Vec<_>>(),
        [(&a, Completed), (&b, Failed)]
    );
    assert!(ready
        .rows
        .iter()
        .all(|row| row.batch.as_ref() == Some(&batch)));
    let destination = ReturnDestination {
        binding: fresh,
        epoch: 2,
        watches: false,
    };
    assert!(chat
        .claim_returns(vec![a.clone()], destination.clone(), ReturnMode::Idle)
        .await
        .is_err());
    chat.claim_returns(vec![a.clone(), b.clone()], destination, ReturnMode::Idle)
        .await?;
    assert!(chat.discard_pending_callback(b.clone()).await?.is_empty());
    drop(chat);
    drop(store);

    let store = Store::open(Some(state)).await?;
    let chat = store.acquire(id).await?;
    chat.recover_tasks().await?;
    assert!(chat
        .ready_returns(None, false, 0, None, 8)
        .await?
        .rows
        .is_empty());
    for task in [a, b] {
        assert_eq!(chat.task(task).await?.unwrap().delivery_state, Unreconciled);
    }
    Ok(())
}

#[tokio::test]
async fn v31_migration_is_atomic_and_does_not_infer_unsent_callbacks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let state = dir.path().join("state");
    let store = Store::open(Some(state.clone())).await?;
    let id = ConversationId::random()?;
    let chat = store
        .create(id.clone(), dir.path().into(), "Legacy".into())
        .await?;
    let binding = bind(&chat, None).await?;
    let old = command(&chat, &binding, dir.path()).await?;
    chat.transition_task_child(old.clone(), Running, Completed, Some("old".into()), None)
        .await?;
    drop(chat);
    drop(store);
    let db = rusqlite::Connection::open(state.join("history.sqlite3"))?;
    recreate_legacy_bot_facts(&db)?;
    db.execute_batch("DROP TABLE app_returns; PRAGMA user_version=31; CREATE INDEX app_returns_ready ON app_tasks(id);")?;
    let rows = Store::inspect_tasks(Some(state.clone()), id.clone(), None).await?;
    assert_eq!(rows[0].delivery_state, Pending);
    assert!(Store::open(Some(state.clone())).await.is_err());
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?,
        31
    );
    db.execute_batch("DROP INDEX app_returns_ready;")?;
    drop(db);
    let store = Store::open(Some(state)).await?;
    let chat = store.acquire(id).await?;
    chat.recover_tasks().await?;
    assert_eq!(chat.task(old).await?.unwrap().delivery_state, Unreconciled);
    assert!(chat
        .ready_returns(None, true, 0, None, 1)
        .await?
        .rows
        .is_empty());
    Ok(())
}
