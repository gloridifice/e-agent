use super::*;
use e_runtime::{
    lan::{
        admission::{self, Welcome},
        streams::{self, Reply, Request},
    },
    local_ipc::Endpoint,
    shared_session::ClientMessage,
};

async fn state(ipc: &mut Connection, ready: impl Fn(&HostStatus) -> bool) -> Result<HostStatus> {
    timeout(Duration::from_secs(8), async {
        loop {
            match ipc.recv::<HostEvent>().await? {
                Some(HostEvent::Status { state }) if ready(&state) => return Ok(state),
                Some(HostEvent::Status { .. }) => (),
                _ => anyhow::bail!("unexpected host response"),
            }
        }
    })
    .await?
}

async fn enter(
    key: &Identity,
    address: SocketAddrV4,
    pin: &str,
    password: Option<String>,
    token: Option<String>,
) -> Result<(quinn::Connection, Welcome)> {
    if let Some(password) = password {
        return admission::pair(key, address.into(), "B".into(), password, true).await;
    }
    let link = key.connect(address.into(), pin).await?;
    let welcome = admission::join(&link, "B".into(), token).await?;
    Ok((link, welcome))
}

pub(in crate::shared_session) struct Pair {
    pub(in crate::shared_session) _tmp: tempfile::TempDir,
    pub(in crate::shared_session) service: Service,
    pub(in crate::shared_session) ipc: Connection,
    pub(in crate::shared_session) management: JoinHandle<io::Result<()>>,
    address: SocketAddrV4,
    pin: String,
    visitor: Identity,
    pub(in crate::shared_session) client: quinn::Connection,
    first: Welcome,
}

pub(in crate::shared_session) async fn pair() -> Result<Pair> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("host");
    let service = Service::new(storage::Store::open(Some(path.clone())).await?);
    let endpoint = Endpoint::new(path)?;
    let mut listener = endpoint.listen()?;
    let (mut ipc, server) = tokio::try_join!(endpoint.connect(), async {
        listener.accept().await?.negotiate().await
    })?;
    let management = tokio::spawn({
        let service = service.clone();
        async move { service.serve(server).await }
    });
    ipc.send(&ClientMessage::ManageHost).await?;
    let initial = state(&mut ipc, |_| true).await?;
    assert!(initial.listening.is_none());
    ipc.send(&HostCommand::Start {
        address: "127.0.0.1:0".parse()?,
        name: "A".into(),
    })
    .await?;
    let started = state(&mut ipc, |status| status.listening.is_some()).await?;
    let address = started.listening.unwrap();
    let pin = started.identity.unwrap().fingerprint;
    let visitor = Identity::load_or_create(tmp.path())?;
    ipc.send(&HostCommand::Issue {
        request: 1,
        password: None,
    })
    .await?;
    let Some(HostEvent::Issued {
        request: 1,
        code: Some(code),
        ..
    }) = ipc.recv().await?
    else {
        anyhow::bail!("missing code")
    };
    let (connected, authorized) =
        tokio::join!(enter(&visitor, address, &pin, Some(code), None), async {
            let requested = state(&mut ipc, |s| !s.pending.is_empty()).await?;
            let consent = &requested.pending[0];
            assert_eq!(consent.peer.fingerprint, visitor.fingerprint());
            ipc.send(&HostCommand::Decide {
                request: consent.request,
                allow: true,
            })
            .await?;
            Ok::<_, anyhow::Error>(())
        });
    authorized?;
    let (client, first) = connected?;
    assert!(
        matches!(streams::call(&client, Request::Directory).await?, Reply::Directory(rows) if rows.is_empty())
    );
    Ok(Pair {
        _tmp: tmp,
        service,
        ipc,
        management,
        address,
        pin,
        visitor,
        client,
        first,
    })
}

async fn resume(
    visitor: &Identity,
    address: SocketAddrV4,
    pin: &str,
    first: &Welcome,
) -> Result<(quinn::Connection, Welcome)> {
    timeout(Duration::from_secs(6), async {
        loop {
            if let Ok(pair) = enter(visitor, address, pin, None, Some(first.resume.clone())).await {
                return pair;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .map_err(Into::into)
}

#[tokio::test]
async fn management_departure_allows_only_link_continuation_then_idle_exit() -> Result<()> {
    let Pair {
        _tmp,
        service,
        ipc,
        management,
        address,
        pin,
        visitor,
        client,
        first,
    } = pair().await?;
    let idle = tokio::spawn({
        let service = service.clone();
        async move { service.stop_when_idle().await }
    });
    drop(ipc);
    timeout(Duration::from_secs(4), management).await???;
    assert!(matches!(
        streams::call(&client, Request::Ping).await?,
        Reply::Ok
    ));
    client.close(1u32.into(), b"transport lost");
    let gate = &service.0.gateway.get().unwrap().gate;
    let next = resume(&visitor, address, &pin, &first).await?;
    assert_ne!(next.1.resume, first.resume);
    assert!(!idle.is_finished());
    let other = tempfile::tempdir()?;
    let stranger = Identity::load_or_create(other.path())?;
    assert!(enter(
        &stranger,
        address,
        &pin,
        Some("wrong password".into()),
        None
    )
    .await
    .is_err());
    assert!(matches!(
        streams::call(&next.0, Request::Directory).await?,
        Reply::Directory(_)
    ));
    let _ = streams::call(&next.0, Request::Disconnect).await;
    timeout(Duration::from_secs(6), idle).await??;
    assert!(gate.status().await.incoming.is_empty());
    service.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn unshare_between_directory_reads_retires_only_that_mount() -> Result<()> {
    let Pair {
        _tmp,
        service,
        mut ipc,
        management,
        address,
        pin,
        visitor,
        client,
        first,
    } = pair().await?;
    let paths = [_tmp.path().join("one"), _tmp.path().join("two")];
    for path in &paths {
        std::fs::create_dir(path)?;
    }
    ipc.send(&HostCommand::Register {
        paths: paths.into(),
    })
    .await?;
    let projects = state(&mut ipc, |s| s.projects.len() == 2).await?.projects;
    let id = projects[0].0.id.clone();
    let other = projects[1].0.id.clone();
    let directory = async |connection: &quinn::Connection| -> Result<_> {
        let Reply::Directory(rows) = streams::call(connection, Request::Directory).await? else {
            anyhow::bail!("expected directory")
        };
        Ok(rows
            .into_iter()
            .map(|row| (row.workspace.id, row.revision))
            .collect::<HashMap<_, _>>())
    };
    let mut revisions = directory(&client).await?;
    let mount = |workspace, revision| Request::Mount {
        workspace,
        revision,
    };
    let list = |workspace, revision| Request::Conversations {
        workspace,
        revision,
        before: None,
    };
    for workspace in [&id, &other] {
        assert!(matches!(
            streams::call(&client, mount(workspace.clone(), revisions[workspace])).await?,
            Reply::Ok
        ));
    }
    let mut active = client;
    let mut welcome = first;
    for lost in [false, true] {
        if lost {
            active.close(1u32.into(), b"transport lost");
        }
        for enabled in [false, true] {
            ipc.send(&HostCommand::Share {
                workspace: id.clone(),
                enabled,
            })
            .await?;
            state(&mut ipc, |s| {
                s.projects
                    .iter()
                    .any(|(w, on)| w.id == id && *on == enabled)
            })
            .await?;
        }
        if lost {
            (active, welcome) = resume(&visitor, address, &pin, &welcome).await?;
        }
        assert!(matches!(
            streams::call(&active, list(other.clone(), revisions[&other])).await?,
            Reply::Conversations(_)
        ));
        assert!(matches!(
            streams::call(&active, list(id.clone(), revisions[&id])).await?,
            Reply::Unavailable
        ));
        let stale = revisions[&id];
        revisions = directory(&active).await?;
        assert!(
            matches!(
                streams::call(&active, mount(id.clone(), stale)).await?,
                Reply::Unavailable
            ),
            "stale mount request accepted after re-share"
        );
        assert!(matches!(
            streams::call(&active, mount(id.clone(), revisions[&id])).await?,
            Reply::Ok
        ));
        assert!(matches!(
            streams::call(&active, list(id.clone(), stale)).await?,
            Reply::Unavailable
        ));
        assert!(matches!(
            streams::call(&active, Request::Unmount { workspace: id.clone(), revision: stale }).await?,
            Reply::Unmounted { revision } if revision == revisions[&id]
        ));
        assert!(matches!(
            streams::call(&active, list(id.clone(), revisions[&id])).await?,
            Reply::Conversations(_)
        ));
    }
    drop(ipc);
    management.await??;
    service.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn management_revokes_or_blocks_live_and_recoverable_devices() -> Result<()> {
    for (lost, block) in [(false, false), (true, false), (false, true), (true, true)] {
        let Pair {
            _tmp,
            service,
            mut ipc,
            management,
            address,
            pin,
            visitor,
            client,
            first,
        } = pair().await?;
        state(&mut ipc, |s| {
            !s.incoming.is_empty() && !s.trusted.is_empty()
        })
        .await?;
        if lost {
            client.close(1u32.into(), b"transport lost");
        }
        let fingerprint = visitor.fingerprint().to_owned();
        let command = if block {
            HostCommand::Block {
                target: e_runtime::remote::BlockTarget::Visitor(fingerprint.clone()),
            }
        } else {
            HostCommand::Revoke {
                fingerprint: fingerprint.clone(),
            }
        };
        ipc.send(&command).await?;
        let status = state(&mut ipc, |s| s.incoming.is_empty() && s.trusted.is_empty()).await?;
        assert_eq!(status.blocked.len(), usize::from(block));
        timeout(Duration::from_secs(3), client.closed()).await?;
        assert!(enter(&visitor, address, &pin, None, Some(first.resume))
            .await
            .is_err());
        assert!(enter(&visitor, address, &pin, None, None).await.is_err());
        if block {
            assert_eq!(status.blocked[0].peer.fingerprint, fingerprint);
            ipc.send(&HostCommand::Unblock { fingerprint }).await?;
            state(&mut ipc, |s| s.blocked.is_empty()).await?;
            assert!(enter(&visitor, address, &pin, None, None).await.is_err());
        }
        drop(ipc);
        management.await??;
        service.shutdown().await;
    }
    Ok(())
}
