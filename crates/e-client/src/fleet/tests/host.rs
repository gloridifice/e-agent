use super::{visitor_service, Adapter};
use crate::{
    devices::{Pairing, VisitorCommand},
    directory::WorkspaceKey,
    fleet::Event,
};
use anyhow::{bail, Context, Result};
use e_runtime::{
    local_ipc::{Connection, Endpoint},
    prompt_queue::PromptDelivery,
    remote::{HostCommand, HostEvent, HostStatus},
    remote_resources::{Occurrence, ResourceKind, UploadKind, UploadSource},
    session_client::{self, Advertisement, Intent, SendError},
    shared_session::{Action, AttachTarget, ClientMessage, Route, ServerMessage},
    BackendId,
};
use std::time::Duration;
use tokio::time::timeout;

async fn wait(manager: &mut Connection, ready: impl Fn(&HostStatus) -> bool) -> Result<HostStatus> {
    loop {
        match manager.recv().await? {
            Some(HostEvent::Status { state }) if ready(&state) => return Ok(state),
            Some(HostEvent::Status { .. }) => (),
            _ => bail!("management unavailable"),
        }
    }
}

#[cfg(feature = "direct")]
#[tokio::test]
async fn direct_session_without_a_local_service() -> Result<()> {
    timeout(Duration::from_secs(30), session(Adapter::Direct)).await?
}

#[cfg(feature = "lan")]
#[tokio::test]
async fn proxy_session_through_a_visiting_service() -> Result<()> {
    timeout(Duration::from_secs(30), session(Adapter::Proxy)).await?
}

async fn take_control(client: &mut session_client::SessionClient) -> Result<()> {
    let takeover = client.request(Intent::TakeControl).await.unwrap();
    loop {
        let delivery = client.next().await?;
        client.commit(delivery.token)?;
        if delivery.request.as_ref() == Some(&takeover) {
            assert!(matches!(
                delivery.message,
                ServerMessage::Reply { error: None, .. }
            ));
            return Ok(());
        }
    }
}

async fn session(adapter: Adapter) -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    std::fs::create_dir(&project)?;
    let endpoint = Endpoint::new(root.path().join("host"))?;
    let host = visitor_service::start(endpoint.state_dir()).await?;
    let mut manager = endpoint.connect().await?;
    manager.send(&ClientMessage::ManageHost).await?;
    manager
        .send(&HostCommand::Register {
            paths: vec![project.canonicalize()?],
        })
        .await?;
    manager
        .send(&HostCommand::Start {
            name: "Host".into(),
            address: "127.0.0.1:0".parse()?,
        })
        .await?;
    let started = wait(&mut manager, |s| {
        s.listening.is_some() && !s.projects.is_empty()
    })
    .await?;
    let guest = root.path().join("guest");
    let (mut visitors, service) = adapter.open(&guest).await?;
    for request in [1, 2] {
        manager
            .send(&HostCommand::Issue {
                request,
                password: None,
            })
            .await?;
        let secret = loop {
            match manager.recv().await? {
                Some(HostEvent::Issued {
                    code: Some(code), ..
                }) => break code,
                Some(HostEvent::Status { .. }) => (),
                _ => bail!("missing invitation"),
            }
        };
        visitors.command(VisitorCommand::Pair {
            request,
            address: started.listening.unwrap(),
            secret,
            remember: true,
        })?;
        let pending = wait(&mut manager, |s| !s.pending.is_empty()).await?;
        assert!(visitors.view().outgoing.is_empty());
        if request == 1 {
            visitors.command(VisitorCommand::CancelPair { request })?;
            wait(&mut manager, |s| s.pending.is_empty()).await?;
            assert!(visitors.view().pairing.is_none());
        } else {
            manager
                .send(&HostCommand::Decide {
                    request: pending.pending[0].request,
                    allow: true,
                })
                .await?;
        }
    }
    assert!(matches!(visitors.next().await, Event::Changed));
    assert!(matches!(
        visitors.view().pairing,
        Some((2, Pairing::Complete))
    ));
    let key = WorkspaceKey {
        server: started.identity.unwrap().fingerprint.parse().unwrap(),
        workspace: started.projects[0].0.id.0.clone(),
    };
    visitors.command(VisitorCommand::Attach(key.clone()))?;
    assert!(visitors.workspace(&key).is_none());
    assert!(matches!(visitors.next().await, Event::Changed));
    let mounted = visitors.workspace(&key).context("mount missing")?;
    let workspace = mounted.borrow().clone().unwrap();
    assert!(workspace
        .conversations(None)
        .await?
        .conversations
        .is_empty());
    let route = || Route {
        backend: BackendId::Pi,
        model: None,
    };
    let (creator, initial) = workspace.attach(None, route()).await?;
    assert!(initial.control.controller);
    assert!(workspace
        .resource(&creator, Occurrence::History(1), ResourceKind::Preview)
        .await
        .is_err());
    // A second subscription on the same link would recover the creator's control.
    let (mut local, _) = session_client::attach(
        endpoint.connect().await?,
        AttachTarget::Existing {
            conversation: initial.conversation.clone(),
            cursor: None,
        },
        Advertisement::Standard,
    )
    .await?;
    take_control(&mut local).await?;
    let (mut observer, snapshot) = workspace
        .attach(Some(initial.conversation.clone()), route())
        .await?;
    assert!(!snapshot.control.controller);
    assert_eq!(initial.conversation, snapshot.conversation);
    assert!(matches!(
        observer.request(Intent::Act(Action::StopAll)).await,
        Err(SendError::Unsent(_))
    ));
    take_control(&mut observer).await?;
    drop(local);
    workspace
        .stage_files(
            &observer,
            Intent::Act(Action::Submit {
                text: "not submitted".into(),
                route: route(),
                delivery: PromptDelivery::AfterTurn,
            }),
            vec![(
                1,
                UploadKind::Text,
                UploadSource::Bytes(b"sample".as_slice().into()),
            )],
        )
        .await?;
    let checkpoint = workspace.checkpoint(observer.resume_point());
    visitors.command(VisitorCommand::Remove(key.clone()))?;
    visitors.command(VisitorCommand::Attach(key.clone()))?;
    assert!(!workspace.live());
    for _ in 0..2 {
        assert!(matches!(visitors.next().await, Event::Changed));
    }
    let replacement = visitors.workspace(&key).unwrap().borrow().clone().unwrap();
    assert!(replacement.live());
    assert!(replacement.resume(&checkpoint).await.is_err());
    assert!(workspace.conversations(None).await.is_err());
    visitors.shutdown().await;
    if let Some(service) = service {
        service.close().await;
    }
    wait(&mut manager, |s| {
        s.incoming.is_empty() && !s.trusted.is_empty()
    })
    .await?;
    let (mut visitors, service) = adapter.open(&guest).await?;
    assert!(matches!(visitors.next().await, Event::Changed));
    assert!(matches!(visitors.next().await, Event::Changed));
    let returned = visitors.workspace(&key).unwrap().borrow().clone().unwrap();
    let status = wait(&mut manager, |s| !s.incoming.is_empty()).await?;
    manager
        .send(&HostCommand::Revoke {
            fingerprint: status.incoming[0].fingerprint.clone(),
        })
        .await?;
    assert!(matches!(visitors.next().await, Event::Changed));
    assert!(!returned.live());
    visitors.command(VisitorCommand::Retry(key.server))?;
    assert!(matches!(visitors.next().await, Event::Failed));
    visitors.shutdown().await;
    if let Some(service) = service {
        service.close().await;
    }
    drop(manager);
    host.close().await;
    Ok(())
}
