use super::*;
use crate::devices::VisitorCommand as DeviceCommand;
#[cfg(feature = "lan")]
use crate::LocalHost;
#[cfg(feature = "lan")]
use e_runtime::prompt::Frontend;
use e_runtime::remote::Peer;
mod host;
mod recovery;
use e_runtime::{
    host_catalog::{Workspace, WorkspaceId},
    lan::{
        admission::Gate,
        quinn::{Connection, Endpoint},
        streams::{incoming, Incoming, Reply, Request, Responder},
        Identity,
    },
    local_ipc,
};

#[path = "../../../e-agent/tests/support/visitor_service.rs"]
mod visitor_service;

async fn rpc(connection: &Connection) -> Result<(Request, Responder)> {
    loop {
        let Incoming::Rpc(request, response) = incoming(connection.accept_bi().await?).await?
        else {
            anyhow::bail!("unexpected subscription");
        };
        if matches!(request, Request::Ping) {
            response.reply(&Reply::Ok).await?;
        } else {
            return Ok((request, response));
        }
    }
}

async fn accept(listener: &Endpoint, gate: &Gate, resumed: bool) -> Result<(Connection, String)> {
    let connection = listener.accept().await.unwrap().await?;
    let admission = gate.accept(&connection).await?;
    assert_eq!(admission.resumed, resumed);
    let (request, response) = rpc(&connection).await?;
    assert!(matches!(request, Request::Directory));
    let listings = ["keep", "remove", "add"]
        .into_iter()
        .map(|id| Listing {
            workspace: Workspace {
                id: WorkspaceId(id.into()),
                name: id.into(),
                path: format!("D:/{id}"),
            },
            revision: u64::from(resumed && id == "add"),
            catalog_generation: 0,
        })
        .collect();
    response.reply(&Reply::Directory(listings)).await?;
    Ok((connection, admission.link))
}

#[derive(Clone, Copy)]
enum Adapter {
    #[cfg(feature = "lan")]
    Proxy,
    #[cfg(feature = "direct")]
    Direct,
}

impl Adapter {
    async fn open(
        self,
        guest: &std::path::Path,
    ) -> Result<(Visitors, Option<visitor_service::VisitorService>)> {
        match self {
            #[cfg(feature = "lan")]
            Self::Proxy => {
                let service = visitor_service::start(guest).await?;
                let local =
                    LocalHost::new(local_ipc::Endpoint::new(guest)?, Frontend::Desktop, |_| {
                        Ok(vec![])
                    });
                Ok((
                    Visitors::open(Provider::Proxy(local), guest.into()).await?,
                    Some(service),
                ))
            }
            #[cfg(feature = "direct")]
            Self::Direct => {
                let mut builder = std::fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(0o700);
                }
                let key = guest.join("identity");
                builder.recursive(true).create(&key)?;
                Ok((Visitors::direct(guest.into(), key).await?, None))
            }
        }
    }
}

#[cfg(feature = "lan")]
#[tokio::test]
async fn proxy_interrupted_mounts() -> Result<()> {
    interrupted_mounts(Adapter::Proxy).await
}

#[cfg(feature = "direct")]
#[tokio::test]
async fn direct_interrupted_mounts() -> Result<()> {
    interrupted_mounts(Adapter::Direct).await
}

async fn interrupted_mounts(adapter: Adapter) -> Result<()> {
    timeout(Duration::from_secs(15), async {
        let root = tempfile::tempdir()?;
        let guest = root.path().join("guest");
        let host_root = local_ipc::Endpoint::new(root.path().join("host"))?;
        let host = Identity::load_or_create(host_root.state_dir())?;
        let listener = host.listen("127.0.0.1:0".parse()?)?;
        let gate = Gate::open(host_root.state_dir().into()).await?;
        gate.present(Peer {
            name: "Host".into(),
            fingerprint: host.fingerprint().into(),
        })
        .await;
        let (mut fleet, service) = adapter.open(&guest).await?;
        fleet.command(DeviceCommand::Pair {
            request: 1,
            address: listener.local_addr()?.to_string().parse()?,
            secret: gate.issue(None).await?.1.context("missing code")?,
            remember: false,
        })?;
        assert!(fleet.view().outgoing.is_empty());
        assert!(fleet.directory.bookmarks().devices().is_empty());
        let (first, link) = tokio::try_join!(accept(&listener, &gate, false), async {
            loop {
                if let Some(consent) = gate.status().await.pending.pop() {
                    break gate.decide(consent.request, true).await;
                }
                tokio::task::yield_now().await;
            }
        })?
        .0;
        gate.absent();
        assert!(matches!(fleet.next().await, Event::Changed));
        let key = |name: &str| WorkspaceKey {
            server: host.fingerprint().parse().unwrap(),
            workspace: name.into(),
        };
        for name in ["keep", "remove"] {
            fleet.command(DeviceCommand::Attach(key(name)))?;
            let (request, response) = rpc(&first).await?;
            assert!(matches!(request, Request::Mount { workspace, .. } if workspace.0 == name));
            response.reply(&Reply::Ok).await?;
            assert!(matches!(fleet.next().await, Event::Changed));
        }
        let keep = fleet.workspace(&key("keep")).unwrap();
        let old = keep.borrow().clone().unwrap();
        fleet.command(DeviceCommand::Remove(key("remove")))?;
        let (request, response) = rpc(&first).await?;
        assert!(matches!(request, Request::Unmount { workspace, revision: 0 } if workspace.0 == "remove"));
        fleet.command(DeviceCommand::Attach(key("add")))?;
        // The removal reply stream ends before the heartbeat notices any loss.
        drop(response);
        assert!(
            matches!(fleet.next().await, Event::Changed),
            "removal discarded the device"
        );
        assert!(fleet.view().outgoing[0].reconnecting);
        assert!(keep.borrow().is_none() && !old.live());
        first.closed().await;
        gate.lost(&link, &first).await;
        // Admission rotated the continuation credential, but its directory never arrived.
        let partial = listener.accept().await.unwrap().await?;
        let grant = gate.accept(&partial).await?;
        assert!(grant.resumed && grant.link == link);
        let (request, _response) = rpc(&partial).await?;
        assert!(matches!(request, Request::Directory));
        partial.close(1u32.into(), b"lost");
        gate.lost(&link, &partial).await;
        assert!(matches!(fleet.next().await, Event::Changed));
        assert!(fleet.view().outgoing[0].reconnecting && keep.borrow().is_none());
        let (second, resumed) = accept(&listener, &gate, true).await?;
        assert_eq!(resumed, link);
        assert!(matches!(fleet.next().await, Event::Changed));
        assert!(keep.borrow().as_ref().is_some_and(RemoteWorkspace::live));
        let mut removed = false;
        let mut added = false;
        for _ in 0..2 {
            let (request, response) = rpc(&second).await?;
            let reply = match request {
                Request::Unmount { workspace, revision: 0 } if workspace.0 == "remove" => {
                    removed = true;
                    Reply::Unmounted { revision: 1 }
                }
                Request::Mount {
                    workspace,
                    revision: 1,
                } if workspace.0 == "add" => {
                    assert!(fleet.workspace(&key("add")).is_none());
                    added = true;
                    Reply::Ok
                }
                _ => anyhow::bail!("unexpected mount reconciliation"),
            };
            response.reply(&reply).await?;
            assert!(matches!(fleet.next().await, Event::Changed));
        }
        assert!(removed && added && !old.live());
        assert_eq!(fleet.view().projects.len(), 2);
        assert!(fleet.workspace(&key("remove")).is_none());
        let original = fleet.workspace(&key("add")).unwrap().borrow().clone().unwrap();
        assert!(original.live());
        fleet.command(DeviceCommand::Remove(key("add")))?;
        fleet.command(DeviceCommand::Attach(key("add")))?;
        assert!(!original.live());
        let (request, response) = rpc(&second).await?;
        assert!(matches!(request, Request::Unmount { workspace, revision: 1 } if workspace.0 == "add"));
        response.reply(&Reply::Unmounted { revision: 2 }).await?;
        assert!(matches!(fleet.next().await, Event::Changed));
        assert!(fleet.workspace(&key("add")).is_none());
        let (request, response) = rpc(&second).await?;
        assert!(matches!(request, Request::Mount { workspace, revision: 2 } if workspace.0 == "add"));
        response.reply(&Reply::Ok).await?;
        assert!(matches!(fleet.next().await, Event::Changed));
        assert!(fleet.workspace(&key("add")).unwrap().borrow().as_ref().unwrap().live());
        let ((), closed) = tokio::join!(fleet.shutdown(), async {
            let (request, response) = rpc(&second).await?;
            assert!(matches!(request, Request::Disconnect));
            response.reply(&Reply::Ok).await
        });
        closed?;
        if let Some(service) = service { service.close().await; }
        let saved = Directory::load(&guest)?;
        assert_eq!(
            saved
                .bookmarks()
                .projects()
                .iter()
                .map(|b| &b.key)
                .collect::<Vec<_>>(),
            [&key("keep"), &key("add")]
        );
        Ok(())
    })
    .await?
}
