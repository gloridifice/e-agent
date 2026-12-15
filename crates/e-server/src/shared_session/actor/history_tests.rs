use super::*;
use crate::storage::{Binding, BindingId, ConversationId, Record, RecordId, RunId, Store};
use e_runtime::{
    shared_session::{ToolFacts, ToolKind, ToolStatus},
    tool_snapshot::ToolSnapshot,
};

#[tokio::test]
async fn oversized_history_keeps_the_newest_suffix_and_pages_without_skips() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let id = ConversationId::random()?;
    let lease = store
        .create(id.clone(), tmp.path().into(), "History".into())
        .await?;
    let binding = BindingId::random()?;
    lease
        .add_binding(Binding {
            id: binding.clone(),
            agent_instance: "pi".into(),
            compatibility: "test".into(),
            native: None,
        })
        .await?;
    lease
        .activate(None, binding.clone(), RecordId::random()?)
        .await?;
    let mut expected = Vec::new();
    let facts = ToolFacts {
        kind: ToolKind::File,
        status: ToolStatus::Cancelled,
        operand: Some("a · b".into()),
    };
    for i in 0..5 {
        let preview = (i != 0).then(|| {
            (
                "x".repeat(e_runtime::local_ipc::MAX_FRAME_BYTES / 4),
                Box::new(ToolSnapshot {
                    conversation: id.as_str().into(),
                    call: Some("f".repeat(32)),
                    result: None,
                }),
            )
        });
        let mark = lease
            .append(Record {
                id: RecordId::random()?,
                binding: binding.clone(),
                run: Some(RunId::random()?),
                native_item: None,
                content: RecordContent::ToolSummary {
                    tool: "File".into(),
                    summary: "Completed".into(),
                    facts: facts.clone(),
                    preview,
                },
                attachments: vec![],
            })
            .await?;
        expected.push(mark.sequence());
    }
    let (recent, next) = page(Some(&lease), None).await?;
    let (older, end) = page(Some(&lease), next).await?;
    assert_eq!(next.map(Watermark::sequence), Some(expected[2]));
    assert!(end.is_none());
    let mut seen = Vec::new();
    for message in [older, recent] {
        measure(&message)?;
        let ServerMessage::History { entries, .. } = message.as_ref() else {
            panic!("missing history")
        };
        for entry in entries {
            match &entry.fact {
                HistoryFact::Tool { facts: actual, .. } if seen.is_empty() => {
                    assert_eq!(actual, &facts)
                }
                HistoryFact::ToolSnapshot {
                    facts: actual,
                    snapshot,
                    ..
                } => {
                    assert_eq!(actual, &facts);
                    assert!(snapshot.load(tmp.path(), id.as_str()).is_err());
                }
                _ => panic!("changed history metadata"),
            }
            seen.push(entry.sequence);
        }
    }
    assert_eq!(seen, expected);
    Ok(())
}
