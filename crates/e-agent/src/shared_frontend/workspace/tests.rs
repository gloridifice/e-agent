use super::*;
use e_runtime::{
    local_ipc::{Connection, Listener},
    shared_session::{AttachMode, ClientMessage},
};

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
