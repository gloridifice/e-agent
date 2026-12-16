use super::*;
use e_runtime::{
    local_ipc::{Connection, Listener},
    shared_session::{AttachMode, ClientMessage},
};

mod trace {
    include!("../../../tests/support/session_v1.rs");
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
        Ok::<_, anyhow::Error>(())
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(server, client)
    })
    .await??;
    Ok(())
}

async fn open<'a>(
    endpoint: &'a Endpoint,
    listener: &mut Listener,
) -> anyhow::Result<(Pane<'a>, Connection)> {
    let conversation = ConversationId::random()?.as_str().to_owned();
    let target = AttachTarget::Existing {
        conversation: conversation.clone(),
        cursor: None,
    };
    let serve = async {
        let mut peer = listener.accept().await?.negotiate().await?;
        assert!(
            matches!(peer.recv().await?, Some(ClientMessage::Attach { target: AttachTarget::Existing { conversation: id, cursor: None } }) if id == conversation)
        );
        peer.send(&ServerMessage::Attached {
            conversation,
            backend: BackendId::Pi,
            route: None,
            cwd: endpoint.state_dir().into(),
            title: "test".into(),
            seed_draft: None,
            stream: "S".into(),
            mode: AttachMode::Initial,
            worktree_count: 0,
            sequence: 0,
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
    let client = new_client(
        attached,
        Config::default(),
        vec![],
        None,
        &mut HashMap::new(),
    )
    .await?;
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
    pane.client
        .prompt(PromptInput::text("unknown"), PromptDelivery::Asap)
        .await?;
    assert!(matches!(
        peer.recv().await?,
        Some(ClientMessage::Act { id: 2, .. })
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
        let Some(ClientMessage::Attach {
            target:
                AttachTarget::Existing {
                    conversation,
                    cursor: Some(cursor),
                },
        }) = peer.recv().await?
        else {
            panic!("expected a terminal resume")
        };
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
            sequence: 1,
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
