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
    shared_session::{Action, AttachTarget, ClientMessage, ServerMessage},
    BackendId,
};
use std::time::Duration;
use tokio::time::timeout;

#[cfg(target_os = "macos")]
mod native;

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
    timeout(Duration::from_secs(30), session(Adapter::Direct, false)).await?
}

#[cfg(feature = "lan")]
#[tokio::test]
async fn proxy_session_through_a_visiting_service() -> Result<()> {
    timeout(Duration::from_secs(30), session(Adapter::Proxy, false)).await?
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

#[cfg(all(target_os = "macos", feature = "direct"))]
#[tokio::test]
#[ignore = "expires a live queue write across the real continuation window"]
async fn direct_expired_queue_write() -> Result<()> {
    timeout(Duration::from_secs(75), session(Adapter::Direct, true)).await?
}

#[cfg(all(target_os = "macos", feature = "lan"))]
#[tokio::test]
#[ignore = "expires a live queue write across the real continuation window"]
async fn proxy_expired_queue_write() -> Result<()> {
    timeout(Duration::from_secs(75), session(Adapter::Proxy, true)).await?
}

async fn session(adapter: Adapter, expire: bool) -> Result<()> {
    #[cfg(target_os = "macos")]
    if native::run_isolated()? {
        return Ok(());
    }
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    std::fs::create_dir(&project)?;
    let endpoint = Endpoint::new(root.path().join("host"))?;
    #[cfg(target_os = "macos")]
    let saved = native::seed_host(&endpoint, &project).await?;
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
    let address = started.listening.unwrap();
    #[cfg(target_os = "macos")]
    let gate = super::recovery::ReplyGate::open(address).await?;
    #[cfg(target_os = "macos")]
    let address = gate.address;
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
            address,
            secret,
            remember: !expire,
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
    let (mut monitor, mut activity) = crate::activity::Monitor::new();
    monitor.remote([workspace.clone()]);
    timeout(
        Duration::from_secs(6),
        activity.wait_for(|view| view.ready(Some(&key))),
    )
    .await
    .context("initial activity snapshot")??;
    let page = workspace.conversations(None).await?;
    #[cfg(target_os = "macos")]
    {
        let cursor = page.next.context("missing catalog continuation")?;
        let tail = workspace.conversations(Some(cursor)).await?;
        assert!(tail.next.is_none() && tail.conversations.len() == 1);
        let rows = page.conversations.into_iter().chain(tail.conversations);
        assert_eq!(
            rows.map(|c| c.id).collect::<std::collections::HashSet<_>>(),
            saved
        );
    }
    #[cfg(not(target_os = "macos"))]
    assert!(page.conversations.is_empty());
    #[cfg(not(target_os = "macos"))]
    let route = e_runtime::shared_session::Route {
        backend: BackendId::Pi,
        model: None,
    };
    #[cfg(target_os = "macos")]
    let route = workspace
        .models()
        .await?
        .choices
        .into_iter()
        .map(|choice| choice.route)
        .find(|route| {
            route.backend == BackendId::Pi
                && route
                    .model
                    .as_ref()
                    .is_some_and(|model| model.provider == "fixture" && model.model == "sample")
        })
        .context("missing host Pi route")?;
    let (creator, initial) = workspace.attach(None, route.clone()).await?;
    assert!(initial.control.controller);
    assert!(activity
        .borrow()
        .get(Some(&key), &initial.conversation)
        .is_none());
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
        .attach(Some(initial.conversation.clone()), route.clone())
        .await?;
    assert!(!snapshot.control.controller);
    assert_eq!(initial.conversation, snapshot.conversation);
    assert!(matches!(
        observer.request(Intent::Act(Action::StopAll)).await,
        Err(SendError::Unsent(_))
    ));
    take_control(&mut observer).await?;
    drop(creator);
    #[cfg(target_os = "macos")]
    let (workspace, observer) = {
        native::start_turn(&workspace, &mut observer, route.clone()).await?;
        native::recover(
            &mut visitors,
            &gate,
            workspace,
            observer,
            &mut local,
            route.clone(),
            expire.then_some(&mut manager),
        )
        .await?
    };
    drop(local);
    if expire {
        visitors.shutdown().await;
        if let Some(service) = service {
            service.close().await;
        }
        drop(manager);
        host.close().await;
        return Ok(());
    }
    workspace
        .stage_files(
            &observer,
            Intent::Act(Action::Submit {
                text: "not submitted".into(),
                route,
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
    assert!(!activity.borrow().ready(Some(&key)));
    for _ in 0..2 {
        assert!(matches!(visitors.next().await, Event::Changed));
    }
    let replacement = visitors.workspace(&key).unwrap().borrow().clone().unwrap();
    assert!(replacement.live());
    monitor.remote([replacement.clone()]);
    timeout(
        Duration::from_secs(6),
        activity.wait_for(|view| view.ready(Some(&key))),
    )
    .await
    .context("remounted activity snapshot")??;
    assert!(replacement.resume(&checkpoint).await.is_err());
    assert!(workspace.conversations(None).await.is_err());
    monitor.remote([]);
    visitors.shutdown().await;
    // The visiting service must forward Disconnect before its handlers are aborted.
    wait(&mut manager, |s| {
        s.incoming.is_empty() && !s.trusted.is_empty()
    })
    .await?;
    if let Some(service) = service {
        service.close().await;
    }
    let (mut visitors, service) = adapter.open(&guest).await?;
    assert!(matches!(visitors.next().await, Event::Changed));
    assert!(matches!(visitors.next().await, Event::Changed));
    let returned = visitors.workspace(&key).unwrap().borrow().clone().unwrap();
    monitor.remote([returned.clone()]);
    timeout(
        Duration::from_secs(6),
        activity.wait_for(|view| view.ready(Some(&key))),
    )
    .await
    .context("reconnected activity snapshot")??;
    let status = wait(&mut manager, |s| !s.incoming.is_empty()).await?;
    manager
        .send(&HostCommand::Revoke {
            fingerprint: status.incoming[0].fingerprint.clone(),
        })
        .await?;
    assert!(matches!(visitors.next().await, Event::Changed));
    assert!(!returned.live());
    assert!(!activity.borrow().ready(Some(&key)));
    monitor.remote([]);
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
