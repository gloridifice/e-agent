use super::{accept, rpc, visitor_service, Adapter};
use crate::{
    devices::{Pairing, VisitorCommand},
    directory::{ServerId, WorkspaceKey},
    fleet::{Event, Visitors},
    visitor::RemoteWorkspace,
};
use anyhow::{bail, Context, Result};
use e_runtime::{
    lan::{
        admission::Gate,
        quinn::Connection,
        streams::{incoming, Incoming, Reply, Request, Transfer, TransferRequest},
        Identity,
    },
    local_ipc,
    prompt_queue::PromptDelivery,
    remote::{HostCommand, HostEvent, HostStatus, Peer},
    remote_resources::{Occurrence, Resource, ResourceKey, ResourceKind},
    session_client::{self, remote::Open, Advertisement, Intent, SessionClient},
    shared_session::{
        Action, AttachMode, AttachTarget, ClientMessage, Control, Route, ServerMessage, Update,
    },
    BackendId,
};
use std::{net::SocketAddrV4, path::Path, time::Duration};
use tokio::time::{sleep, timeout};

#[path = "../../../../e-agent/tests/support/reply_gate.rs"]
mod reply_gate;
pub(super) use reply_gate::ReplyGate;

#[cfg(feature = "direct")]
#[tokio::test]
async fn direct_rejects_changed_host_identity() -> Result<()> {
    timeout(Duration::from_secs(20), changed_host(Adapter::Direct)).await?
}

#[cfg(feature = "lan")]
#[tokio::test]
async fn proxy_rejects_changed_host_identity() -> Result<()> {
    timeout(Duration::from_secs(20), changed_host(Adapter::Proxy)).await?
}

async fn status(
    manager: &mut local_ipc::Connection,
    ready: impl Fn(&HostStatus) -> bool,
) -> Result<HostStatus> {
    loop {
        match manager.recv().await?.context("manager closed")? {
            HostEvent::Status { state } if ready(&state) => return Ok(state),
            HostEvent::Failed => bail!("host management command failed"),
            _ => (),
        }
    }
}

async fn sharing(
    root: &Path,
    address: SocketAddrV4,
) -> Result<(
    visitor_service::VisitorService,
    local_ipc::Connection,
    HostStatus,
)> {
    let host = visitor_service::start(root).await?;
    let mut manager = local_ipc::Endpoint::new(root)?.connect().await?;
    manager.send(&ClientMessage::ManageHost).await?;
    manager
        .send(&HostCommand::Start {
            name: "Same name".into(),
            address,
        })
        .await?;
    let listening = status(&mut manager, |s| s.listening.is_some()).await?;
    Ok((host, manager, listening))
}

pub(super) async fn pair_with_host(
    visitor: &mut Visitors,
    manager: &mut local_ipc::Connection,
    address: SocketAddrV4,
    request: u64,
    remember: bool,
) -> Result<()> {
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
    visitor.command(VisitorCommand::Pair {
        request,
        address,
        secret,
        remember,
    })?;
    let consent = status(manager, |s| !s.pending.is_empty()).await?;
    manager
        .send(&HostCommand::Decide {
            request: consent.pending[0].request,
            allow: true,
        })
        .await?;
    assert!(matches!(visitor.next().await, Event::Changed));
    assert!(matches!(visitor.view().pairing, Some((id, Pairing::Complete)) if id == request));
    Ok(())
}

async fn changed_host(adapter: Adapter) -> Result<()> {
    let root = tempfile::tempdir()?;
    let guest = root.path().join("guest");
    let (mut visitor, service) = adapter.open(&guest).await?;
    let (host, mut manager, initial) = sharing(&root.path().join("host"), "127.0.0.1:0".parse()?)
        .await
        .context("start original host")?;
    let address = initial.listening.context("no listener")?;
    let pin: ServerId = initial.identity.unwrap().fingerprint.parse().unwrap();
    pair_with_host(&mut visitor, &mut manager, address, 1, true).await?;
    visitor.command(VisitorCommand::Disconnect(pin.clone()))?;
    status(&mut manager, |s| s.incoming.is_empty()).await?;
    manager.send(&HostCommand::Stop).await?;
    status(&mut manager, |s| s.listening.is_none()).await?;
    drop(manager);
    host.close().await;
    while let Err(error) = std::net::UdpSocket::bind(address) {
        if error.kind() != std::io::ErrorKind::AddrInUse {
            return Err(error.into());
        }
        sleep(Duration::from_millis(20)).await;
    }
    let (other, mut manager, changed) = sharing(&root.path().join("other"), address)
        .await
        .context("start replacement host")?;
    let other_pin: ServerId = changed.identity.unwrap().fingerprint.parse().unwrap();
    assert_eq!(changed.listening, Some(address));
    assert_ne!(pin, other_pin);
    // Remember the new host too: rejection must not depend on its lack of visitor trust.
    pair_with_host(&mut visitor, &mut manager, address, 2, true).await?;
    visitor.command(VisitorCommand::Disconnect(other_pin.clone()))?;
    status(&mut manager, |s| s.incoming.is_empty()).await?;
    visitor.command(VisitorCommand::Retry(pin.clone()))?;
    assert!(matches!(visitor.next().await, Event::Failed));
    assert!(visitor.view().outgoing.iter().all(|d| !d.connected));
    // The very same visitor can still reach the listener when it explicitly selects its pin.
    visitor.command(VisitorCommand::Retry(other_pin.clone()))?;
    assert!(matches!(visitor.next().await, Event::Changed));
    assert!(visitor
        .view()
        .outgoing
        .iter()
        .any(|d| d.server == other_pin && d.connected));
    visitor.shutdown().await;
    let saved = crate::directory::Directory::load(&guest)?;
    assert_eq!(saved.bookmarks().devices().len(), 2);
    assert!(saved
        .bookmarks()
        .devices()
        .iter()
        .any(|d| d.server == pin && d.address == address));
    if let Some(service) = service {
        service.close().await;
    }
    drop(manager);
    other.close().await;
    Ok(())
}

#[cfg(feature = "direct")]
#[tokio::test]
#[ignore = "uses the real 30-second continuation window"]
async fn direct_expired_continuation_requires_fresh_admission() -> Result<()> {
    timeout(
        Duration::from_secs(65),
        expired_continuation(Adapter::Direct),
    )
    .await?
}

#[cfg(feature = "lan")]
#[tokio::test]
#[ignore = "uses the real 30-second continuation window"]
async fn proxy_expired_continuation_requires_fresh_admission() -> Result<()> {
    timeout(
        Duration::from_secs(65),
        expired_continuation(Adapter::Proxy),
    )
    .await?
}

async fn expired_continuation(adapter: Adapter) -> Result<()> {
    use e_server::storage::{
        Binding, BindingId, ConversationId, Record, RecordContent, RecordId, RunId, Store,
    };

    const HISTORY: &str = "History from before transport loss";
    let root = tempfile::tempdir()?;
    let state = root.path().join("host");
    let project = root.path().join("project");
    std::fs::create_dir(&project)?;
    let id = ConversationId::random()?;
    let store = Store::open(Some(state.clone())).await?;
    let lease = store
        .create(
            id.clone(),
            project.canonicalize()?,
            "Saved for recovery".into(),
        )
        .await?;
    let binding = BindingId::random()?;
    lease
        .add_binding(Binding {
            id: binding.clone(),
            agent_instance: "pi".into(),
            compatibility: "fixture".into(),
            native: None,
        })
        .await?;
    lease
        .activate(None, binding.clone(), RecordId::random()?)
        .await?;
    lease
        .append(Record {
            id: RecordId::random()?,
            binding,
            run: Some(RunId::random()?),
            native_item: None,
            attachments: vec![],
            content: RecordContent::User {
                text: HISTORY.into(),
            },
        })
        .await?;
    drop(lease);
    let (host, mut manager, start) = sharing(&state, "127.0.0.1:0".parse()?).await?;
    let host_address = start.listening.context("host did not start")?;
    let registered = if start.projects.is_empty() {
        manager
            .send(&HostCommand::Register {
                paths: vec![project.canonicalize()?],
            })
            .await?;
        status(&mut manager, |s| !s.projects.is_empty()).await?
    } else {
        start
    };
    let endpoint = local_ipc::Endpoint::new(&state)?;
    let key = WorkspaceKey {
        server: registered.identity.unwrap().fingerprint.parse().unwrap(),
        workspace: registered.projects[0].0.id.0.clone(),
    };
    let gate = ReplyGate::open(host_address).await?;
    let address = gate.address;
    let (mut visitor, service) = adapter.open(&root.path().join("guest")).await?;
    pair_with_host(&mut visitor, &mut manager, address, 1, false).await?;
    visitor.command(VisitorCommand::Attach(key.clone()))?;
    let workspace = mounted(&mut visitor, &key).await?;
    let conversation = id.as_str().to_owned();
    let (mut local, observed) = session_client::attach(
        endpoint.connect().await?,
        AttachTarget::Existing {
            conversation: conversation.clone(),
            cursor: None,
        },
        Advertisement::Standard,
    )
    .await?;
    assert!(observed.control.controller);
    let (mut client, initial) = workspace
        .attach(Some(conversation.clone()), route())
        .await
        .context("open saved history")?;
    assert!(!initial.control.controller);
    let takeover = client.request(Intent::TakeControl).await.unwrap();
    loop {
        let delivery = client.next().await?;
        client.commit(delivery.token)?;
        if delivery.request.as_ref() == Some(&takeover) {
            assert!(matches!(
                delivery.message,
                ServerMessage::Reply { error: None, .. }
            ));
            break;
        }
    }
    let mut point = client.resume_point();
    point.require_snapshot();
    let saved = workspace.checkpoint(point);
    gate.block(true);
    // Poll both owners and keep the local reader alive through loss and expiry.
    tokio::try_join!(
        async {
            while let Ok(delivery) = client.next().await {
                client.commit(delivery.token)?;
            }
            Ok::<_, anyhow::Error>(())
        },
        async {
            loop {
                let event = local.next().await?;
                local.commit(event.token)?;
                if matches!(
                    event.message,
                    ServerMessage::Update {
                        update: Update::Control(Control {
                            controller: true,
                            ..
                        }),
                        ..
                    }
                ) {
                    return Ok::<_, anyhow::Error>(());
                }
            }
        },
        async {
            assert!(matches!(visitor.next().await, Event::Changed));
            assert!(visitor.view().outgoing[0].reconnecting && !workspace.live());
            loop {
                match visitor.next().await {
                    Event::Changed => assert!(visitor.view().outgoing.iter().all(|d| !d.connected)),
                    Event::Failed => break,
                    _ => bail!("unexpected recovery event"),
                }
            }
            Ok::<_, anyhow::Error>(())
        },
    )?;
    timeout(
        Duration::from_secs(3),
        status(&mut manager, |s| s.incoming.is_empty()),
    )
    .await
    .context("host did not retire expired link")??;
    assert!(visitor
        .command(VisitorCommand::Retry(key.server.clone()))
        .is_err());
    gate.block(false);
    pair_with_host(&mut visitor, &mut manager, address, 2, false).await?;
    if !visitor
        .workspace(&key)
        .is_some_and(|ws| ws.borrow().is_some())
    {
        assert!(matches!(visitor.next().await, Event::Changed));
    }
    let current = visitor
        .workspace(&key)
        .and_then(|ws| ws.borrow().clone())
        .context("mount missing after fresh consent")?;
    let (_, recovered) = current
        .resume(&saved)
        .await
        .context("reopen saved history after fresh admission")?;
    assert_eq!(recovered.conversation, conversation);
    assert!(recovered.page.context("replacement history missing")?.entries.iter().any(|entry| matches!(&entry.fact, e_runtime::shared_session::HistoryFact::User(text) if text == HISTORY)));
    assert!(recovered.submissions.is_empty());
    assert!(
        !recovered.control.controller,
        "fresh link inherited the expired controller"
    );
    visitor.shutdown().await;
    if let Some(service) = service {
        service.close().await;
    }
    drop(gate);
    drop(manager);
    host.close().await;
    Ok(())
}

#[cfg(feature = "direct")]
#[tokio::test]
async fn direct_lost_write_and_late_resource() -> Result<()> {
    timeout(
        Duration::from_secs(15),
        transport_continuity(Adapter::Direct, false),
    )
    .await?
}

#[cfg(feature = "direct")]
#[tokio::test]
async fn direct_remounts_after_host_restart_without_replaying_write() -> Result<()> {
    timeout(
        Duration::from_secs(15),
        transport_continuity(Adapter::Direct, true),
    )
    .await?
}

#[cfg(feature = "lan")]
#[tokio::test]
async fn proxy_lost_write_and_late_resource() -> Result<()> {
    timeout(
        Duration::from_secs(15),
        transport_continuity(Adapter::Proxy, false),
    )
    .await?
}

async fn stream(connection: &Connection) -> Result<Incoming> {
    loop {
        match incoming(connection.accept_bi().await?).await? {
            Incoming::Rpc(Request::Ping, reply) => reply.reply(&Reply::Ok).await?,
            stream => return Ok(stream),
        }
    }
}

fn route() -> Route {
    Route {
        backend: BackendId::Pi,
        model: None,
    }
}

async fn attachment(
    connection: &Connection,
    expected: Open,
) -> Result<(Option<u64>, local_ipc::Reader, local_ipc::Writer)> {
    let Incoming::Session(mut session) = stream(connection).await? else {
        bail!("session expected")
    };
    assert_eq!(
        serde_json::to_value(session.accept().await?)?,
        serde_json::to_value(expected)?
    );
    let index = session.index();
    let (reader, mut writer) = session.split();
    writer
        .send(&ServerMessage::Attached {
            conversation: "continuity".into(),
            stream: "continuity-stream".into(),
            backend: BackendId::Pi,
            route: None,
            cwd: Default::default(),
            title: "Continuity".into(),
            seed_draft: None,
            mode: AttachMode::Initial,
            sequence: 0,
            replay_through: 0,
            control: Control {
                generation: 1,
                controller: true,
            },
            binding: None,
            before: Some(7),
            worktree_discovery_us: None,
            worktree_count: 0,
            permissions: Default::default(),
        })
        .await?;
    writer
        .send(&ServerMessage::History {
            before: Some(7),
            entries: vec![],
        })
        .await?;
    Ok((index, reader, writer))
}

fn observe(revision: u64) -> Open {
    Open::Observe {
        workspace: "keep".into(),
        revision,
        conversation: "continuity".into(),
        cursor: None,
    }
}

async fn mounted(visitor: &mut Visitors, key: &WorkspaceKey) -> Result<RemoteWorkspace> {
    assert!(matches!(visitor.next().await, Event::Changed));
    visitor
        .workspace(key)
        .and_then(|ws| ws.borrow().clone())
        .context("not mounted")
}

async fn preview(connection: &Connection, index: Option<u64>) -> Result<Transfer> {
    let Incoming::Content(transfer) = stream(connection).await? else {
        bail!("resource expected")
    };
    assert!(matches!(transfer.request, TransferRequest::Download {
        session, occurrence: Occurrence::History(7), kind: ResourceKind::Preview,
    } if Some(session) == index));
    Ok(transfer)
}

// The peer reads one complete mutation and drops the connection without replying.
// Only the visitor implementation can send it again on the replacement stream.
async fn transport_continuity(adapter: Adapter, restart: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let host_root = local_ipc::Endpoint::new(root.path().join("host"))?;
    let host = Identity::load_or_create(host_root.state_dir())?;
    let listener = host.listen("127.0.0.1:0".parse()?)?;
    let gate = Gate::open(host_root.state_dir().into()).await?;
    gate.present(Peer {
        name: "Fault-injection host".into(),
        fingerprint: host.fingerprint().into(),
    })
    .await;
    let (mut visitor, service) = adapter.open(&root.path().join("guest")).await?;
    visitor.command(VisitorCommand::Pair {
        request: 1,
        address: listener.local_addr()?.to_string().parse()?,
        secret: gate.issue(None).await?.1.context("no invitation")?,
        remember: restart,
    })?;
    let ((first, link), ()) = tokio::try_join!(accept(&listener, &gate, false), async {
        loop {
            if let Some(consent) = gate.status().await.pending.pop() {
                break gate.decide(consent.request, true).await;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })?;
    assert!(matches!(visitor.next().await, Event::Changed));
    let key = WorkspaceKey {
        server: host.fingerprint().parse().unwrap(),
        workspace: "keep".into(),
    };
    visitor.command(VisitorCommand::Attach(key.clone()))?;
    let (request, reply) = rpc(&first).await?;
    assert!(matches!(request, Request::Mount { workspace, revision: 0 } if workspace.0 == "keep"));
    reply.reply(&Reply::Ok).await?;
    let workspace = mounted(&mut visitor, &key).await?;
    let ((mut client, _), (_, mut peer, _writer)) = tokio::try_join!(
        workspace.attach(None, route()),
        attachment(
            &first,
            Open::Create {
                workspace: "keep".into(),
                revision: 0,
                route: route()
            }
        )
    )?;
    client
        .request(Intent::Act(Action::Submit {
            text: "uncertain prompt".into(),
            route: route(),
            delivery: PromptDelivery::AfterTurn,
        }))
        .await
        .unwrap();
    assert!(
        matches!(peer.recv().await?, Some(ClientMessage::Act { action: Action::Submit { text, .. }, .. }) if text == "uncertain prompt")
    );
    let mut point = client.resume_point();
    point.require_snapshot();
    let saved = workspace.checkpoint(point);
    let watch = visitor.workspace(&key).unwrap();
    first.close(1u32.into(), b"lost before reply");
    gate.lost(&link, &first).await;
    assert!(
        client.next().await.is_err(),
        "the written request must not get an acknowledgement"
    );
    assert!(matches!(visitor.next().await, Event::Changed));
    assert!(!workspace.live() && visitor.view().outgoing[0].reconnecting);
    assert!(watch.borrow().is_none());
    let second = if restart {
        let restarted = Gate::open(host_root.state_dir().into()).await?;
        restarted
            .present(Peer {
                name: "Restarted host".into(),
                fingerprint: host.fingerprint().into(),
            })
            .await;
        let stale = listener.accept().await.unwrap().await?;
        assert!(restarted.accept(&stale).await.is_err());
        stale.close(1u32.into(), b"unavailable");
        let (second, fresh) = accept(&listener, &restarted, false).await?;
        assert_ne!(fresh, link);
        assert!(matches!(visitor.next().await, Event::Changed));
        let (request, reply) = rpc(&second).await?;
        assert!(
            matches!(request, Request::Mount { workspace, revision: 0 } if workspace.0 == "keep")
        );
        assert!(watch.borrow().is_none() && visitor.view().projects[0].path.is_none());
        reply.reply(&Reply::Ok).await?;
        second
    } else {
        let (second, resumed) = accept(&listener, &gate, true).await?;
        assert_eq!(resumed, link);
        second
    };
    let workspace = mounted(&mut visitor, &key).await?;
    assert!(watch.borrow().as_ref().is_some_and(RemoteWorkspace::live));
    let ((mut client, _), (index, mut peer, _writer)) =
        tokio::try_join!(workspace.resume(&saved), attachment(&second, observe(0)))?;
    client.older().await?;
    assert!(
        matches!(peer.recv().await?, Some(ClientMessage::Older { before: 7 })),
        "the first post-recovery frame must be the requested history page, not a replay"
    );

    let download = |workspace: &RemoteWorkspace, client: &SessionClient| {
        tokio::spawn(workspace.resource(client, Occurrence::History(7), ResourceKind::Preview))
    };
    let pending = download(&workspace, &client);
    let old_transfer = preview(&second, index).await?;
    visitor.command(VisitorCommand::Remove(key.clone()))?;
    visitor.command(VisitorCommand::Attach(key.clone()))?;
    let (request, reply) = rpc(&second).await?;
    assert!(
        matches!(request, Request::Unmount { workspace, revision: 0 } if workspace.0 == "keep")
    );
    reply.reply(&Reply::Unmounted { revision: 1 }).await?;
    assert!(matches!(visitor.next().await, Event::Changed));
    let (request, reply) = rpc(&second).await?;
    assert!(matches!(request, Request::Mount { workspace, revision: 1 } if workspace.0 == "keep"));
    reply.reply(&Reply::Ok).await?;
    let replacement = mounted(&mut visitor, &key).await?;
    match adapter {
        #[cfg(feature = "direct")]
        Adapter::Direct => {
            send_preview(old_transfer).await?;
            assert!(
                pending.await?.is_err(),
                "retired workspace returned late bytes"
            );
        }
        #[cfg(feature = "lan")]
        Adapter::Proxy => {
            // The IPC relay must cancel rather than keep waiting for the held response.
            assert!(timeout(Duration::from_secs(2), pending).await??.is_err());
            drop(old_transfer);
        }
    }
    assert!(!workspace.live());
    let ((current, _), (index, _peer, _writer)) = tokio::try_join!(
        replacement.attach(Some("continuity".into()), route()),
        attachment(&second, observe(1))
    )?;
    let current_download = download(&replacement, &current);
    send_preview(preview(&second, index).await?).await?;
    assert_eq!(current_download.await??.1, PREVIEW);
    let ((), closed) = tokio::join!(visitor.shutdown(), async {
        let (request, reply) = rpc(&second).await?;
        assert!(matches!(request, Request::Disconnect));
        reply.reply(&Reply::Ok).await
    });
    closed?;
    if let Some(service) = service {
        service.close().await;
    }
    Ok(())
}

const PREVIEW: &[u8] =
    br#"{"name":"Read","primary":{"Location":{"path":"note.txt","lines":null}},"secondary":null}"#;

async fn send_preview(transfer: Transfer) -> Result<()> {
    // SHA-256 of PREVIEW; exercise the real download validation.
    let sha256 = [
        0x07, 0xd4, 0x02, 0x27, 0x2b, 0x18, 0x8f, 0xa3, 0x63, 0xa1, 0x01, 0xcc, 0xa3, 0x8f, 0x48,
        0x34, 0x91, 0xb5, 0x0d, 0xcc, 0x8b, 0x38, 0x53, 0xb8, 0x19, 0xd0, 0xab, 0x9b, 0x4e, 0x54,
        0xd4, 0x58,
    ];
    let bytes = PREVIEW.to_vec();
    transfer
        .finish(Some((
            Resource {
                key: ResourceKey {
                    id: [1; 16],
                    sha256,
                },
                kind: ResourceKind::Preview,
                length: bytes.len() as u64,
            },
            bytes,
        )))
        .await
}
