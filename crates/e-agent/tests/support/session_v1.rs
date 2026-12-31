// A versioned, scripted service peer shared by the terminal and desktop integration tests.
use e_runtime::{
    agent::{Question, TimelineEvent, TimelineFact, TimelineRecord},
    local_ipc::{Connection, Listener},
    prompt_queue::PromptDelivery,
    shared_session::{
        Action, AttachMode, AttachTarget, ChildDecision, ChildReview, ChildTaskStatus,
        ClientMessage, Control, HistoryEntry, HistoryFact, Route, ServerMessage, Submission,
        SubmissionPhase, Update,
    },
    AgentEvent, BackendId, Binding,
};

pub const ID: &str = "00000000000000000000000000000001";
const BINDING: Binding = Binding {
    instance: 1,
    epoch: 5,
};

fn history(before: Option<u64>, items: &[(u64, &str)]) -> ServerMessage {
    ServerMessage::History {
        before,
        entries: items
            .iter()
            .map(|&(sequence, text)| HistoryEntry {
                sequence,
                fact: HistoryFact::User(text.into()),
            })
            .collect(),
    }
}

fn waiting() -> Submission {
    Submission {
        id: 40,
        route: Route {
            backend: BackendId::Pi,
            model: None,
        },
        text: "waiting".into(),
        delivery: PromptDelivery::AfterTurn,
        phase: SubmissionPhase::Waiting,
        agent_transition: false,
        display: None,
        record: None,
    }
}

async fn open(
    listener: &mut Listener,
    charts: bool,
    at: Option<u64>,
) -> anyhow::Result<Connection> {
    let mut peer = listener.accept().await?.negotiate().await?;
    let target = match peer.recv().await? {
        Some(ClientMessage::AttachWithPrompts {
            target, frontend, ..
        }) => {
            assert_eq!(frontend == e_runtime::prompt::Frontend::Desktop, charts);
            peer.send(&e_runtime::prompt::Settings::default()).await?;
            let sections = peer
                .recv::<Vec<e_runtime::prompt::Section>>()
                .await?
                .unwrap();
            assert_eq!(sections.iter().any(|s| s.id == "desktop.chart"), charts);
            target
        }
        _ => panic!("wrong attachment advertisement"),
    };
    let AttachTarget::Existing {
        conversation,
        cursor,
    } = target
    else {
        panic!("wrong target")
    };
    assert_eq!(conversation, ID);
    assert_eq!(
        cursor.map(|c| (c.stream, c.sequence, c.before)),
        at.map(|n| ("S".into(), n, None))
    );
    let (mode, stream, sequence, generation, binding) = match at {
        None => (AttachMode::Initial, "S", 0, 7, None),
        Some(3) => (AttachMode::Resume, "S", 3, 8, None),
        Some(5) => (
            AttachMode::Snapshot {
                durable_through: 11,
                state_events: 5,
            },
            "R",
            12,
            10,
            Some(BINDING),
        ),
        _ => unreachable!(),
    };
    let before = (at != Some(3)).then_some(9);
    peer.send(&ServerMessage::Attached {
        conversation,
        backend: BackendId::Pi,
        route: None,
        cwd: std::env::temp_dir(),
        title: "test".into(),
        seed_draft: None,
        stream: stream.into(),
        mode,
        sequence,
        replay_through: match at {
            None => 2,
            Some(3) => 4,
            _ => sequence,
        },
        control: Control {
            controller: at != Some(3),
            generation,
        },
        binding,
        before,
        worktree_discovery_us: None,
        worktree_count: 0,
        permissions: Default::default(),
    })
    .await?;
    if before.is_some() {
        peer.send(&history(before, &[(9, "same"), (11, "same")]))
            .await?;
    }
    Ok(peer)
}

async fn expect_send(peer: &mut Connection, expected: &str) -> anyhow::Result<u64> {
    let Some(ClientMessage::Act {
        id,
        generation: 7,
        binding: Some(binding),
        action: Action::Submit { text, route, .. },
    }) = peer.recv().await?
    else {
        panic!("expected a fenced submission")
    };
    assert_eq!(binding, BINDING);
    assert_eq!(route.backend, BackendId::Pi);
    assert_eq!(text, expected);
    Ok(id)
}

pub fn task(id: &str, label: &str, finished_unix_ms: Option<u64>) -> ChildTaskStatus {
    ChildTaskStatus {
        group: None,
        watch_target: None,
        task: id.into(),
        label: label.into(),
        backend: BackendId::Pi,
        model: None,
        started_unix_ms: 10,
        retrying: false,
        command: false,
        finished_unix_ms,
        command_log: None,
        worktree_branch: None,
    }
}

pub async fn serve(mut listener: Listener, charts: bool) -> anyhow::Result<Connection> {
    let mut peer = open(&mut listener, charts, None).await?;
    let send = |sequence, update| ServerMessage::Update { sequence, update };
    peer.send(&send(1, Update::Binding(Some(BINDING)))).await?;
    peer.send(&send(2, Update::Submissions(vec![waiting()])))
        .await?;
    assert!(matches!(
        peer.recv().await?,
        Some(ClientMessage::Older { before: 9 })
    ));
    let id = expect_send(&mut peer, "first").await?;
    peer.send(&ServerMessage::Reply { id, error: None }).await?;
    peer.send(&history(Some(6), &[])).await?;
    peer.send(&send(3, Update::Submissions(vec![]))).await?;
    assert!(matches!(
        peer.recv().await?,
        Some(ClientMessage::Older { before: 6 })
    ));
    peer.send(&history(None, &[(1, "one"), (5, "five")]))
        .await?;
    assert_ne!(expect_send(&mut peer, "unknown").await?, id);
    drop(peer);
    let mut peer = open(&mut listener, charts, Some(3)).await?;
    peer.send(&send(4, Update::Title("resumed".into()))).await?;
    let Some(ClientMessage::TakeControl { generation: 8, id }) = peer.recv().await? else {
        panic!("unexpected replay or wrong takeover")
    };
    peer.send(&send(
        5,
        Update::Control(Control {
            controller: true,
            generation: 9,
        }),
    ))
    .await?;
    peer.send(&ServerMessage::Reply { id, error: None }).await?;
    peer.send(&send(7, Update::Title("must not publish".into())))
        .await?;
    // Keep the connection open: the gap, not EOF, must trigger this replacement.
    let mut replacement = open(&mut listener, charts, Some(5)).await?;
    let partial = TimelineFact::AssistantChunk {
        text: "partial".into(),
        reasoning: String::new(),
        turn: Some(1),
        step: Some(1),
        usage: None,
    };
    replacement
        .send(&ServerMessage::SnapshotEvent {
            event: AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                sequence: None,
                source_sequences: vec![],
                surface: None,
                time_ms: None,
                fact: partial,
            })),
        })
        .await?;
    replacement
        .send(&ServerMessage::SnapshotEvent {
            event: e_runtime::shared_session::ObservationStatus::Reconnecting {
                attempt: 2,
                max: 3,
            }
            .event(),
        })
        .await?;
    replacement
        .send(&ServerMessage::SnapshotChildDecisions {
            decisions: vec![ChildDecision {
                task: "child".into(),
                review: ChildReview::Questions {
                    request_id: "q".into(),
                    session_id: "s".into(),
                    questions: vec![Question {
                        id: "one".into(),
                        question: "Child question".into(),
                        header: None,
                        options: None,
                        multi_select: false,
                        allow_other: false,
                    }],
                },
            }],
        })
        .await?;
    replacement
        .send(&ServerMessage::SnapshotChildTasks {
            callbacks_paused: true,
            tasks: vec![
                task("child", "task", None),
                task("queued", "waiting result", Some(20)),
            ],
        })
        .await?;
    replacement
        .send(&ServerMessage::SnapshotSubmissions {
            entries: vec![waiting()],
        })
        .await?;
    Ok(replacement)
}
