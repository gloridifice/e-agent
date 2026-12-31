use super::*;
use e_runtime::agent::{ModelDescriptor, ModelProvider, TokenUsage};

fn context(actor: &mut Actor, window: u64) -> anyhow::Result<()> {
    actor.models = vec![ModelProvider {
        id: "test".into(),
        name: "test".into(),
        models: vec![ModelDescriptor {
            id: "small".into(),
            name: "small".into(),
            description: None,
            context_window: Some(window),
            reasoning: None,
        }],
    }];
    actor.live_model = Some(ModelSelection {
        provider: "test".into(),
        model: "small".into(),
        reasoning_effort: None,
    });
    actor.broadcast(Update::Agent(timeline(TimelineFact::AssistantChunk {
        text: String::new(),
        reasoning: String::new(),
        turn: None,
        step: None,
        usage: Some(TokenUsage {
            input_tokens: 3000,
            cache_read_tokens: 1500,
            ..Default::default()
        }),
    })))
}

#[tokio::test]
async fn queued_children_enter_in_ready_order_with_one_still_running() -> anyhow::Result<()> {
    for limited in [false, true] {
        let temp = tempfile::tempdir()?;
        let (mut actor, first, mut peer, _) = ready_callback(&temp, BackendId::Codex).await?;
        let running = child(&mut actor, BackendId::Pi, None).await?;
        let summary = "z".repeat(3000);
        let second = child(&mut actor, BackendId::Codex, Some(&summary)).await?;
        let third = child(&mut actor, BackendId::Pi, Some(&summary)).await?;
        let ready = [first, second, third];
        if limited {
            context(&mut actor, 8192)?;
        }
        let lease = actor.lease.clone().unwrap();
        let (out, mut live) = mpsc::channel(64);
        actor.join(7, None, None, None, out).await?;
        for (i, expected) in ready.chunks(if limited { 2 } else { 3 }).enumerate() {
            actor.offer_task_result().await?;
            let sent = peer.ports.ordinary.try_recv()?.envelope;
            let RuntimeCommand::Agent(AgentRequest::Input { prompt }) = sent.command else {
                panic!("expected callback")
            };
            let wire = prompt.plain_text().unwrap();
            let payloads = wire
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .collect::<Vec<_>>();
            assert_eq!(
                json!(payloads.iter().map(|p| &p["task_id"]).collect::<Vec<_>>()),
                json!(expected)
            );
            assert_eq!(payloads.last().unwrap()["result"], summary);
            let binding = actor.binding().unwrap();
            let mut batch = codex_callback_batch(binding, sent.operation);
            batch.sequence = i as u64 + 1;
            actor
                .native(RuntimeEvent {
                    binding,
                    operation: None,
                    kind: RuntimeEventKind::Operations(batch),
                })
                .await?;
            let mut entered = Vec::new();
            while let Ok(frame) = live.try_recv() {
                if let ServerMessage::Update {
                    update: Update::CallbackEntered(rows),
                    ..
                } = frame.as_ref()
                {
                    entered.push(rows.clone());
                }
            }
            assert_eq!(entered.len(), 1);
            assert_eq!(
                entered[0]
                    .iter()
                    .map(|row| row.task.as_str())
                    .collect::<Vec<_>>(),
                expected.iter().map(TaskId::as_str).collect::<Vec<_>>()
            );
            assert!(entered[0]
                .iter()
                .all(|row| row.batch.as_deref() == Some(expected[0].as_str())));
        }
        actor.offer_task_result().await?;
        assert!(peer.ports.ordinary.is_empty());
        for id in ready {
            assert_eq!(lease.task(id).await?.unwrap().delivery_state, Consumed);
        }
        assert_eq!(lease.task(running).await?.unwrap().child_state, Running);
        actor.stop_worker().await;
    }
    Ok(())
}

#[tokio::test]
async fn pi_steering_does_not_spend_pre_tool_headroom_until_usage_refreshes() -> anyhow::Result<()>
{
    use e_runtime::{agent::ActivityState, tool_observation::ToolResult};

    for refreshed in [false, true] {
        let temp = tempfile::tempdir()?;
        let (mut actor, first, mut peer, _) = ready_callback(&temp, BackendId::Pi).await?;
        let second = child(&mut actor, BackendId::Codex, Some("second")).await?;
        let parent = start_pi_steering(&mut actor, &mut peer).await?;
        context(&mut actor, 8192)?;
        let result = ToolResult {
            output: Some("large tool result\n".repeat(1000)),
            ..Default::default()
        }
        .project("read".into(), ActivityState::Success, false);
        actor
            .native(pi_run_batch(
                actor.binding().unwrap(),
                2,
                vec![(
                    parent,
                    Fact::evidence(RuntimeEventKind::Agent(timeline(result))),
                )],
            ))
            .await?;
        if refreshed {
            context(&mut actor, 8192)?;
        }
        actor.offer_task_result().await?;
        let RuntimeCommand::Agent(AgentRequest::Steer { prompt }) =
            peer.ports.ordinary.try_recv()?.envelope.command
        else {
            panic!("expected steering")
        };
        let wire = prompt.plain_text().unwrap();
        assert_eq!(wire.matches(first.as_str()).count(), 1);
        assert_eq!(wire.contains(second.as_str()), refreshed);
        if !refreshed {
            assert_eq!(
                actor
                    .lease
                    .as_ref()
                    .unwrap()
                    .task(second)
                    .await?
                    .unwrap()
                    .delivery_state,
                Pending
            );
        }
        actor.stop_worker().await;
    }
    Ok(())
}

#[tokio::test]
async fn queued_children_do_not_cross_a_local_watch_command_or_explicit_group() -> anyhow::Result<()>
{
    use crate::storage::{ReturnMode, WATCH_TARGET};

    let temp = tempfile::tempdir()?;
    let (mut actor, first, _peer, _) = ready_callback(&temp, BackendId::Pi).await?;
    let lease = actor.lease.clone().unwrap();
    let parent = actor.task_parent()?;
    let run = RunId::random()?;
    let admission = |task: &TaskId, target: &str| TaskAdmission {
        id: task.clone(),
        parent_binding: parent.binding.clone(),
        parent_epoch: parent.epoch as i64,
        parent_run: Some(run.clone()),
        callback: crate::storage::CallbackPolicy::Portable(crate::storage::CallbackIdentity {
            label: "check".into(),
            backend: "pi".into(),
            model: None,
            branch: None,
        }),
        target_agent: target.into(),
        workspace: temp.path().into(),
        prompt_summary: "check".into(),
    };
    let watch = TaskId::random()?;
    lease.queue_watch(admission(&watch, WATCH_TARGET)).await?;
    lease
        .transition_task_child(watch.clone(), Running, Completed, Some("{}".into()), None)
        .await?;
    let second = child(&mut actor, BackendId::Pi, Some("second")).await?;
    let left = TaskId::random()?;
    let right = TaskId::random()?;
    lease
        .queue_task_batch(
            TaskId::random()?,
            vec![admission(&left, "pi"), admission(&right, "codex")],
        )
        .await?;
    for id in [&right, &left] {
        lease
            .transition_task_child(id.clone(), Queued, Running, None, None)
            .await?;
        lease
            .transition_task_child(id.clone(), Running, Completed, Some("ok".into()), None)
            .await?;
    }
    let third = child(&mut actor, BackendId::Pi, Some("third")).await?;
    let command = TaskId::random()?;
    lease.queue_command(admission(&command, "command")).await?;
    lease
        .transition_task_child(command.clone(), Queued, Running, None, None)
        .await?;
    lease
        .transition_task_child(command.clone(), Running, Completed, Some("ok".into()), None)
        .await?;
    let tail = child(&mut actor, BackendId::Pi, Some("tail")).await?;
    for expected in [
        vec![first],
        vec![second],
        vec![left, right],
        vec![third],
        vec![command],
        vec![tail],
    ] {
        let (delivery, prompt) = NativeDelivery::begin(
            &lease,
            parent.destination(false),
            &[],
            true,
            BackendId::Pi,
            ReturnMode::Idle,
            Some(delegation::ChildBudget::new(
                BackendId::Pi,
                true,
                None,
                None,
            )),
        )
        .await?
        .unwrap();
        let ids = prompt
            .plain_text()
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .map(|payload| payload["task_id"].clone())
            .collect::<Vec<_>>();
        assert_eq!(json!(ids), json!(expected));
        delivery.finish(true).commit(&lease).await?;
    }
    assert_eq!(lease.task(watch).await?.unwrap().delivery_state, Pending);
    actor.stop_worker().await;
    Ok(())
}

#[tokio::test]
async fn pi_offer_crosses_pages_but_stops_before_the_first_oversized_member() -> anyhow::Result<()>
{
    // Unknown context, decoded Pi content, then the HTTP envelope after JSON escaping.
    for (known, large, count) in [
        (false, "x".repeat(15_000), 3),
        (true, "x".repeat(15_000), 5),
        (true, "\"".repeat(11_500), 2),
    ] {
        let temp = tempfile::tempdir()?;
        let (mut actor, first, _peer, db) = ready_callback(&temp, BackendId::Pi).await?;
        if known {
            context(&mut actor, 500_000)?;
        }
        for _ in 0..33 {
            child(&mut actor, BackendId::Pi, Some("short")).await?;
        }
        let mut included = Vec::new();
        for _ in 0..count {
            included.push(child(&mut actor, BackendId::Codex, Some(&large)).await?);
        }
        let overflow = child(&mut actor, BackendId::Pi, Some(&large)).await?;
        let tail = child(&mut actor, BackendId::Pi, Some("small")).await?;
        let receipt = offer_pi(&mut actor, &db, &first).await?;
        for id in included {
            assert_eq!(callback_attempt(&db, &id)?, receipt);
        }
        let lease = actor.lease.as_ref().unwrap();
        for id in [overflow, tail] {
            assert_eq!(lease.task(id).await?.unwrap().delivery_state, Pending);
        }
        actor.stop_worker().await;
    }
    Ok(())
}
