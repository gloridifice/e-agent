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
    let queue = async || -> anyhow::Result<TaskId> {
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
        Ok(id)
    };
    for (n, confirmed, missing_echo, expected) in [
        (1, Some(true), false, Consumed),
        (2, Some(false), false, Unreconciled),
        (3, None, false, Unreconciled),
        (4, Some(true), true, Consumed),
    ] {
        let id = queue().await?;
        let op = OperationId(n);
        let owner = Attempt {
            binding,
            operation: op,
            run: Some(RunKey(n)),
        };
        actor.scheduler.set_foreground(Some(owner));
        let mode = if confirmed.is_some() {
            Delivery::Steer
        } else {
            Delivery::Input
        };
        assert!(actor
            .tasks
            .offer(&lease, &parent, BackendId::Pi, mode)
            .await?
            .is_some());
        let delivery = actor.tasks.reservation(mode).as_mut().unwrap();
        if mode == Delivery::Steer {
            delivery.dispatched(OperationId(n + 10));
            actor.enter_steered_callback().await?;
            assert_eq!(actor.tasks.active_callback(), Some(&id));
        } else {
            delivery.dispatched(op);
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
            let later = queue().await?;
            let steer = OperationId(n + 20);
            assert!(tasks
                .offer(&lease, &parent, BackendId::Pi, mode)
                .await?
                .is_some());
            tasks.pending_steer.as_mut().unwrap().dispatched(steer);
            assert_eq!(tasks.active_callback(), Some(&id));
            let active = if missing_echo {
                // Missing evidence for the new attempt must not retire the entered batch.
                actor.scheduler.steering_callback(steer);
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
                                fact: Fact::evidence(e_runtime::RuntimeEventKind::SteerUnresolved),
                            }],
                        },
                    )
                    .await?;
                assert_eq!(
                    lease.task(later).await?.unwrap().delivery_state,
                    Unreconciled
                );
                id.clone()
            } else {
                actor.enter_steered_callback().await?;
                later
            };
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
            .offer(&lease, &parent, BackendId::Pi, mode)
            .await?
            .is_none());
    }
    Ok(())
}
