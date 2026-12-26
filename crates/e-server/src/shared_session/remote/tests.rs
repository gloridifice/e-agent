use super::*;
use e_runtime::{
    local_ipc::{Endpoint, Listener},
    shared_session::{Action, Control},
};

struct Host {
    service: Service,
    scope: Arc<Scope>,
    endpoint: Endpoint,
    listener: Listener,
    tmp: tempfile::TempDir,
}

fn existing(id: &str) -> AttachTarget {
    AttachTarget::Existing {
        conversation: id.into(),
        cursor: None,
    }
}

impl Host {
    async fn open() -> anyhow::Result<Self> {
        let tmp = tempfile::tempdir_in(e_runtime::platform::paths::storage_path(
            std::env::temp_dir(),
        ))?;
        let root = tmp.path().join("state");
        let service = Service::new(Store::open(Some(root.clone())).await?);
        let catalog = crate::host_catalog::HostCatalog::open(
            Some(root.clone()),
            tmp.path().join("config.toml"),
        )
        .await?;
        let workspace = catalog.register(tmp.path().into()).await?;
        let scope = Scope::open(catalog, workspace).await?;
        let endpoint = Endpoint::new(&root)?;
        let listener = endpoint.listen()?;
        Ok(Self {
            service,
            scope,
            endpoint,
            listener,
            tmp,
        })
    }

    async fn create(&mut self, link: Option<&str>) -> anyhow::Result<Peer> {
        self.attach(
            link,
            AttachTarget::NewPi {
                cwd: Some(self.tmp.path().into()),
                executable: None,
                project_approval: None,
                route: None,
            },
        )
        .await
    }

    async fn attach(&mut self, link: Option<&str>, target: AttachTarget) -> anyhow::Result<Peer> {
        let (mut connection, server) = tokio::try_join!(self.endpoint.connect(), async {
            self.listener.accept().await?.negotiate().await
        })?;
        let service = self.service.clone();
        let handler = if let Some(link) = link {
            let name = link.to_owned();
            let scope = self.scope.clone();
            tokio::spawn(async move {
                service
                    .serve_remote(
                        server.split(),
                        target,
                        name,
                        scope,
                        #[cfg(feature = "lan")]
                        None,
                    )
                    .await
            })
        } else {
            connection.send(&ClientMessage::Attach { target }).await?;
            tokio::spawn(async move { service.serve(server).await })
        };
        let Some(ServerMessage::Attached {
            conversation,
            control,
            seed_draft,
            ..
        }) = timeout(WRITE_TIMEOUT, connection.recv()).await??
        else {
            anyhow::bail!("missing attachment")
        };
        Ok(Peer {
            connection,
            conversation,
            handler,
            control,
            seed_draft,
        })
    }
}

struct Peer {
    connection: Connection,
    conversation: String,
    handler: JoinHandle<io::Result<()>>,
    control: Control,
    seed_draft: Option<String>,
}

impl Peer {
    async fn next(&mut self) -> anyhow::Result<ServerMessage> {
        let message = timeout(WRITE_TIMEOUT, self.connection.recv())
            .await??
            .expect("subscription ended");
        if let ServerMessage::Update {
            update: Update::Control(control),
            ..
        } = &message
        {
            self.control = *control;
        }
        Ok(message)
    }

    async fn changed(&mut self) -> anyhow::Result<()> {
        let previous = self.control.generation;
        while self.control.generation == previous {
            self.next().await?;
        }
        Ok(())
    }

    async fn request(
        &mut self,
        id: u64,
        generation: u64,
        action: Option<Action>,
    ) -> anyhow::Result<Option<String>> {
        let message = match action {
            Some(action) => ClientMessage::Act {
                id,
                generation,
                binding: None,
                action,
            },
            None => ClientMessage::TakeControl { id, generation },
        };
        self.connection.send(&message).await?;
        loop {
            if let ServerMessage::Reply { id: reply, error } = self.next().await? {
                assert_eq!(id, reply);
                return Ok(error);
            }
        }
    }

    async fn detach(mut self) -> anyhow::Result<()> {
        self.connection.send(&ClientMessage::Detach).await?;
        timeout(WRITE_TIMEOUT, self.handler).await???;
        Ok(())
    }
}

#[tokio::test]
async fn bot_cannot_be_attached_even_with_a_live_workspace_mount() -> anyhow::Result<()> {
    let mut host = Host::open().await?;
    let bot = host
        .service
        .0
        .store
        .bot_request(e_runtime::bot::Request::Create {
            cwd: host.tmp.path().into(),
        })
        .await?
        .selected
        .unwrap();
    let _visitor = host.service.hold_remote("visitor")?;
    let local = host.attach(None, existing(&bot)).await?;
    assert!(local.control.controller);
    assert!(host.attach(Some("visitor"), existing(&bot)).await.is_err());
    local.detach().await
}

#[tokio::test]
async fn cold_observer_is_private_and_takeover_preserves_shell_and_request_fences(
) -> anyhow::Result<()> {
    let mut host = Host::open().await?;
    let id = ConversationId::random()?;
    let lease = host
        .service
        .0
        .store
        .create(id.clone(), host.tmp.path().into(), "saved".into())
        .await?;
    lease
        .save_draft(r#"{"agent":"pi","text":"private"}"#.into())
        .await?;
    drop(lease);
    let _visitor = host.service.hold_remote("visitor")?;
    let mut remote = host.attach(Some("visitor"), existing(id.as_str())).await?;
    assert!(!remote.control.controller && remote.seed_draft.is_none());
    let mut local = host.attach(None, existing(id.as_str())).await?;
    assert!(local.control.controller && local.seed_draft.as_deref().unwrap().contains("private"));
    remote.changed().await?;
    let generation = local.control.generation;
    assert!(local
        .request(1, generation, Some(Action::AcquireLocalShell))
        .await?
        .is_none());
    assert!(remote.request(1, generation, None).await?.is_some());
    local
        .connection
        .send(&ClientMessage::ReleaseLocalShell {
            generation,
            hold: 1,
        })
        .await?;
    // A second command orders the shell release before the other connection's takeover.
    assert!(local
        .request(2, generation, Some(Action::Interrupt))
        .await?
        .is_some());
    assert!(remote.request(2, generation, None).await?.is_none());
    assert!(remote.control.controller);
    let current = remote.control.generation;
    assert!(local.request(3, generation, None).await?.is_some());
    assert!(remote.request(2, current, None).await?.is_some());
    for (id, action) in [
        (3, Action::AcquireLocalShell),
        (
            4,
            Action::Rename {
                title: Some("changed".into()),
            },
        ),
    ] {
        assert!(remote.request(id, current, Some(action)).await?.is_some());
    }
    let card = Action::StopAssignment {
        task: e_runtime::bot::Stop {
            task: "a".repeat(32),
            owner: "b".repeat(32),
            dispatch: "c".repeat(32),
        },
    };
    assert_eq!(
        remote.request(5, current, Some(card)).await?.as_deref(),
        Some("Remote operation failed")
    );
    remote.detach().await?;
    local.changed().await?;
    assert!(local.control.controller);
    local.detach().await?;
    host.service.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn lost_creator_recovers_only_its_link_until_local_reclaim_or_expiry() -> anyhow::Result<()> {
    let mut host = Host::open().await?;
    let _a = host.service.hold_remote("a")?;
    let _b = host.service.hold_remote("b")?;
    let creator = host.create(Some("a")).await?;
    assert!(creator.control.controller);
    let id = creator.conversation.clone();
    let mut local = host.attach(None, existing(&id)).await?;
    assert!(!local.control.controller);
    creator.handler.abort();
    local.changed().await?;
    assert!(!local.control.controller);
    let mut other = host.attach(Some("b"), existing(&id)).await?;
    assert!(!other.control.controller);
    assert!(other
        .request(1, other.control.generation, None)
        .await?
        .is_some());
    let recovered = host.attach(Some("a"), existing(&id)).await?;
    assert!(recovered.control.controller);
    local.changed().await?;
    drop(recovered.connection);
    local.changed().await?;
    assert!(local
        .request(1, local.control.generation, None)
        .await?
        .is_none());
    let mut late = host.attach(Some("a"), existing(&id)).await?;
    assert!(!late.control.controller);
    assert!(late
        .request(1, late.control.generation, None)
        .await?
        .is_none());
    local.changed().await?;
    drop(late.connection);
    local.changed().await?;
    assert!(!local.control.controller);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    tokio::time::resume();
    local.changed().await?;
    assert!(local.control.controller);
    let mut late = host.attach(Some("a"), existing(&id)).await?;
    assert!(!late.control.controller);
    let generation = local.control.generation;
    while other.control.generation < generation {
        other.changed().await?;
    }
    let (a, b) = tokio::try_join!(
        late.request(1, generation, None),
        other.request(2, generation, None)
    )?;
    assert_ne!(a.is_none(), b.is_none());
    assert_eq!(late.control.controller, a.is_none());
    assert_eq!(other.control.controller, b.is_none());
    local.changed().await?;
    assert!(!local.control.controller);
    assert!(local.request(2, generation, None).await?.is_some());
    assert!(local
        .request(3, local.control.generation, None)
        .await?
        .is_none());
    late.changed().await?;
    other.changed().await?;
    assert!(local.control.controller && !late.control.controller && !other.control.controller);
    host.service.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn slow_controller_eviction_reserves_and_link_release_returns_to_previous_local(
) -> anyhow::Result<()> {
    let mut host = Host::open().await?;
    let hold = host.service.hold_remote("slow")?;
    let first = host.create(None).await?;
    let mut previous = host.attach(None, existing(&first.conversation)).await?;
    assert!(previous
        .request(1, previous.control.generation, None)
        .await?
        .is_none());
    let (client, tx) = host.service.session(existing(&first.conversation)).await?;
    // One unread control update fills the outbox; its private reply cannot fit.
    let (out, mut blocked) = mpsc::channel(1);
    let (reply, joined) = oneshot::channel();
    tx.send(Command::Join {
        client,
        selected_workspace: None,
        remote: Some(Remote {
            link: hold.link.clone(),
            scope: host.scope.clone(),
            #[cfg(feature = "lan")]
            content: None,
            creating: false,
            evict: Default::default(),
        }),
        frontend: None,
        cursor: None,
        out,
        reply,
    })
    .await?;
    joined.await?.map_err(anyhow::Error::msg)?;
    tx.send(Command::Message {
        client,
        message: ClientMessage::TakeControl {
            id: 1,
            generation: previous.control.generation,
        },
    })
    .await?;
    previous.changed().await?;
    previous.changed().await?;
    assert!(!previous.control.controller);
    assert!(blocked.recv().await.is_some() && blocked.recv().await.is_none());
    let recovered = host
        .attach(Some("slow"), existing(&first.conversation))
        .await?;
    assert!(recovered.control.controller);
    previous.changed().await?;
    drop(recovered.connection);
    previous.changed().await?;
    host.service.release_remote("slow").await;
    previous.changed().await?;
    assert!(previous.control.controller);
    host.service.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn scoped_release_and_old_leave_cannot_displace_another_lease() -> anyhow::Result<()> {
    let mut host = Host::open().await?;
    let _hold = host.service.hold_remote("device")?;
    let _first_mount = host.service.hold_remote("first-mount")?;
    let one = host.create(Some("first-mount")).await?;
    let old = host.create(Some("device")).await?;
    let mut replacement = host
        .attach(Some("device"), existing(&old.conversation))
        .await?;
    assert!(replacement.control.controller);
    timeout(WRITE_TIMEOUT, old.handler).await???;
    host.service.release_remote("first-mount").await;
    timeout(WRITE_TIMEOUT, one.handler).await???;
    let observer = host
        .attach(Some("device"), existing(&one.conversation))
        .await?;
    assert!(!observer.control.controller);
    assert!(replacement
        .request(1, replacement.control.generation, None)
        .await?
        .is_none());
    host.service.release_remote("device").await;
    timeout(WRITE_TIMEOUT, replacement.handler).await???;
    timeout(WRITE_TIMEOUT, observer.handler).await???;
    host.service.shutdown().await;
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn update_shutdown_checks_work_and_peers_on_local_ipc() -> anyhow::Result<()> {
    async fn request<T: serde::de::DeserializeOwned>(
        host: &mut Host,
        message: ClientMessage,
    ) -> anyhow::Result<T> {
        let (mut connection, server) = tokio::try_join!(host.endpoint.connect(), async {
            host.listener.accept().await?.negotiate().await
        })?;
        let (reply, ()) = tokio::try_join!(
            async {
                connection.send(&message).await?;
                connection.recv::<T>().await
            },
            host.service.serve(server),
        )?;
        reply.ok_or_else(|| anyhow::anyhow!("missing update reply"))
    }

    let mut host = Host::open().await?;
    let _maintenance = host.endpoint.lock_maintenance()?;
    let same_process = host
        .service
        .0
        .lifecycle
        .reserve(Some(std::process::id()))
        .unwrap();
    let actor = host.service.0.lifecycle.actor(0).unwrap();
    actor.report(true, None);
    assert!(actor.begin());
    let status: ServiceStatus = request(&mut host, ClientMessage::InspectService).await?;
    assert_eq!(status.executable, std::env::current_exe()?);
    assert_eq!(status.pid, std::process::id());
    assert_eq!((status.active_work, status.other_clients), (1, 0));
    let reply = request(&mut host, ClientMessage::ShutdownForUpdate).await?;
    assert!(matches!(reply, ShutdownReply::Blocked { .. }));
    drop(actor);

    let other_pid = Some(std::process::id() + 1);
    let another_process = host.service.0.lifecycle.observe(other_pid).unwrap();
    let same_observer = host.service.0.lifecycle.reserve(other_pid).unwrap();
    let remote = host.service.hold_remote("connected")?;
    let status: ServiceStatus = request(&mut host, ClientMessage::InspectService).await?;
    assert_eq!((status.active_work, status.other_clients), (0, 2));
    let reply = request(&mut host, ClientMessage::ShutdownForUpdate).await?;
    assert!(matches!(reply, ShutdownReply::Blocked { .. }));
    drop((another_process, same_observer, remote));

    let reply = request(&mut host, ClientMessage::ShutdownForUpdate).await?;
    assert!(matches!(reply, ShutdownReply::Accepted));
    timeout(WRITE_TIMEOUT, host.service.wait_stopped()).await?;
    assert!(host.service.hold_remote("late").is_err());
    drop(same_process);
    host.service.shutdown().await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn authenticated_empty_link_holds_shutdown_through_recovery() -> anyhow::Result<()> {
    let host = Host::open().await?;
    let hold = host.service.hold_remote("connected")?;
    let service = host.service.clone();
    let idle = tokio::spawn(async move { service.stop_when_idle().await });
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(32)).await;
    tokio::task::yield_now().await;
    assert!(!idle.is_finished());
    drop(hold);
    timeout(Duration::from_secs(3), idle).await??;
    assert!(host.service.hold_remote("late").is_err());
    Ok(())
}
