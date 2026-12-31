use super::*;
use e_runtime::{
    local_ipc::{Connection, Listener},
    shared_session::{AttachMode, ClientMessage},
};

mod trace {
    include!("../../../tests/support/session_v1.rs");
}

fn native_attached() -> Update {
    use e_runtime::agent::{AgentStatus, AttachedSession, SessionEvent};
    Update::Agent(AgentEvent::Session(SessionEvent::Attached(
        AttachedSession {
            id: "new-native-session".into(),
            status: AgentStatus::Idle,
            protocol_version: None,
            max_frame_bytes: None,
            provider: None,
            model: None,
            mode: None,
            title: None,
            workspace: None,
        },
    )))
}

#[tokio::test]
async fn session_trace_v1() -> anyhow::Result<()> {
    use e_tui::display::{CardRole, DisplayItem};
    let tmp = tempfile::tempdir()?;
    let endpoint = Endpoint::new(tmp.path().join("state"))?;
    let server = trace::serve(endpoint.listen()?, false);
    let client = async {
        let attached = attach(
            &endpoint,
            AttachTarget::Existing {
                conversation: trace::ID.into(),
                cursor: None,
            },
        )
        .await?;
        let client = new_client(
            attached,
            Config::default(),
            vec![],
            None,
            &mut HashMap::new(),
        )
        .await?;
        let mut pane = Pane::new(client);
        let users = |pane: &Pane<'_>| {
            pane.client
                .state
                .lock()
                .unwrap()
                .transcript
                .nodes()
                .iter()
                .filter_map(|n| match &n.item {
                    DisplayItem::Card(c) if c.role == CardRole::User => Some(c.copy_source.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(users(&pane), ["same", "same"]);
        apply(&mut pane, &endpoint).await?;
        apply(&mut pane, &endpoint).await?;
        assert!(
            matches!(pane.client.queued.as_slice(), [entry] if entry.id == 40 && entry.route.backend == BackendId::Pi)
        );
        let older = || AgentRequest::History {
            before_sequence: 0,
            limit: 32,
        };
        pane.client.agent_request(older()).await?;
        pane.client
            .prompt(PromptInput::text("first"), PromptDelivery::AfterTurn)
            .await?;
        pane.client
            .state
            .lock()
            .unwrap()
            .interaction
            .input
            .restore_text("newer".into());
        apply(&mut pane, &endpoint).await?;
        assert!(pane.client.pending.is_none());
        assert_eq!(
            pane.client.state.lock().unwrap().interaction.input.buf,
            "newer"
        );
        apply(&mut pane, &endpoint).await?;
        apply(&mut pane, &endpoint).await?;
        assert!(pane.client.queued.is_empty());
        pane.client.agent_request(older()).await?;
        apply(&mut pane, &endpoint).await?;
        assert_eq!(users(&pane), ["one", "five", "same", "same"]);
        pane.client
            .prompt(PromptInput::text("unknown"), PromptDelivery::AfterTurn)
            .await?;
        apply(&mut pane, &endpoint).await?;
        pane.refresh(&endpoint, false);
        assert!(pane.uncertain.is_some());
        let event = pane.next().await;
        pane.apply(event, &endpoint, &mut None, &mut HashMap::new())
            .await?;
        assert!(!pane.client.control.controller);
        assert_eq!(pane.client.binding.unwrap().epoch, 5);
        apply(&mut pane, &endpoint).await?;
        assert_eq!(
            pane.client
                .state
                .lock()
                .unwrap()
                .session
                .session_title
                .as_deref(),
            Some("resumed")
        );
        pane.client.request(None, None).await?;
        apply(&mut pane, &endpoint).await?;
        assert!(pane.client.control.controller);
        apply(&mut pane, &endpoint).await?;
        assert!(pane.client.pending.is_none());
        apply(&mut pane, &endpoint).await?;
        assert_eq!(
            pane.client
                .state
                .lock()
                .unwrap()
                .session
                .session_title
                .as_deref(),
            Some("resumed")
        );
        pane.refresh(&endpoint, false);
        let event = pane.next().await;
        pane.apply(event, &endpoint, &mut None, &mut HashMap::new())
            .await?;
        assert_eq!(users(&pane), ["same", "same"]);
        assert!(matches!(pane.client.queued.as_slice(), [entry] if entry.id == 40));
        let state = pane.client.state.lock().unwrap();
        assert_eq!(state.interaction.input.buf, "newer");
        assert_eq!(state.interaction.question.as_deref(), Some("q"));
        assert!(state.session.has_active_delegated_tasks());
        assert!(state
            .transcript
            .nodes()
            .iter()
            .any(|node| matches!(&node.item, DisplayItem::Block(b) if b.content == "partial")));
        assert!(state.transcript.nodes().iter().any(|node| {
            matches!(&node.item, DisplayItem::Block(b) if b.content.contains("2/3"))
        }));
        drop(state);
        Ok::<_, anyhow::Error>(Box::new(pane))
    };
    let (mut peer, mut pane) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(Box::pin(server), Box::pin(client))
    })
    .await??;
    for (sequence, update) in [(13, native_attached()), (14, Update::Binding(None))] {
        peer.send(&ServerMessage::Update { sequence, update })
            .await?;
        Box::pin(apply(&mut pane, &endpoint)).await?;
        assert_eq!(
            pane.client
                .state
                .lock()
                .unwrap()
                .interaction
                .question
                .as_deref(),
            Some("q")
        );
    }
    Box::pin(type_keys(&mut pane, "\x1b")).await?;
    assert!(matches!(
        next_action(&mut peer, 1).await?,
        Action::RespondToChild {
            task, response: e_runtime::shared_session::ChildResponse::CancelQuestions { request_id }
        } if task == "child" && request_id == "q"
    ));
    assert_eq!(
        pane.client.state.lock().unwrap().interaction.input.buf,
        "newer"
    );
    Ok(())
}

async fn open<'a>(
    endpoint: &'a Endpoint,
    listener: &mut Listener,
) -> anyhow::Result<(Pane<'a>, Connection)> {
    open_route(
        endpoint,
        listener,
        BackendId::Pi,
        None,
        false,
        Config::default(),
    )
    .await
}

async fn open_route<'a>(
    endpoint: &'a Endpoint,
    listener: &mut Listener,
    backend: BackendId,
    route: Option<ModelSelection>,
    fresh: bool,
    config: Config,
) -> anyhow::Result<(Pane<'a>, Connection)> {
    let conversation = ConversationId::random()?.as_str().to_owned();
    let target = match (fresh, backend) {
        (true, BackendId::Pi) => AttachTarget::NewPi {
            cwd: None,
            executable: None,
            project_approval: None,
            route: route.clone(),
        },
        (true, BackendId::Codex) => AttachTarget::NewCodex {
            cwd: None,
            executable: None,
            route: route.clone(),
        },
        _ => AttachTarget::Existing {
            conversation: conversation.clone(),
            cursor: None,
        },
    };
    let serve = async {
        let mut peer = listener.accept().await?.negotiate().await?;
        match peer.recv().await? {
            Some(ClientMessage::AttachWithPrompts {
                frontend: e_runtime::prompt::Frontend::Tui,
                target:
                    AttachTarget::Existing {
                        conversation: id,
                        cursor: None,
                    },
                ..
            }) if !fresh => assert_eq!(id, conversation),
            Some(ClientMessage::AttachWithPrompts {
                frontend: e_runtime::prompt::Frontend::Tui,
                target:
                    AttachTarget::NewPi {
                        route: selected, ..
                    }
                    | AttachTarget::NewCodex {
                        route: selected, ..
                    },
                ..
            }) if fresh => assert_eq!(selected, route),
            _ => panic!("unexpected attachment"),
        }
        peer.send(&e_runtime::prompt::Settings::default()).await?;
        assert!(peer
            .recv::<Vec<e_runtime::prompt::Section>>()
            .await?
            .unwrap()
            .is_empty());
        peer.send(&ServerMessage::Attached {
            conversation,
            backend,
            route,
            cwd: endpoint.state_dir().into(),
            title: "test".into(),
            seed_draft: None,
            stream: "S".into(),
            mode: AttachMode::Initial,
            worktree_count: 0,
            permissions: Default::default(),
            sequence: 0,
            replay_through: 0,
            control: Control {
                controller: true,
                generation: 7,
            },
            binding: None,
            before: Some(9),
            worktree_discovery_us: None,
        })
        .await?;
        peer.send(&ServerMessage::History {
            before: Some(9),
            entries: [9, 11]
                .map(|sequence| HistoryEntry {
                    sequence,
                    fact: HistoryFact::User("same".into()),
                })
                .into(),
        })
        .await?;
        Ok::<_, anyhow::Error>(peer)
    };
    let (attached, peer) = tokio::try_join!(attach(endpoint, target), serve)?;
    let client = new_client(attached, config, vec![], None, &mut HashMap::new()).await?;
    Ok((Pane::new(client), peer))
}

async fn apply(pane: &mut Pane<'_>, endpoint: &Endpoint) -> anyhow::Result<()> {
    let event = tokio::time::timeout(Duration::from_secs(3), pane.next()).await?;
    assert!(matches!(event, PaneEvent::Message(_)));
    assert!(
        !pane
            .apply(event, endpoint, &mut None, &mut HashMap::new())
            .await?
    );
    Ok(())
}

async fn type_keys(pane: &mut Pane<'_>, text: &str) -> anyhow::Result<()> {
    for ch in text.chars() {
        let code = match ch {
            '\n' => KeyCode::Enter,
            '\x1b' => KeyCode::Esc,
            ch => KeyCode::Char(ch),
        };
        let event = Event::Key(crossterm::event::KeyEvent::new(code, KeyModifiers::NONE));
        pane.client
            .terminal(
                event,
                TerminalSize {
                    width: 100,
                    height: 32,
                },
                &pane.presentation,
                Path::new("."),
                None,
            )
            .await?;
    }
    Ok(())
}

async fn next_action(peer: &mut Connection, expected: u64) -> anyhow::Result<Action> {
    let Some(ClientMessage::Act { id, action, .. }) =
        tokio::time::timeout(Duration::from_secs(3), peer.recv()).await??
    else {
        panic!("expected a mutation")
    };
    assert_eq!(id, expected);
    Ok(action)
}

#[tokio::test]
async fn detached_returns_wait_for_discard_or_entry_without_changing_input() -> anyhow::Result<()> {
    use e_runtime::shared_session::{ObservationReason, ObservationStatus, TaskReturn};
    use e_tui::display::{CardRole, DisplayItem};
    let tmp = tempfile::tempdir()?;
    let endpoint = Endpoint::new(tmp.path().join("state"))?;
    let mut listener = endpoint.listen()?;
    let (mut pane, mut peer) = open(&endpoint, &mut listener).await?;
    let screen = |pane: &mut Pane<'_>| -> anyhow::Result<String> {
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 36))?;
        let frame = terminal.draw(|frame| {
            pane.render(frame, true);
        })?;
        Ok(frame
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect())
    };
    for (sequence, update) in [
        (
            1,
            Update::ChildTask(trace::task("Alpha", "Alpha", Some(20))),
        ),
        (2, Update::ChildTask(trace::task("Beta", "Beta", None))),
        (
            3,
            Update::Agent(
                ObservationStatus::Degraded {
                    reason: ObservationReason::Projection,
                    count: 1,
                }
                .event(),
            ),
        ),
        (
            4,
            Update::Agent(ObservationStatus::Reconnecting { attempt: 3, max: 3 }.event()),
        ),
        (
            5,
            Update::Agent(AgentEvent::Session(
                e_runtime::agent::SessionEvent::ExtensionStatus {
                    key: ObservationStatus::KEY.into(),
                    text: Some("secret-field".into()),
                },
            )),
        ),
        (
            6,
            Update::ChildSettled {
                task: "Beta".into(),
                label: "Beta".into(),
                succeeded: true,
                first_line: None,
                finished_unix_ms: Some(20),
            },
        ),
        (7, Update::Failure("Unconfirmed delivery".into())),
        (8, Update::Agent(RecoveryState::FreshSend.event())),
        (9, Update::Agent(RecoveryState::FreshSend.event())),
    ] {
        peer.send(&ServerMessage::Update { sequence, update })
            .await?;
        apply(&mut pane, &endpoint).await?;
    }
    let text = screen(&mut pane)?;
    assert!(
        text.contains("↩ Alpha") && text.contains("↩ Beta"),
        "{text}"
    );
    assert!(text.contains("3/3") && !text.contains("secret-field"));
    assert!(text.contains("✗ Unconfirmed delivery"), "{text}");
    assert!(!text.contains("✓ Unconfirmed delivery"), "{text}");
    assert!(!text.contains(RecoveryState::KEY), "{text}");
    assert_eq!(text.matches("Send a new message").count(), 1, "{text}");
    assert!(!pane
        .client
        .state
        .lock()
        .unwrap()
        .session
        .has_active_delegated_tasks());
    pane.client.state.lock().unwrap().interaction.queue.push(
        PromptInput::text("queued before failure"),
        PromptDelivery::AfterTurn,
    );
    pane.flush_startup_queue().await?;
    type_keys(&mut pane, "/tasks discard Alpha\n").await?;
    assert!(
        matches!(next_action(&mut peer, 1).await?, Action::DiscardCallback { task } if task == "Alpha")
    );
    peer.send(&ServerMessage::Reply { id: 1, error: None })
        .await?;
    apply(&mut pane, &endpoint).await?;
    type_keys(&mut pane, "Only summarize\nnew draft").await?;
    assert!(
        matches!(next_action(&mut peer, 2).await?, Action::Submit { text, .. } if text == "Only summarize")
    );
    peer.send(&ServerMessage::Reply { id: 2, error: None })
        .await?;
    apply(&mut pane, &endpoint).await?;
    for (sequence, update) in [
        (10, Update::CallbackDiscarded(vec!["Alpha".into()])),
        (
            11,
            Update::Binding(Some(Binding {
                instance: 1,
                epoch: 2,
            })),
        ),
        (12, native_attached()),
        (13, Update::Agent(RecoveryState::Ready.event())),
        (
            14,
            Update::SubmissionEcho {
                submission: 21,
                record: e_runtime::agent::TimelineRecord {
                    sequence: None,
                    time_ms: None,
                    surface: None,
                    source_sequences: vec![],
                    fact: e_runtime::agent::TimelineFact::UserMessage {
                        text: "Only summarize".into(),
                        source_kind: Some("user".into()),
                        content: vec![],
                        source: Default::default(),
                    },
                },
            },
        ),
        (
            15,
            Update::CallbackEntered(vec![TaskReturn {
                redacted_command: false,
                task: "Beta".into(),
                batch: Some("Beta".into()),
                label: "Beta".into(),
                succeeded: true,
                first_line: Some("Result".into()),
                command_log: None,
            }]),
        ),
    ] {
        peer.send(&ServerMessage::Update { sequence, update })
            .await?;
        apply(&mut pane, &endpoint).await?;
    }
    let text = screen(&mut pane)?;
    assert!(!text.contains("Alpha") && !text.contains("3/3"));
    assert!(!text.contains("Send a new message"), "{text}");
    assert_eq!(text.matches("Beta").count(), 1);
    let state = pane.client.state.lock().unwrap();
    assert_eq!(state.interaction.input.buf, "new draft");
    assert!(
        matches!(state.interaction.queue.entries(), [entry] if entry.prompt.plain_text() == Some("queued before failure"))
    );
    let items = state.transcript.nodes();
    assert!(
        matches!(&items[items.len()-2].item, DisplayItem::Card(c) if c.role == CardRole::User && c.copy_source == "Only summarize")
    );
    assert!(
        matches!(&items.last().unwrap().item, DisplayItem::Block(b) if b.copy_source.contains("Beta Result"))
    );
    Ok(())
}

#[tokio::test]
async fn delayed_reply_separates_keystrokes_and_recovers_rejected_input() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let endpoint = Endpoint::new(tmp.path().join("state"))?;
    let mut listener = endpoint.listen()?;
    let (mut pane, mut peer) = open(&endpoint, &mut listener).await?;
    type_keys(&mut pane, "你好\n你好B\n").await?;
    assert!(
        matches!(next_action(&mut peer, 1).await?, Action::Submit { text, .. } if text == "你好")
    );
    assert_eq!(
        pane.client.state.lock().unwrap().interaction.input.buf,
        "你好B"
    );
    peer.send(&ServerMessage::Reply { id: 1, error: None })
        .await?;
    apply(&mut pane, &endpoint).await?;
    assert_eq!(
        pane.client.state.lock().unwrap().interaction.input.history,
        ["你好"]
    );
    type_keys(&mut pane, "!\n").await?;
    assert!(
        matches!(next_action(&mut peer, 2).await?, Action::Submit { text, .. } if text == "你好B!")
    );
    peer.send(&ServerMessage::Reply {
        id: 2,
        error: Some("rejected".into()),
    })
    .await?;
    apply(&mut pane, &endpoint).await?;
    assert_eq!(
        pane.client.state.lock().unwrap().interaction.input.buf,
        "你好B!"
    );
    type_keys(&mut pane, "\nC").await?;
    assert!(
        matches!(next_action(&mut peer, 3).await?, Action::Submit { text, .. } if text == "你好B!")
    );
    peer.send(&ServerMessage::Reply { id: 3, error: None })
        .await?;
    apply(&mut pane, &endpoint).await?;
    let state = pane.client.state.lock().unwrap();
    assert_eq!(state.interaction.input.buf, "C");
    assert_eq!(state.interaction.input.history.last().unwrap(), "你好B!");
    Ok(())
}

#[tokio::test]
async fn cold_start_effort_is_qualified_before_the_first_submission() -> anyhow::Result<()> {
    use e_runtime::agent::{ModelDescriptor, ModelProvider, ModelReasoning, ReasoningEffort};
    use e_tui::model_picker::ModelDiscovery;
    let tmp = tempfile::tempdir()?;
    let endpoint = Endpoint::new(tmp.path().join("state"))?;
    let mut listener = endpoint.listen()?;
    for (backend, fresh, early, supported, expected) in [
        (BackendId::Pi, true, true, true, Some("low")),
        (BackendId::Codex, true, false, true, Some("low")),
        (BackendId::Pi, true, false, false, None),
        (BackendId::Codex, false, false, true, None),
    ] {
        let mut config = Config::default().for_backend(backend.name());
        config.model_default_efforts.set("p", "m", "low");
        let model = ModelSelection {
            provider: "p".into(),
            model: "m".into(),
            reasoning_effort: None,
        };
        let (mut pane, mut peer) = open_route(
            &endpoint,
            &mut listener,
            backend,
            Some(model),
            fresh,
            config,
        )
        .await?;
        if early {
            type_keys(&mut pane, "A\n\x1b").await?;
            assert_eq!(pane.client.state.lock().unwrap().interaction.input.buf, "A");
            type_keys(&mut pane, "\nB").await?;
            pane.client.selection = Some(route_intent(BackendId::Codex, None));
        }
        let catalog = ModelDiscovery::Available {
            note: None,
            providers: vec![ModelProvider {
                id: "p".into(),
                name: "p".into(),
                models: vec![ModelDescriptor {
                    id: "m".into(),
                    name: "m".into(),
                    description: None,
                    context_window: None,
                    reasoning: supported.then(|| ModelReasoning {
                        default_effort: None,
                        efforts: vec![ReasoningEffort {
                            id: "low".into(),
                            name: "Low".into(),
                            description: None,
                        }],
                    }),
                }],
            }],
        };
        pane.apply(
            PaneEvent::Models(Some(models::Update::Models(backend, catalog))),
            &endpoint,
            &mut None,
            &mut HashMap::new(),
        )
        .await?;
        if !early {
            type_keys(&mut pane, "A\n").await?;
        }
        let Action::Submit { route, text, .. } = next_action(&mut peer, 1).await? else {
            panic!("expected a submit")
        };
        assert_eq!(route.backend, backend);
        assert_eq!(
            route.model.unwrap().reasoning_effort.as_deref(),
            expected,
            "{backend:?}"
        );
        assert_eq!(text, "A");
        if early {
            peer.send(&ServerMessage::Reply { id: 1, error: None })
                .await?;
            apply(&mut pane, &endpoint).await?;
            type_keys(&mut pane, "\n").await?;
            assert!(matches!(next_action(&mut peer, 2).await?,
                Action::Submit { route: Route { backend: BackendId::Codex, model: None }, text, .. } if text == "B"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn pane_reconnect_after_gap_preserves_edited_draft_and_sibling_control() -> anyhow::Result<()>
{
    let temp = tempfile::tempdir()?;
    let endpoint = Endpoint::new(temp.path().join("state"))?;
    let mut listener = endpoint.listen()?;
    let (mut pane, mut peer) = open(&endpoint, &mut listener).await?;
    let (mut side, mut sibling) = open(&endpoint, &mut listener).await?;
    let binding = Binding {
        instance: 1,
        epoch: 5,
    };
    peer.send(&ServerMessage::Update {
        sequence: 1,
        update: Update::Binding(Some(binding)),
    })
    .await?;
    apply(&mut pane, &endpoint).await?;
    pane.client
        .prompt(PromptInput::text("submitted"), PromptDelivery::AfterTurn)
        .await?;
    assert!(
        matches!(peer.recv().await?, Some(ClientMessage::Act { id: 1, binding: Some(b), generation: 7, action: Action::Submit { text, .. } }) if b == binding && text == "submitted")
    );
    pane.client
        .state
        .lock()
        .unwrap()
        .interaction
        .input
        .restore_text("newer".into());
    peer.send(&ServerMessage::Reply { id: 1, error: None })
        .await?;
    apply(&mut pane, &endpoint).await?;
    assert_eq!(
        pane.client.state.lock().unwrap().interaction.input.buf,
        "newer"
    );
    type_keys(&mut pane, "\n").await?;
    assert!(matches!(
        next_action(&mut peer, 2).await?,
        Action::Submit { text, .. } if text == "newer"
    ));
    peer.send(&ServerMessage::Update {
        sequence: 3,
        update: Update::Title("gap".into()),
    })
    .await?;
    apply(&mut pane, &endpoint).await?;
    pane.refresh(&endpoint, true);
    assert!(pane.uncertain.is_some());
    sibling
        .send(&ServerMessage::Update {
            sequence: 1,
            update: Update::Control(Control {
                generation: 8,
                controller: false,
            }),
        })
        .await?;
    apply(&mut side, &endpoint).await?;
    assert!(!side.client.control.controller);
    let server = async {
        let mut peer = listener.accept().await?.negotiate().await?;
        let Some(ClientMessage::AttachWithPrompts {
            frontend: e_runtime::prompt::Frontend::Tui,
            target:
                AttachTarget::Existing {
                    conversation,
                    cursor: Some(cursor),
                },
            ..
        }) = peer.recv().await?
        else {
            panic!("expected a terminal resume")
        };
        peer.send(&e_runtime::prompt::Settings::default()).await?;
        assert!(peer
            .recv::<Vec<e_runtime::prompt::Section>>()
            .await?
            .unwrap()
            .is_empty());
        assert_eq!(
            (cursor.stream.as_str(), cursor.sequence, cursor.before),
            ("S", 1, Some(9))
        );
        peer.send(&ServerMessage::Attached {
            conversation,
            backend: BackendId::Pi,
            route: None,
            cwd: endpoint.state_dir().into(),
            title: "test".into(),
            seed_draft: None,
            stream: "S".into(),
            mode: AttachMode::Resume,
            worktree_count: 0,
            permissions: Default::default(),
            sequence: 1,
            replay_through: 1,
            control: Control {
                controller: true,
                generation: 9,
            },
            binding: None,
            before: Some(9),
            worktree_discovery_us: None,
        })
        .await?;
        Ok::<_, anyhow::Error>(peer)
    };
    let (event, peer) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(pane.next(), server)
    })
    .await?;
    let mut resumed = peer?;
    pane.apply(event, &endpoint, &mut None, &mut HashMap::new())
        .await?;
    assert_eq!(
        pane.client.state.lock().unwrap().interaction.input.buf,
        "newer"
    );
    pane.client.request(Some(Action::Interrupt), None).await?;
    assert!(
        matches!(resumed.recv().await?, Some(ClientMessage::Act { generation: 9, binding: Some(b), id: 1, action: Action::Interrupt }) if b == binding)
    );
    Ok(())
}
