use super::*;
use crate::{
    live_transcript::LiveTranscript,
    storage::{ConversationId, RecordContent, Store, MAX_TEXT_BYTES},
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
async fn model_context_preserves_all_finalized_text_and_stops_before_oversize_delivery(
) -> anyhow::Result<()> {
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
    let chat = store.acquire(id).await?;
    let mark = chat.watermark().await?;
    let public = chat.records(mark, covered).await?;
    assert!(
        matches!(&public.records[1].1.content, RecordContent::Assistant { text } if text.len() <= MAX_TEXT_BYTES && !text.ends_with('雪'))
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
    let context = prepare(&chat, BackendId::Codex, Watermark::default(), mark, user)
        .await?
        .unwrap();
    assert_eq!(
        payload(&context.prompt(BackendId::Codex, user)?, user),
        expected
    );
    let delta = prepare(&chat, BackendId::Pi, covered, mark, user)
        .await?
        .unwrap();
    assert_eq!(
        payload(&delta.prompt(BackendId::Pi, user)?, user),
        expected[262..]
    );
    let large_input = "x".repeat(MAX_TEXT_BYTES);
    for backend in [BackendId::Antigravity, BackendId::Cursor] {
        assert!(matches!(
            prepare(&chat, backend, Watermark::default(), mark, &large_input).await,
            Err(Error::Limit(_))
        ));
    }
    let claude = prepare(
        &chat,
        BackendId::Claude,
        Watermark::default(),
        mark,
        &large_input,
    )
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
    Ok(())
}
