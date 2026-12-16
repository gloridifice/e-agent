use super::*;
use crate::{
    prompt_queue::PromptDelivery,
    shared_session::{Action, Route},
};

async fn session() -> io::Result<(SessionClient, Connection)> {
    let (client, _, peer) = open(
        None,
        vec![header(AttachMode::Initial), history(Some(9), &[9])],
    )
    .await?;
    Ok((client, peer))
}

fn submit() -> Intent {
    Intent::Act(Action::Submit {
        text: "synthetic".into(),
        route: Route {
            backend: BackendId::Pi,
            model: None,
        },
        delivery: PromptDelivery::AfterTurn,
    })
}

async fn deliver(
    client: &mut SessionClient,
    peer: &mut Connection,
    message: ServerMessage,
) -> io::Result<Option<RequestKey>> {
    peer.send(&message).await?;
    let delivery = client.next().await?;
    client.commit(delivery.token)?;
    Ok(delivery.request)
}

#[tokio::test]
async fn takeover_precedes_its_reply_and_recovery_cannot_cross_owners() -> io::Result<()> {
    let (mut client, mut peer) = session().await?;
    let takeover = client.request(Intent::TakeControl).await.unwrap();
    assert!(matches!(
        peer.recv().await?,
        Some(ClientMessage::TakeControl {
            generation: 7,
            id: 1
        })
    ));
    client.older().await?;
    assert!(matches!(
        peer.recv().await?,
        Some(ClientMessage::Older { before: 9 })
    ));
    let transfer = |sequence, controller| ServerMessage::Update {
        sequence,
        update: Update::Control(Control {
            generation: sequence + 7,
            controller,
        }),
    };
    deliver(&mut client, &mut peer, transfer(1, true)).await?;
    assert_eq!(
        deliver(
            &mut client,
            &mut peer,
            ServerMessage::Reply { id: 1, error: None }
        )
        .await?,
        Some(takeover)
    );
    deliver(&mut client, &mut peer, history(Some(6), &[])).await?;
    let cursor = client.cursor().unwrap();
    assert_eq!((cursor.sequence, cursor.before), (1, Some(6)));
    let submitted = client.request(submit()).await.unwrap();
    assert!(matches!(
        peer.recv().await?,
        Some(ClientMessage::Act {
            generation: 8,
            id: 2,
            action: Action::Submit { .. },
            ..
        })
    ));
    assert_eq!(
        deliver(
            &mut client,
            &mut peer,
            ServerMessage::RecoveryRequired { id: 2 }
        )
        .await?,
        Some(submitted.clone())
    );
    deliver(&mut client, &mut peer, transfer(2, false)).await?;
    deliver(&mut client, &mut peer, transfer(3, true)).await?;
    assert!(matches!(
        client
            .request(Intent::Confirm {
                original: submitted,
                proceed: true
            })
            .await,
        Err(SendError::Unsent(_))
    ));
    client.detach().await?;
    assert!(matches!(peer.recv().await?, Some(ClientMessage::Detach)));
    Ok(())
}

#[tokio::test]
async fn workspace_trust_intent_requires_the_current_private_review() -> io::Result<()> {
    use crate::shared_session::{WorkspaceTrustKey, WorkspaceTrustReview};

    let (mut client, mut peer) = session().await?;
    let key = |epoch| WorkspaceTrustKey {
        candidate: Binding { instance: 1, epoch },
        submission: epoch,
    };
    let decide = |key| Intent::Act(Action::DecideWorkspaceTrust { key, trust: true });
    let review = |key, generation| ServerMessage::WorkspaceTrustRequired {
        review: WorkspaceTrustReview {
            key,
            generation,
            source: None,
            workspace: std::env::temp_dir()
                .join("workspace")
                .to_string_lossy()
                .into_owned(),
        },
    };
    assert!(matches!(
        client.request(decide(key(1))).await,
        Err(SendError::Unsent(_))
    ));
    deliver(&mut client, &mut peer, review(key(1), 7)).await?;
    deliver(
        &mut client,
        &mut peer,
        ServerMessage::WorkspaceTrustWithdrawn { key: key(1) },
    )
    .await?;
    assert!(matches!(
        client.request(decide(key(1))).await,
        Err(SendError::Unsent(_))
    ));
    deliver(&mut client, &mut peer, review(key(2), 7)).await?;
    deliver(
        &mut client,
        &mut peer,
        ServerMessage::Update {
            sequence: 1,
            update: Update::Control(Control {
                generation: 8,
                controller: true,
            }),
        },
    )
    .await?;
    assert!(matches!(
        client.request(decide(key(2))).await,
        Err(SendError::Unsent(_))
    ));
    deliver(&mut client, &mut peer, review(key(3), 8)).await?;
    let response = client.request(decide(key(3))).await.unwrap();
    assert!(
        matches!(peer.recv().await?, Some(ClientMessage::Act { generation: 8, action: Action::DecideWorkspaceTrust { key: received, trust: true }, .. }) if received == key(3))
    );
    deliver(
        &mut client,
        &mut peer,
        ServerMessage::Reply {
            id: response.id(),
            error: None,
        },
    )
    .await?;
    assert!(matches!(
        client.request(decide(key(3))).await,
        Err(SendError::Unsent(_))
    ));
    Ok(())
}

#[tokio::test]
async fn reused_wire_id_cannot_confirm_or_release_a_new_owners_request() -> io::Result<()> {
    let (mut first, mut old) = session().await?;
    let original = first.request(submit()).await.unwrap();
    assert!(matches!(
        old.recv().await?,
        Some(ClientMessage::Act { id: 1, .. })
    ));
    drop(old);
    assert!(first.next().await.is_err());
    let (mut client, mut peer) = session().await?;
    let current = client.request(submit()).await.unwrap();
    assert_eq!(current.id(), original.id());
    assert_ne!(current, original);
    assert!(matches!(
        peer.recv().await?,
        Some(ClientMessage::Act { id: 1, .. })
    ));
    deliver(
        &mut client,
        &mut peer,
        ServerMessage::RecoveryRequired { id: 1 },
    )
    .await?;
    assert!(matches!(
        client
            .request(Intent::Confirm {
                original: original.clone(),
                proceed: true
            })
            .await,
        Err(SendError::Unsent(_))
    ));
    let confirm = client
        .request(Intent::Confirm {
            original: current,
            proceed: true,
        })
        .await
        .unwrap();
    assert!(matches!(
        peer.recv().await?,
        Some(ClientMessage::Act {
            id: 2,
            action: Action::ConfirmRecovery {
                request: 1,
                proceed: true
            },
            ..
        })
    ));
    assert_eq!(
        deliver(
            &mut client,
            &mut peer,
            ServerMessage::Reply { id: 2, error: None }
        )
        .await?,
        Some(confirm)
    );
    let hold = client
        .request(Intent::Act(Action::AcquireLocalShell))
        .await
        .unwrap();
    assert!(matches!(
        peer.recv().await?,
        Some(ClientMessage::Act { id: 3, .. })
    ));
    deliver(
        &mut client,
        &mut peer,
        ServerMessage::Reply { id: 3, error: None },
    )
    .await?;
    assert!(client.release_shell(&original).await.is_err());
    client.release_shell(&hold).await?;
    assert!(matches!(
        peer.recv().await?,
        Some(ClientMessage::ReleaseLocalShell {
            generation: 7,
            hold: 3
        })
    ));
    assert!(client.release_shell(&hold).await.is_err());
    Ok(())
}

#[tokio::test]
async fn stale_refinement_and_unexpected_reply_class_are_not_delivered() -> io::Result<()> {
    let (mut client, mut peer) = session().await?;
    client
        .request(Intent::Act(Action::Refine {
            request: 80,
            text: "draft".into(),
        }))
        .await
        .unwrap();
    deliver(
        &mut client,
        &mut peer,
        ServerMessage::Reply { id: 1, error: None },
    )
    .await?;
    deliver(
        &mut client,
        &mut peer,
        ServerMessage::Update {
            sequence: 1,
            update: Update::Binding(Some(Binding {
                instance: 1,
                epoch: 5,
            })),
        },
    )
    .await?;
    peer.send(&ServerMessage::Refined {
        request: 80,
        text: Some("retired".into()),
    })
    .await?;
    assert!(client.next().await.is_err());
    let (mut client, mut peer) = session().await?;
    client.request(submit()).await.unwrap();
    peer.send(&ServerMessage::BranchChoices {
        id: 1,
        choices: vec![],
    })
    .await?;
    assert!(client.next().await.is_err());
    Ok(())
}

#[tokio::test]
async fn serialization_is_unsent_but_io_failure_retires_the_connection() -> io::Result<()> {
    let (mut client, mut peer) = session().await?;
    let too_large = Intent::Act(Action::Rename {
        title: Some("x".repeat(crate::local_ipc::MAX_FRAME_BYTES)),
    });
    assert!(matches!(
        client.request(too_large).await,
        Err(SendError::Unsent(_))
    ));
    client.request(submit()).await.unwrap();
    assert!(matches!(
        peer.recv().await?,
        Some(ClientMessage::Act {
            id: 1,
            action: Action::Submit { .. },
            ..
        })
    ));
    deliver(
        &mut client,
        &mut peer,
        ServerMessage::Reply { id: 1, error: None },
    )
    .await?;
    drop(peer);
    assert!(matches!(
        client.request(submit()).await,
        Err(SendError::Unknown(_, _))
    ));
    assert!(matches!(
        client.request(submit()).await,
        Err(SendError::Unsent(_))
    ));
    Ok(())
}
