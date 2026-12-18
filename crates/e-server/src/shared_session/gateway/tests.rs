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
    let link = key.connect(address.into(), pin).await?;
    let welcome = admission::join(&link, "B".into(), password, true, token).await?;
    Ok((link, welcome))
}

#[tokio::test]
async fn management_departure_allows_only_link_continuation_then_idle_exit() -> Result<()> {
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
    ipc.send(&HostCommand::Issue { password: None }).await?;
    let Some(HostEvent::Code { code }) = ipc.recv().await? else {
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
    let next = timeout(Duration::from_secs(6), async {
        loop {
            if let Ok(pair) = enter(&visitor, address, &pin, None, Some(first.resume.clone())).await
            {
                break pair;
            }
            tokio::task::yield_now().await;
        }
    })
    .await?;
    assert_ne!(next.1.resume, first.resume);
    assert!(!idle.is_finished());
    let other = tempfile::tempdir()?;
    let stranger = Identity::load_or_create(other.path())?;
    assert!(enter(&stranger, address, &pin, Some("guess".into()), None)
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
