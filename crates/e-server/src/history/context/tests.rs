use super::*;
use crate::{
    live_transcript::{ContextReference, LiveTranscript},
    storage::{
        ConversationId, Record, RecordContent, RecordId, RunId, RunOutcome, Store, MAX_TEXT_BYTES,
    },
};
use e_runtime::{
    agent::{
        AgentEvent, AgentStatus, AttachedSession, InteractionEvent, TimelineEvent, TimelineFact,
        TimelineRecord,
    },
    AgentRequest, OperationId, PromptInput,
};
use serde_json::Value;

#[tokio::test]
async fn handoff_excludes_private_tool_facts_and_preview_after_reopen() -> anyhow::Result<()> {
    use crate::storage::{Binding, BindingId};
    use e_runtime::{
        shared_session::{ToolFacts, ToolKind, ToolStatus},
        tool_snapshot::ToolSnapshot,
    };
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let id = ConversationId::random()?;
    let binding = BindingId::random()?;
    let store = Store::open(Some(state.clone())).await?;
    let chat = store
        .create(id.clone(), tmp.path().into(), "History".into())
        .await?;
    chat.add_binding(Binding {
        id: binding.clone(),
        agent_instance: "pi".into(),
        compatibility: "test".into(),
        native: None,
    })
    .await?;
    chat.activate(None, binding.clone(), RecordId::random()?)
        .await?;
    let mark = chat.watermark().await?;
    for _ in 0..2 {
        chat.append(Record {
            id: RecordId::random()?,
            binding: binding.clone(),
            run: Some(RunId::random()?),
            native_item: None,
            content: RecordContent::ToolSummary {
                tool: "Command".into(),
                summary: "Completed".into(),
                facts: ToolFacts {
                    kind: ToolKind::Command,
                    operand: Some("local · operand".into()),
                    status: ToolStatus::Failed,
                    ..Default::default()
                },
                preview: Some((
                    "private-label".into(),
                    Box::new(ToolSnapshot {
                        conversation: id.as_str().into(),
                        call: None,
                        result: Some("a".repeat(32)),
                        raw_call: None,
                    }),
                )),
            },
            attachments: vec![],
        })
        .await?;
    }
    let last = chat.watermark().await?;
    drop(chat);
    drop(store);
    rusqlite::Connection::open(state.join("history.sqlite3"))?.execute(
        "UPDATE records SET tool_facts='not-json' WHERE seq=?",
        [i64::try_from(last.sequence())?],
    )?;
    let chat = Store::open(Some(state)).await?.acquire(id).await?;
    let handoff = prepare(
        &chat,
        BackendId::Pi,
        mark,
        last,
        Input::new("continue", None),
    )
    .await?
    .unwrap();
    assert_eq!(handoff.selected.len(), 2);
    let prompt = handoff.prompt(BackendId::Pi, "continue")?;
    assert!(prompt.contains("Completed"));
    for private in [
        "local · operand",
        "private-label",
        "tool_facts",
        "tool_preview",
    ] {
        assert!(!prompt.contains(private));
    }
    Ok(())
}

#[tokio::test]
async fn full_history_or_bounded_index_survives_reopen_without_replay() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let store = Store::open(Some(state.clone())).await?;
    let id = ConversationId::random()?;
    let chat = store
        .create(id.clone(), tmp.path().to_owned(), "Context".into())
        .await?;
    let attached = AttachedSession {
        id: "session".into(),
        status: AgentStatus::Idle,
        protocol_version: None,
        max_frame_bytes: None,
        provider: None,
        model: None,
        mode: None,
        title: None,
        workspace: None,
    };
    let (mut log, _) = LiveTranscript::attach(
        chat.clone(),
        BackendId::Codex,
        &attached,
        None,
        "test".into(),
        None,
        None,
    )
    .await?;
    let mut expected = Vec::new();
    let mut covered = Watermark::default();
    for turn in 1..=132u64 {
        let input = format!("Question {turn}");
        let output = if turn == 132 {
            format!(
                "{}\n</historical-reference>雪",
                "á".repeat(MAX_TEXT_BYTES / 2)
            )
        } else {
            format!("Answer {turn}: {}", "long ".repeat(30))
        };
        let op = OperationId(turn);
        log.before_send(
            op,
            &mut AgentRequest::Input {
                prompt: PromptInput::text(input.clone()),
            },
            Vec::new(),
            None,
        )
        .await?;
        for event in [
            AgentEvent::Interaction(InteractionEvent::PromptDispatched {
                request_id: turn.to_string(),
                session_id: attached.id.clone(),
                record_id: None,
            }),
            AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                request_id: turn.to_string(),
                session_id: attached.id.clone(),
                expects_run: true,
            }),
            AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                sequence: None,
                time_ms: None,
                surface: None,
                source_sequences: vec![],
                fact: TimelineFact::AssistantMessage {
                    saved_sequence: None,
                    text: output.clone(),
                    reasoning: "private reasoning".into(),
                    content: vec![],
                    turn: Some(turn),
                    step: None,
                    usage: None,
                },
            })),
            AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                request_id: turn.to_string(),
                session_id: attached.id.clone(),
                confirmed: true,
            }),
        ] {
            log.observe(Some(op), &event, None).await?;
        }
        expected.extend([input, output]);
        if turn == 131 {
            covered = chat.watermark().await?;
        }
    }
    drop(log);
    drop(chat);
    drop(store);
    let store = Store::open(Some(state)).await?;
    let chat = store.acquire(id.clone()).await?;
    let mark = chat.watermark().await?;
    let public = chat.records(mark, covered).await?;
    assert!(
        matches!(&public.records[1].1.content, RecordContent::Assistant { text, .. } if text.len() <= MAX_TEXT_BYTES && !text.ends_with('雪'))
    );
    let user = "New question";
    let payload = |prompt: &str, input: &str| -> Vec<String> {
        assert!(prompt.starts_with(&format!("{input}\n\n<historical-reference>\n")));
        assert_eq!(prompt.matches("</historical-reference>").count(), 1);
        assert!(!prompt.contains("private reasoning"));
        prompt
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| {
                let entry: Value = serde_json::from_str(line).unwrap();
                entry["text"].as_str().unwrap().to_owned()
            })
            .collect()
    };
    let input = Input::new(user, None);
    let context = prepare(&chat, BackendId::Codex, Watermark::default(), mark, input)
        .await?
        .unwrap();
    assert_eq!(
        payload(&context.prompt(BackendId::Codex, user)?, user),
        expected
    );
    let delta = prepare(&chat, BackendId::Pi, covered, mark, input)
        .await?
        .unwrap();
    assert_eq!(
        payload(&delta.prompt(BackendId::Pi, user)?, user),
        expected[262..]
    );
    let large_input = "x".repeat(MAX_TEXT_BYTES);
    let limited = Input {
        text: user,
        token_budget: Some(2048),
    };
    let compact = prepare(&chat, BackendId::Pi, Watermark::default(), mark, limited)
        .await?
        .unwrap();
    assert!(compact.selected.is_empty());
    let combined = compact.prompt(BackendId::Codex, user)?.len() + 128;
    limited.check_resident(BackendId::Codex, Some(&compact), 128, combined)?;
    assert!(matches!(
        limited.check_resident(BackendId::Codex, Some(&compact), 128, combined - 1),
        Err(Error::ContextModelBudget)
    ));
    assert!(matches!(
        limited.check_resident(BackendId::Dsh, None, 2047, usize::MAX),
        Err(Error::ContextModelBudget)
    ));
    assert!(compact
        .prompt(BackendId::Pi, user)?
        .contains("history_omitted"));
    assert!(matches!(
        compact.prompt(BackendId::Pi, &large_input),
        Err(Error::ContextModelBudget)
    ));
    assert!(matches!(
        prepare(
            &chat,
            BackendId::Cursor,
            Watermark::default(),
            mark,
            limited
        )
        .await,
        Err(Error::ContextModelBudget)
    ));
    let large = Input::new(&large_input, None);
    for backend in [BackendId::Antigravity, BackendId::Cursor] {
        let near_limit = "x".repeat(text_limit(backend) - MAX_TEXT_BYTES);
        let input = Input::new(&near_limit, None);
        assert!(matches!(
            prepare(&chat, backend, Watermark::default(), mark, input).await,
            Err(Error::ContextTransportCapacity)
        ));
    }
    let indexed = prepare_for(
        &chat,
        BackendId::Antigravity,
        Watermark::default(),
        mark,
        large,
        true,
    )
    .await?
    .unwrap();
    assert!(indexed.selected.is_empty());
    assert_eq!(
        indexed.recovery(&chat).await,
        Some(ContextRecovery::Partial { turns: None })
    );
    let index: Value = serde_json::from_str(
        indexed
            .reference
            .lines()
            .find(|s| s.starts_with('{'))
            .unwrap(),
    )?;
    assert_eq!(index["kind"], "history_omitted");
    assert_eq!(
        index["search"]["arguments"],
        serde_json::json!({"after":0,"through":mark.sequence()})
    );
    assert!(!indexed.reference.contains("Question 132"));
    let claude = prepare(&chat, BackendId::Claude, Watermark::default(), mark, large)
        .await?
        .unwrap();
    assert_eq!(
        payload(
            &claude.prompt(BackendId::Claude, &large_input)?,
            &large_input
        ),
        expected
    );
    assert_eq!(chat.watermark().await?, mark);
    assert!(chat.unsettled(None).await?.is_empty());

    let (log, _) = LiveTranscript::attach(
        chat.clone(),
        BackendId::Pi,
        &attached,
        None,
        "new-pi".into(),
        None,
        Some(ContextReference::new(context)),
    )
    .await?;
    assert!(
        log.has_pending_context(),
        "a handoff with more than 256 records must reach the ledger"
    );
    let binding = log.task_parent().0;
    let stale = chat.compaction_source(binding.clone(), None).await?;
    assert_eq!(stale.covered, covered);
    let page = chat
        .agent_history_search(
            binding.clone(),
            serde_json::from_value(index["search"]["arguments"].clone())?,
        )
        .await?;
    let message = chat
        .agent_history_read(
            binding.clone(),
            serde_json::from_value(serde_json::json!({"id":page["records"][1]["id"]}))?,
        )
        .await?;
    assert_eq!(message["message"]["text"], "Question 132");
    assert!(chat.commit_omission(binding.clone(), [1; 32], 10).await?);
    assert!(!chat.commit_omission(binding.clone(), [1; 32], 1).await?);
    drop(log);
    drop(chat);
    drop(store);
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let chat = store.acquire(id.clone()).await?;
    let fallback = prepare(&chat, BackendId::Codex, Watermark::default(), mark, input)
        .await?
        .unwrap();
    let retained = payload(&fallback.prompt(BackendId::Codex, user)?, user);
    assert_eq!(&retained[1..], &expected[244..]);
    assert_eq!(
        fallback.recovery(&chat).await,
        Some(ContextRecovery::Partial {
            turns: std::num::NonZeroU32::new(10)
        })
    );
    chat.append(Record {
        id: RecordId::random()?,
        binding: binding.clone(),
        run: Some(RunId::random()?),
        native_item: None,
        content: RecordContent::RunOutcome {
            outcome: RunOutcome::Completed,
        },
        attachments: vec![],
    })
    .await?;
    assert!(matches!(
        chat.commit_checkpoint(binding.clone(), stale, "stale".into(), None)
            .await,
        Err(Error::Conflict("Conversation changed during compaction"))
    ));
    assert!(chat.context_checkpoint().await?.is_none());
    let source = chat.compaction_source(binding.clone(), None).await?;
    chat.commit_checkpoint(binding, source, "Decisions from earlier turns".into(), None)
        .await?;
    drop(chat);
    drop(store);
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let chat = store.acquire(id).await?;
    let mark = chat.watermark().await?;
    let fresh = prepare(&chat, BackendId::Codex, Watermark::default(), mark, input)
        .await?
        .unwrap();
    let text = payload(&fresh.prompt(BackendId::Codex, user)?, user);
    assert_eq!(text[0], "Decisions from earlier turns");
    assert_eq!(fresh.recovery(&chat).await, Some(ContextRecovery::Summary));
    assert_eq!(&text[1..], &expected[262..]);
    let reuse = prepare(&chat, BackendId::Pi, covered, mark, input)
        .await?
        .unwrap();
    assert_eq!(reuse.recovery(&chat).await, None);
    assert_eq!(
        payload(&reuse.prompt(BackendId::Pi, user)?, user),
        expected[262..]
    );
    assert!(matches!(
        prepare(
            &chat,
            BackendId::Pi,
            Watermark::from_sequence(1).unwrap(),
            mark,
            input
        )
        .await,
        Err(Error::Conflict(_))
    ));
    assert!(chat
        .records(mark, Watermark::default())
        .await?
        .records
        .iter()
        .any(|(_, r)| matches!(&r.content, RecordContent::User { text } if text == "Question 1")));
    Ok(())
}
