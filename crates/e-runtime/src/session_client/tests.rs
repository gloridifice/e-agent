use super::*;
use crate::{
    local_ipc::Endpoint,
    shared_session::{HistoryFact, Update},
};

fn header(mode: AttachMode) -> ServerMessage {
    ServerMessage::Attached {
        conversation: "C".into(),
        backend: BackendId::Pi,
        route: None,
        cwd: PathBuf::new(),
        title: String::new(),
        seed_draft: None,
        stream: "S".into(),
        mode,
        sequence: 0,
        replay_through: 0,
        control: Control {
            controller: true,
            generation: 7,
        },
        binding: None,
        before: Some(9),
        worktree_discovery_us: None,
        worktree_count: 0,
        permissions: Default::default(),
    }
}

fn history(before: Option<u64>, records: &[u64]) -> ServerMessage {
    ServerMessage::History {
        before,
        entries: records
            .iter()
            .map(|&sequence| HistoryEntry {
                sequence,
                fact: HistoryFact::User("same".into()),
            })
            .collect(),
    }
}

async fn open(
    cursor: Option<Cursor>,
    frames: Vec<ServerMessage>,
) -> io::Result<(SessionClient, Attachment, Connection)> {
    script(cursor, frames, false).await
}

async fn script(
    cursor: Option<Cursor>,
    frames: Vec<ServerMessage>,
    disconnect: bool,
) -> io::Result<(SessionClient, Attachment, Connection)> {
    let root = tempfile::tempdir()?;
    let endpoint = Endpoint::new(root.path().join("state"))?;
    let mut listener = endpoint.listen()?;
    let (connection, mut peer) = tokio::try_join!(endpoint.connect(), async {
        listener.accept().await?.negotiate().await
    })?;
    let target = AttachTarget::Existing {
        conversation: "C".into(),
        cursor,
    };
    let (result, sent) = tokio::join!(
        attach(connection, target, Advertisement::Standard),
        async move {
            assert!(matches!(
                peer.recv().await?,
                Some(ClientMessage::Attach { .. })
            ));
            for frame in frames {
                peer.send(&frame).await?;
            }
            Ok::<_, io::Error>((!disconnect).then_some(peer))
        }
    );
    let (client, attachment) = result?;
    Ok((
        client,
        attachment,
        sent?.expect("published truncated snapshot"),
    ))
}

#[tokio::test]
async fn remote_substreams_cannot_request_local_launch_options_or_publish_legacy_drafts(
) -> io::Result<()> {
    use super::remote::{Open, SessionStream};
    let (a, b) = tokio::io::duplex(4096);
    let mut server = SessionStream::new(a);
    let (_, mut writer) = SessionStream::new(b).split();
    writer
        .send(&serde_json::json!({
            "session": "observe", "workspace": "project", "revision": 7, "conversation": "C", "cursor": null,
            "executable": "untrusted"
        }))
        .await?;
    assert_eq!(
        server.accept().await.err().unwrap().kind(),
        io::ErrorKind::InvalidData
    );

    let (a, b) = tokio::io::duplex(4096);
    let mut server = SessionStream::new(a);
    let peer = async move {
        let request = server.accept().await?;
        assert_eq!(request.workspace(), "project");
        assert_eq!(request.revision(), 7);
        let (_, mut writer) = server.split();
        let mut frame = header(AttachMode::Initial);
        if let ServerMessage::Attached { seed_draft, .. } = &mut frame {
            *seed_draft = Some("private text".into());
        }
        writer.send(&frame).await?;
        writer.send(&history(Some(9), &[9])).await
    };
    let (result, sent) = tokio::join!(
        SessionStream::new(b).attach(Open::Observe {
            workspace: "project".into(),
            revision: 7,
            conversation: "C".into(),
            cursor: None,
        }),
        peer
    );
    sent?;
    assert_eq!(result.err().unwrap().kind(), io::ErrorKind::InvalidData);
    Ok(())
}

#[tokio::test]
async fn rejects_inconsistent_preambles_before_publication() -> io::Result<()> {
    let snapshot = |state_events| {
        header(AttachMode::Snapshot {
            durable_through: 11,
            state_events,
        })
    };
    let page = || history(Some(9), &[9, 11]);
    let tasks = || ServerMessage::SnapshotChildTasks {
        tasks: vec![],
        callbacks_paused: false,
    };
    let mut wrong = snapshot(0);
    if let ServerMessage::Attached { conversation, .. } = &mut wrong {
        *conversation = "other".into();
    }
    for frames in [
        vec![wrong],
        vec![snapshot(0), history(Some(8), &[9])],
        vec![snapshot(0), history(Some(9), &[9, 12])],
        vec![snapshot(0), history(Some(9), &[11, 9])],
        vec![snapshot(2), page(), tasks(), tasks()],
        vec![
            snapshot(2),
            page(),
            ServerMessage::SnapshotChildDecisions { decisions: vec![] },
            ServerMessage::SnapshotChildDecisions { decisions: vec![] },
        ],
        vec![snapshot(1), page(), page()],
        vec![
            snapshot(1),
            page(),
            ServerMessage::Reply { id: 1, error: None },
        ],
        vec![snapshot(usize::MAX)],
        vec![header(AttachMode::Resume)],
    ] {
        assert_eq!(
            open(None, frames).await.err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }
    assert_eq!(
        script(None, vec![snapshot(2), page(), tasks()], true)
            .await
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::UnexpectedEof
    );
    for parent in [
        Some(Binding {
            instance: 1,
            epoch: 5,
        }),
        None,
    ] {
        let mut replacement = snapshot(6);
        if let ServerMessage::Attached { binding, .. } = &mut replacement {
            *binding = parent;
        }
        let status = |status| ServerMessage::SnapshotEvent {
            event: AgentEvent::Session(crate::agent::SessionEvent::Status(status)),
        };
        use crate::{
            agent::{AgentStatus, TimelineEvent, TimelineFact, TimelineRecord},
            prompt_queue::PromptDelivery,
            shared_session::{ChildReview, Route, SubmissionPhase},
        };
        let (_, attachment, _) = open(
            Some(Cursor {
                stream: "expired".into(),
                sequence: 77,
                before: None,
            }),
            vec![
                replacement,
                page(),
                status(AgentStatus::Running),
                ServerMessage::SnapshotEvent {
                    event: AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                        sequence: None,
                        source_sequences: vec![],
                        surface: None,
                        time_ms: None,
                        fact: TimelineFact::AssistantChunk {
                            text: "partial".into(),
                            reasoning: String::new(),
                            turn: Some(1),
                            step: Some(1),
                            usage: None,
                        },
                    })),
                },
                ServerMessage::SnapshotChildDecisions {
                    decisions: vec![ChildDecision {
                        task: "child".into(),
                        review: ChildReview::Questions {
                            request_id: "q".into(),
                            session_id: "s".into(),
                            questions: vec![],
                        },
                    }],
                },
                ServerMessage::SnapshotChildTasks {
                    callbacks_paused: true,
                    tasks: vec![ChildTaskStatus {
                        group: None,
                        watch_target: None,
                        task: "child".into(),
                        label: "worker".into(),
                        command_log: None,
                        worktree_branch: None,
                        backend: BackendId::Pi,
                        model: None,
                        started_unix_ms: 10,
                        retrying: false,
                        command: false,
                        finished_unix_ms: None,
                    }],
                },
                ServerMessage::SnapshotSubmissions {
                    entries: vec![Submission {
                        id: 40,
                        route: Route {
                            backend: BackendId::Pi,
                            model: None,
                        },
                        delivery: PromptDelivery::AfterTurn,
                        text: "waiting".into(),
                        record: None,
                        phase: SubmissionPhase::Waiting,
                        agent_transition: false,
                        display: None,
                    }],
                },
                status(AgentStatus::Waiting),
            ],
        )
        .await?;
        assert_eq!(attachment.page.unwrap().entries.len(), 2);
        assert!(matches!(attachment.children.as_slice(), [decision] if decision.task == "child"));
        assert!(attachment.callbacks_paused);
        assert!(matches!(attachment.child_tasks.as_slice(), [task] if task.started_unix_ms == 10));
        assert!(
            matches!(attachment.submissions.as_slice(), [entry] if entry.id == 40 && entry.phase == SubmissionPhase::Waiting)
        );
        assert!(matches!(
            attachment.events.as_slice(),
            [
                AgentEvent::Session(crate::agent::SessionEvent::Status(AgentStatus::Running)),
                AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord { fact: TimelineFact::AssistantChunk { text, .. }, .. })),
                AgentEvent::Session(crate::agent::SessionEvent::Status(AgentStatus::Waiting))
            ] if text == "partial"
        ));
    }
    for (stream, sequence, before) in [("R", 0, Some(9)), ("S", 1, Some(9)), ("S", 0, None)] {
        let cursor = Cursor {
            stream: stream.into(),
            sequence,
            before,
        };
        assert_eq!(
            open(Some(cursor), vec![header(AttachMode::Resume)])
                .await
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
    Ok(())
}

mod requests;

#[tokio::test]
async fn history_and_live_progress_commit_independently() -> io::Result<()> {
    let initial = || vec![header(AttachMode::Initial), history(Some(9), &[9, 11])];
    let (mut client, _, mut peer) = open(None, initial()).await?;
    let (_, resumed, _) = open(client.cursor(), vec![header(AttachMode::Resume)]).await?;
    assert!(resumed.page.is_none());
    client.older().await?;
    assert!(client.older().await.is_err());
    assert!(matches!(
        peer.recv().await?,
        Some(ClientMessage::Older { before: 9 })
    ));
    let unavailable = |before| ServerMessage::HistoryUnavailable { before, busy: true };
    peer.send(&unavailable(9)).await?;
    let failed = client.next().await?;
    assert!(!client.can_page());
    client.commit(failed.token)?;
    assert!(client.can_page());
    client.older().await?;
    assert!(matches!(
        peer.recv().await?,
        Some(ClientMessage::Older { before: 9 })
    ));
    let update = |sequence| ServerMessage::Update {
        sequence,
        update: Update::Title("title".into()),
    };
    peer.send(&update(1)).await?;
    peer.send(&history(Some(6), &[])).await?;
    let live = client.next().await?;
    assert!(client.cursor().is_none());
    assert!(client.next().await.is_err());
    client.commit(live.token)?;
    assert_eq!(client.cursor().unwrap().before, Some(9));
    let page = client.next().await?;
    assert!(matches!(page.message, ServerMessage::History { entries, .. } if entries.is_empty()));
    client.commit(page.token)?;
    peer.send(&update(3)).await?;
    assert!(client.next().await.is_err());
    let saved = client.cursor().unwrap();
    assert_eq!((saved.sequence, saved.before), (1, Some(6)));
    assert!(client.older().await.is_err());
    for (requested, page) in [
        (false, unavailable(9)),
        (true, unavailable(8)),
        (false, history(None, &[1])),
        (true, history(Some(9), &[])),
        (true, history(None, &[9])),
    ] {
        let (mut client, _, mut peer) = open(None, initial()).await?;
        if requested {
            client.older().await?;
        }
        peer.send(&page).await?;
        assert!(client.next().await.is_err());
        assert_eq!(client.cursor().unwrap().before, Some(9));
    }
    Ok(())
}
