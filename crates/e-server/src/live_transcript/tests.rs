use super::*;
use e_runtime::{
    agent::{
        timeline::{LifecycleOutcome, TimelineRecord, TokenUsage},
        ActivityState, ToolActivity, ToolCapability,
    },
    usage_stats::{CallKind, Query, Scope},
};

#[tokio::test]
async fn usage_statistics_count_settled_model_calls_and_union_parallel_tools() -> anyhow::Result<()>
{
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("state");
    let store = storage::Store::open(Some(root.clone())).await?;
    let id = storage::ConversationId::random()?;
    let lease = store
        .create_provisional(id.clone(), tmp.path().into(), None, None)
        .await?;
    let session = AttachedSession {
        id: "current".into(),
        status: e_runtime::agent::AgentStatus::Idle,
        protocol_version: None,
        max_frame_bytes: None,
        provider: None,
        model: None,
        mode: None,
        title: None,
        workspace: None,
    };
    let (mut log, _) = LiveTranscript::attach(
        lease,
        BackendId::Pi,
        &session,
        None,
        "test".into(),
        None,
        None,
    )
    .await?;
    let mut input = AgentRequest::Input {
        prompt: e_runtime::PromptInput::text("Check two documents"),
    };
    log.before_send(OperationId(1), &mut input, vec![], None)
        .await?;
    let AgentRequest::Input { prompt } = input else {
        unreachable!()
    };
    let tokens = TokenUsage {
        input_tokens: 10,
        output_tokens: 5,
        cache_read_tokens: 6,
        cache_write_tokens: 7,
    };
    let final_response = || TimelineFact::AssistantMessage {
        saved_sequence: None,
        text: "Result".into(),
        reasoning: String::new(),
        content: vec![],
        turn: None,
        step: None,
        usage: Some(tokens),
    };
    let metrics = || TimelineFact::ResponseMetrics {
        duration_ms: None,
        outcome: Some(LifecycleOutcome::Success),
        provider: Some("test".into()),
        model: Some("test-model".into()),
    };
    let tool = |id: &str, state| {
        TimelineFact::ToolCall(ToolActivity {
            metadata: None,
            id: id.into(),
            capability: ToolCapability::Read,
            label: "PRIVATE_ARGUMENT".into(),
            summary: "PRIVATE_RESULT".into(),
            state,
            reference: None,
            items: vec![],
            preview: None,
        })
    };
    let facts = [
        TimelineFact::RunStarted,
        TimelineFact::UserMessage {
            text: prompt.plain_text().unwrap().into(),
            source_kind: Some("user".into()),
            content: vec![],
            source: Default::default(),
        },
        TimelineFact::TurnStart,
        TimelineFact::AssistantChunk {
            text: "Partial".into(),
            reasoning: String::new(),
            turn: None,
            step: None,
            usage: Some(tokens),
        },
        metrics(),
        TimelineFact::UsageCost {
            usd_nanos: 50_000_000,
        },
        final_response(),
        final_response(),
        tool("a", ActivityState::Running),
        tool("b", ActivityState::Running),
        tool("a", ActivityState::Success),
        tool("b", ActivityState::Success),
        tool("b", ActivityState::Success),
        TimelineFact::TurnStart,
        metrics(),
        TimelineFact::UsageCost { usd_nanos: 0 },
        final_response(),
        TimelineFact::RunFinished,
        TimelineFact::RunFinished,
    ];
    for fact in facts {
        if matches!(&fact, TimelineFact::ToolCall(_)) {
            tokio::time::sleep(std::time::Duration::from_millis(3)).await;
        }
        log.observe(
            None,
            &AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                sequence: None,
                time_ms: None,
                surface: None,
                source_sequences: vec![],
                fact,
            })),
            None,
        )
        .await?;
    }
    drop(log);
    drop(store);
    let reopened = storage::Store::open(Some(root)).await?;
    let page = reopened
        .usage_statistics(Query {
            scope: Scope::Conversation(id.as_str().into()),
            cursor: None,
        })
        .await?;
    let [entry] = page.entries.as_slice() else {
        panic!("expected exactly one settled usage entry")
    };
    let total = entry.turn.groups.iter().fold(
        e_runtime::usage_stats::Totals::default(),
        |mut total, group| {
            total.merge(group.totals);
            total
        },
    );
    assert_eq!(total.calls.known, Some(2));
    assert_eq!(total.token_total().known, Some(56));
    assert_eq!(total.cost_nanos.known, Some(50_000_000));
    assert!(total.cost_nanos.partial);
    assert_eq!(entry.session.title, "Check two documents");
    let detail = entry.detail.as_ref().unwrap();
    assert_eq!(detail.excerpt.as_deref(), Some("Check two documents"));
    let tools: Vec<_> = detail
        .calls
        .iter()
        .filter(|call| matches!(call.kind, CallKind::Tool { .. }))
        .map(|call| call.interval.unwrap())
        .collect();
    let [[start, first_end], [second_start, end]] = tools.as_slice() else {
        panic!("expected two distinct tools")
    };
    assert!(start <= second_start && second_start <= first_end && first_end <= end);
    assert_eq!(entry.turn.tool_ms, Some(end - start));
    assert_eq!(
        total.elapsed_ms.known,
        Some(
            entry.turn.tool_ms.unwrap()
                + entry.turn.model_ms.unwrap()
                + entry.turn.other_ms.unwrap()
        )
    );
    assert!(!serde_json::to_string(detail)?.contains("PRIVATE_"));
    Ok(())
}

async fn pi_transcript(
    tmp: &tempfile::TempDir,
) -> anyhow::Result<(LiveTranscript, Conversation, AttachedSession)> {
    let store = storage::Store::open(Some(tmp.path().join("state"))).await?;
    let lease = store
        .create_provisional(
            storage::ConversationId::random()?,
            tmp.path().into(),
            None,
            None,
        )
        .await?;
    let session = AttachedSession {
        id: "current".into(),
        status: e_runtime::agent::AgentStatus::Idle,
        protocol_version: None,
        max_frame_bytes: None,
        provider: None,
        model: None,
        mode: None,
        title: None,
        workspace: None,
    };
    let (log, _) = LiveTranscript::attach(
        lease.clone(),
        BackendId::Pi,
        &session,
        None,
        "test".into(),
        None,
        None,
    )
    .await?;
    Ok((log, lease, session))
}

#[tokio::test]
async fn transcript_outage_never_replays_or_blocks_the_next_safe_input() -> anyhow::Result<()> {
    for during_admission in [false, true] {
        let tmp = tempfile::tempdir()?;
        let (mut log, lease, _) = pi_transcript(&tmp).await?;
        let binding = log.task_parent().0;
        let original_coverage = lease.covered(binding.clone()).await?;
        let mut input = AgentRequest::Input {
            prompt: "first".into(),
        };
        log.before_send(OperationId(1), &mut input, vec![], None)
            .await?;
        let delivery = lease.unsettled(None).await?.remove(0).operation;
        let artifacts = tmp.path().join("state/artifacts");
        let offline = tmp.path().join("state/offline");
        let reply = |text: &str| TimelineFact::AssistantMessage {
            text: text.into(),
            reasoning: String::new(),
            content: vec![],
            turn: None,
            step: None,
            usage: None,
            saved_sequence: None,
        };
        let facts = [
            TimelineFact::UserMessage {
                text: "first".into(),
                source_kind: Some("user".into()),
                content: vec![],
                source: Default::default(),
            },
            reply("one"),
            reply("two"),
            TimelineFact::RunFinished,
        ];
        for (index, fact) in facts.into_iter().enumerate() {
            let outage = index == usize::from(!during_admission);
            if outage {
                std::fs::rename(&artifacts, &offline)?;
            }
            log.observe(
                Some(OperationId(1)),
                &AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                    sequence: None,
                    time_ms: None,
                    surface: None,
                    source_sequences: vec![],
                    fact,
                })),
                None,
            )
            .await?;
            if outage {
                std::fs::rename(&offline, &artifacts)?;
            }
        }
        assert_eq!(
            lease.delivery(delivery).await?.unwrap().state,
            DeliveryState::Settled
        );
        let records = lease
            .records(lease.watermark().await?, Default::default())
            .await?;
        let messages = records
            .records
            .into_iter()
            .filter_map(|(_, r)| match r.content {
                RecordContent::User { text } | RecordContent::Assistant { text, .. } => Some(text),
                _ => None,
            })
            .collect::<Vec<_>>();
        if during_admission {
            assert_eq!(messages, ["first", "one", "two"]);
        } else {
            assert_eq!(messages, ["first", "two"]);
            assert_eq!(lease.covered(binding.clone()).await?, original_coverage);
        }
        assert!(log.switch_ready());
        let mut next = AgentRequest::Input {
            prompt: "next".into(),
        };
        log.before_send(OperationId(2), &mut next, vec![], None)
            .await?;
        assert!(
            matches!(next, AgentRequest::Input { prompt } if prompt.plain_text() == Some("next"))
        );
    }
    Ok(())
}

#[tokio::test]
async fn interrupted_reply_reopens_with_its_own_time_but_is_not_exported() -> anyhow::Result<()> {
    use storage::LocalRecord;
    let tmp = tempfile::tempdir()?;
    let (mut log, lease, _) = pi_transcript(&tmp).await?;
    let id = lease.id().clone();
    let chunk = |step, text: &str| TimelineFact::AssistantChunk {
        turn: Some(1),
        step: Some(step),
        text: text.into(),
        reasoning: "private".into(),
        usage: None,
    };
    for (time_ms, fact) in [
        (None, TimelineFact::RunStarted),
        (None, chunk(1, "draft")),
        (
            Some(60_000),
            TimelineFact::AssistantMessage {
                turn: Some(1),
                step: Some(1),
                text: "before tool".into(),
                reasoning: String::new(),
                content: vec![],
                usage: None,
                saved_sequence: None,
            },
        ),
        (None, chunk(2, "par")),
        (None, chunk(2, "tial")),
        (
            Some(120_000),
            TimelineFact::TurnEnd {
                reason: Some("aborted".into()),
                error_message: None,
                error_code: None,
            },
        ),
        (None, TimelineFact::RunFinished),
    ] {
        log.observe(
            None,
            &AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                sequence: None,
                time_ms,
                surface: None,
                source_sequences: vec![],
                fact,
            })),
            None,
        )
        .await?;
    }
    drop(log);
    drop(lease);
    let store = storage::Store::open(Some(tmp.path().join("state"))).await?;
    let lease = store.acquire(id).await?;
    let page = lease.recent_records(None).await?;
    let replies: Vec<_> = page
        .entries
        .into_iter()
        .filter_map(|(_, entry)| match entry {
            LocalRecord::Captured(Record {
                content:
                    RecordContent::Assistant {
                        text,
                        completed_unix_ms,
                    },
                ..
            }) => Some((text, completed_unix_ms, false)),
            LocalRecord::Captured(Record {
                content:
                    RecordContent::InterruptedReply {
                        text,
                        interrupted_unix_ms,
                    },
                ..
            }) => Some((text, Some(interrupted_unix_ms), true)),
            _ => None,
        })
        .collect();
    assert_eq!(
        replies,
        [
            ("before tool".into(), Some(60_000), false),
            ("partial".into(), Some(120_000), true)
        ]
    );
    let export = lease
        .records(lease.watermark().await?, Default::default())
        .await?;
    assert!(!export
        .records
        .iter()
        .any(|(_, r)| matches!(r.content, RecordContent::InterruptedReply { .. })));
    Ok(())
}

#[tokio::test]
async fn ordinary_slash_input_cannot_run_a_native_command_and_echoes_verbatim() -> anyhow::Result<()>
{
    let tmp = tempfile::tempdir()?;
    let (mut log, _, _) = pi_transcript(&tmp).await?;
    let original = "/skill:missing /usr/local/bin";
    let mut input = AgentRequest::Input {
        prompt: original.into(),
    };
    log.before_send(OperationId(1), &mut input, vec![], None)
        .await?;
    let AgentRequest::Input { prompt } = input else {
        unreachable!()
    };
    let wire = prompt.plain_text().unwrap();
    assert!(!wire.trim_start().starts_with('/'));
    assert!(wire.ends_with(original));
    let mut echo = AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
        sequence: None,
        time_ms: None,
        surface: None,
        source_sequences: vec![],
        fact: TimelineFact::UserMessage {
            text: wire.into(),
            source_kind: Some("user".into()),
            content: vec![],
            source: Default::default(),
        },
    }));
    log.original_echo(&mut echo);
    assert!(
        matches!(echo, AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord { fact: TimelineFact::UserMessage { text, .. }, .. })) if text == original)
    );
    Ok(())
}

#[tokio::test]
async fn pi_local_handling_requires_both_observations_on_the_same_dispatch() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (mut log, lease, session) = pi_transcript(&tmp).await?;
    let op = OperationId(1);
    let mut input = AgentRequest::Input {
        prompt: e_runtime::PromptInput::text("local"),
    };
    log.before_send(op, &mut input, vec![], None).await?;
    log.observe(
        Some(op),
        &AgentEvent::Interaction(InteractionEvent::PromptDispatched {
            request_id: "pie-prompt-1".into(),
            session_id: session.id.clone(),
            record_id: None,
        }),
        None,
    )
    .await?;
    let admission = |id: &str| {
        AgentEvent::Interaction(InteractionEvent::PromptAdmission {
            request_id: id.into(),
            session_id: session.id.clone(),
            expects_run: false,
        })
    };
    let settlement = |id: &str, session: &str, confirmed| {
        AgentEvent::Interaction(InteractionEvent::PromptSettlement {
            request_id: id.into(),
            session_id: session.into(),
            confirmed,
        })
    };
    let confirmed = settlement("pie-prompt-1", "current", true);
    for (operation, event) in [
        (None, admission("foreign")),
        (None, confirmed.clone()),
        (None, admission("pie-prompt-1")),
        (None, settlement("pie-prompt-1", "current", false)),
        (None, settlement("foreign", "current", true)),
        (None, settlement("pie-prompt-1", "retired", true)),
        (Some(OperationId(2)), confirmed.clone()),
    ] {
        assert!(!log.pi_handled_input(Some(op), operation, &event).await?);
        log.observe(operation, &event, None).await?;
    }
    let outstanding = lease.unsettled(None).await?;
    assert_eq!(outstanding.len(), 1);
    assert_eq!(outstanding[0].state, DeliveryState::Uncertain);
    assert!(log.pi_handled_input(Some(op), None, &confirmed).await?);
    assert!(!log.pi_handled_input(Some(op), None, &confirmed).await?);
    let delivery = lease
        .delivery(outstanding[0].operation.clone())
        .await?
        .unwrap();
    assert_eq!(delivery.state, DeliveryState::Rejected);
    assert!(!lease.is_recoverable().await?);
    Ok(())
}
