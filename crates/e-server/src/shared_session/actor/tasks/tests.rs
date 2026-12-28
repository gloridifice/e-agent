use super::super::{AgentStatus, AttachedSession, LiveTranscript};
use super::*;
use crate::storage::{
    ConversationId, Store, TaskAdmission, TaskChildState::*, TaskDeliveryState::*,
};
use e_runtime::agent::timeline::TimelineRecord;
use e_runtime::operation::{Attempt, Batch, Fact, Projection, RunKey};
use tokio::time::{timeout, Duration};

#[tokio::test]
async fn long_native_results_wait_for_settlement_without_replay() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let store = Store::open(Some(temp.path().join("state"))).await?;
    let mut actor = Actor::open(
        store,
        ConversationId::random()?,
        1,
        Some(activation::New {
            project_approval: None,
            backend: BackendId::Pi,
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
        lease.clone(),
        BackendId::Pi,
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
    let parent = Parent {
        binding: log.task_parent().0,
        epoch: 1,
        run: None,
    };
    actor.log = Some(log);
    tokio::time::pause();
    for (n, confirmed, expected) in [
        (1, Some(true), Consumed),
        (2, Some(false), Unreconciled),
        (3, None, Unreconciled),
        (4, Some(true), Consumed),
    ] {
        let tasks = &mut actor.tasks;
        let id = TaskId::random()?;
        lease
            .queue_command(TaskAdmission {
                id: id.clone(),
                parent_binding: parent.binding.clone(),
                parent_epoch: 1,
                parent_run: Some(RunId::random()?),
                target_agent: "command".into(),
                prompt_summary: "test".into(),
                workspace: temp.path().into(),
            })
            .await?;
        lease
            .transition_task_child(id.clone(), Queued, Running, None, None)
            .await?;
        lease
            .transition_task_child(id.clone(), Running, Completed, Some("ok".into()), None)
            .await?;
        assert!(tasks.offer(&lease, &parent, BackendId::Pi).await?.is_some());
        let op = OperationId(n);
        let delivery = tasks.delivery.as_mut().unwrap();
        if confirmed.is_some() {
            delivery.dispatched(OperationId(n + 10));
            delivery.steered(op);
            assert_eq!(tasks.active_callback(), Some(&id));
        } else {
            delivery.dispatched(op);
        }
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
            assert_eq!(actor.tasks.active_callback(), Some(&id));
            actor.observe_task_result(Some(op), &settlement).await?;
        } else {
            let key = Some(Attempt {
                binding,
                operation: op,
                run: Some(RunKey(n)),
            });
            actor.scheduler.set_foreground(key);
            actor
                .reduce_batch(
                    binding,
                    Batch {
                        sequence: 1,
                        facts: vec![Projection {
                            key,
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
            .offer(&lease, &parent, BackendId::Pi)
            .await?
            .is_none());
    }
    Ok(())
}
