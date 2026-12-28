use super::*;
use crate::storage::{Binding, BindingId, ConversationId, Record, RecordId, RunId, Store};
use e_runtime::{
    shared_session::{ToolFacts, ToolKind, ToolStatus},
    tool_snapshot::ToolSnapshot,
};

async fn history(
    tmp: &tempfile::TempDir,
) -> anyhow::Result<(Store, ConversationId, Conversation, BindingId)> {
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
    Ok((store, id, lease, binding))
}

#[tokio::test]
async fn oversized_history_keeps_the_newest_suffix_and_pages_without_skips() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_store, id, lease, binding) = history(&tmp).await?;
    let mut expected = Vec::new();
    let facts = ToolFacts {
        kind: ToolKind::File,
        status: ToolStatus::Cancelled,
        operand: Some("a · b".into()),
        ..Default::default()
    };
    for i in 0..5 {
        let preview = (i != 0).then(|| {
            (
                "x".repeat(e_runtime::local_ipc::MAX_FRAME_BYTES / 4),
                Box::new(ToolSnapshot {
                    conversation: id.as_str().into(),
                    call: Some("f".repeat(32)),
                    result: None,
                    raw_call: None,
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

#[tokio::test]
async fn filtered_history_resumes_per_peer_without_replaying_private_replies() -> anyhow::Result<()>
{
    use crate::{
        shared_session::Service,
        storage::{RunOutcome, PAGE_SIZE},
    };
    use e_runtime::{
        local_ipc::Endpoint,
        session_client::{attach, Advertisement, Intent, SessionClient},
        shared_session::AttachTarget,
    };
    async fn next(peer: &mut SessionClient) -> anyhow::Result<ServerMessage> {
        let event = tokio::time::timeout(Duration::from_secs(5), peer.next()).await??;
        peer.commit(event.token)?;
        Ok(event.message)
    }

    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("state");
    let (store, id, lease, binding) = history(&tmp).await?;
    let mut marks = Vec::new();
    let tail = PAGE_SIZE + 1;
    for i in 0..tail + PAGE_SIZE {
        let content = match i {
            1..=PAGE_SIZE => RecordContent::RunOutcome {
                outcome: RunOutcome::Completed,
            },
            _ => RecordContent::User {
                text: i.to_string(),
            },
        };
        marks.push(
            lease
                .append(Record {
                    id: RecordId::random()?,
                    binding: binding.clone(),
                    run: Some(RunId::random()?),
                    native_item: None,
                    content,
                    attachments: vec![],
                })
                .await?
                .sequence(),
        );
    }
    drop(lease);
    let service = Service::new(store);
    let endpoint = Endpoint::new(&root)?;
    let mut listener = endpoint.listen()?;
    let server = service.clone();
    let handlers = tokio::spawn(async move {
        let mut jobs = tokio::task::JoinSet::new();
        for _ in 0..3 {
            let incoming = listener.accept().await?;
            let server = server.clone();
            jobs.spawn(async move { server.serve(incoming.negotiate().await?).await });
        }
        while let Some(done) = jobs.join_next().await {
            done??;
        }
        Ok::<_, anyhow::Error>(())
    });
    let target = || AttachTarget::Existing {
        conversation: id.as_str().into(),
        cursor: None,
    };
    let (mut owner, initial) =
        attach(endpoint.connect().await?, target(), Advertisement::Standard).await?;
    let (mut peer, _) = attach(
        endpoint.connect().await?,
        target(),
        Advertisement::Prompts(e_runtime::prompt::Frontend::Desktop, |_| {
            Ok(["desktop.image", "desktop.chart"]
                .map(|id| e_runtime::prompt::Section {
                    id: id.into(),
                    text: "observer-only".into(),
                })
                .into())
        }),
    )
    .await?;
    assert!(initial.control.controller);
    assert_eq!(
        initial
            .page
            .unwrap()
            .entries
            .iter()
            .map(|entry| entry.sequence)
            .collect::<Vec<_>>(),
        marks[tail..]
    );
    for client in [&mut owner, &mut peer] {
        assert!(matches!(
            next(client).await?,
            ServerMessage::Update {
                sequence: 1,
                update: Update::Control(_)
            }
        ));
    }
    owner.older().await?;
    owner.request(Intent::TakeControl).await.unwrap();
    assert!(
        matches!(next(&mut owner).await?, ServerMessage::History { before: Some(before), entries } if before == marks[1] && entries.is_empty())
    );
    let resume = owner.resume_point();
    assert!(matches!(
        next(&mut owner).await?,
        ServerMessage::Update {
            sequence: 2,
            update: Update::Control(_)
        }
    ));
    assert!(matches!(
        next(&mut owner).await?,
        ServerMessage::Reply { id: 1, error: None }
    ));
    owner.detach().await?;
    for sequence in [2, 3] {
        assert!(
            matches!(next(&mut peer).await?, ServerMessage::Update { sequence: actual, update: Update::Control(_) } if actual == sequence)
        );
    }
    assert_eq!(peer.cursor().unwrap().before, Some(marks[tail]));
    let (mut resumed, state) = resume
        .reconnect(endpoint.connect().await?, Advertisement::Standard)
        .await?;
    assert!(state.page.is_none());
    resumed.older().await?;
    for sequence in [2, 3] {
        assert!(
            matches!(next(&mut resumed).await?, ServerMessage::Update { sequence: actual, update: Update::Control(_) } if actual == sequence)
        );
    }
    assert!(
        matches!(next(&mut resumed).await?, ServerMessage::History { before: None, entries } if entries.len() == 1 && entries[0].sequence == marks[0])
    );
    assert!(!resumed.can_page());
    peer.older().await?;
    assert!(
        matches!(next(&mut peer).await?, ServerMessage::History { before: Some(before), entries } if before == marks[1] && entries.is_empty())
    );
    peer.detach().await?;
    resumed.detach().await?;
    tokio::time::timeout(Duration::from_secs(5), handlers).await???;
    service.shutdown().await;
    Ok(())
}
