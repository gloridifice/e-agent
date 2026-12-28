#![cfg(any(windows, target_os = "macos", target_os = "linux"))]

use anyhow::{bail, Context, Result};
use e_runtime::{
    lan::{
        streams::{Reply, Request},
        visit::{Dial, Password, Status, Visit},
    },
    local_ipc::{Connection, Endpoint},
    prompt_queue::PromptDelivery,
    remote::{HostCommand, HostEvent, HostStatus},
    remote_resources::{UploadKind, UploadSource},
    session_client::{remote::Open, Intent},
    shared_session::{Action, ClientMessage, Route},
    BackendId,
};
use std::{fs, path::Path, sync::Arc, time::Duration};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

async fn start(binary: &Path, endpoint: &Endpoint) -> Result<Child> {
    let mut process = Command::new(binary)
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .env("EAGENT_CONFIG_DIR", endpoint.state_dir())
        .kill_on_drop(true)
        .spawn()?;
    loop {
        if endpoint.connect().await.is_ok() {
            return Ok(process);
        }
        if process.try_wait()?.is_some() {
            bail!("isolated service exited")
        }
        sleep(Duration::from_millis(25)).await;
    }
}

async fn state(ipc: &mut Connection, ready: impl Fn(&HostStatus) -> bool) -> Result<HostStatus> {
    loop {
        match ipc.recv().await? {
            Some(HostEvent::Status { state }) if ready(&state) => return Ok(state),
            Some(HostEvent::Status { .. }) => (),
            _ => bail!("unexpected management response"),
        }
    }
}

async fn dial(endpoint: &Endpoint, dial: Dial) -> Result<Connection> {
    let mut owner = endpoint.connect().await?;
    owner.send(&ClientMessage::VisitHost).await?;
    owner.send(&dial).await?;
    Ok(owner)
}

#[tokio::test]
async fn two_services_share_one_identity_per_root_and_retire_owner_streams() -> Result<()> {
    timeout(Duration::from_secs(40), async {
        let tmp = tempfile::tempdir()?;
        let binary = tmp
            .path()
            .join(format!("e-server{}", std::env::consts::EXE_SUFFIX));
        fs::copy(env!("CARGO_BIN_EXE_e-server"), &binary)?;
        let project = tmp.path().join("project");
        fs::create_dir(&project)?;
        let host = Endpoint::new(tmp.path().join("a"))?;
        let guest = Arc::new(Endpoint::new(tmp.path().join("b"))?);
        let mut a = start(&binary, &host).await?;
        let mut b = start(&binary, &guest).await?;
        let key = guest.state_dir().join(if cfg!(windows) {
            "lan-identity-v1.dpapi"
        } else {
            "lan-identity-v1.pk8"
        });
        assert!(!key.try_exists()?);
        let mut manager = host.connect().await?;
        manager.send(&ClientMessage::ManageHost).await?;
        manager
            .send(&HostCommand::Register {
                paths: vec![project.canonicalize()?],
            })
            .await?;
        manager
            .send(&HostCommand::Start {
                address: "127.0.0.1:0".parse()?,
                name: "A".into(),
            })
            .await?;
        let started = state(&mut manager, |s| {
            s.listening.is_some() && !s.projects.is_empty()
        })
        .await?;
        let pin = started.identity.unwrap().fingerprint;
        let address = started.listening.unwrap();
        let mut guest_manager = guest.connect().await?;
        guest_manager.send(&ClientMessage::ManageHost).await?;
        let visitor = state(&mut guest_manager, |_| true)
            .await?
            .identity
            .unwrap()
            .fingerprint;
        assert_ne!(visitor, pin);
        // Make a second storage read fail while this service is still alive.
        let saved = guest.state_dir().join("saved-identity");
        fs::rename(&key, &saved)?;
        fs::write(&key, b"unavailable")?;
        let mut cancel = true;
        let (owner, handle, row) = loop {
            manager
                .send(&HostCommand::Issue {
                    request: 1,
                    password: None,
                })
                .await?;
            let code = loop {
                match manager.recv().await? {
                    Some(HostEvent::Issued {
                        code: Some(code), ..
                    }) => break code,
                    Some(HostEvent::Status { .. }) => (),
                    _ => bail!("missing invitation"),
                }
            };
            let mut owner = dial(
                &guest,
                Dial::Pair {
                    address,
                    name: "B".into(),
                    secret: Password(code),
                    remember: true,
                },
            )
            .await?;
            let pending = state(&mut manager, |s| !s.pending.is_empty()).await?;
            assert_eq!(pending.pending[0].peer.fingerprint, visitor);
            if cancel {
                drop(owner);
                state(&mut manager, |s| s.pending.is_empty()).await?;
                cancel = false;
                continue;
            }
            manager
                .send(&HostCommand::Decide {
                    request: pending.pending[0].request,
                    allow: true,
                })
                .await?;
            let Some(Status::Connected {
                handle,
                peer,
                remembered: true,
                mut available,
            }) = owner.recv().await?
            else {
                bail!("pairing failed")
            };
            assert_eq!(peer.fingerprint, pin);
            break (owner, handle, available.pop().context("missing project")?);
        };
        drop(guest_manager);
        fs::remove_file(&key)?;
        fs::rename(saved, &key)?;
        let visit = Visit::new(guest.clone(), handle);
        let workspace = row.workspace.id;
        let revision = row.revision;
        let list = || Request::Conversations {
            workspace: workspace.clone(),
            revision,
            before: None,
        };
        assert!(visit.call(list()).await.is_err());
        assert!(matches!(
            visit
                .call(Request::Mount {
                    workspace: workspace.clone(),
                    revision
                })
                .await?,
            Reply::Ok
        ));
        assert!(matches!(visit.call(list()).await?, Reply::Conversations(_)));
        let route = || Route {
            backend: BackendId::Pi,
            model: None,
        };
        let (session, snapshot) = visit
            .session()
            .await?
            .attach(Open::Create {
                workspace: workspace.0.clone(),
                revision,
                route: route(),
            })
            .await?;
        assert!(snapshot.control.controller);
        let upload = Intent::Act(Action::Submit {
            text: "not submitted".into(),
            route: route(),
            delivery: PromptDelivery::AfterTurn,
        });
        session
            .stage_files(
                (&visit).into(),
                &workspace.0,
                upload,
                vec![(
                    1,
                    UploadKind::Text,
                    UploadSource::Bytes(b"isolated upload".as_slice().into()),
                )],
            )
            .await?;
        drop(owner);
        state(&mut manager, |s| {
            s.incoming.is_empty() && !s.trusted.is_empty()
        })
        .await?;
        assert!(visit.call(list()).await.is_err());
        assert!(
            b.wait().await?.success(),
            "visitor service must become idle"
        );
        let mut restarted = start(&binary, &guest).await?;
        let mut wrong = dial(
            &guest,
            Dial::Return {
                address,
                pin: "00".repeat(32),
            },
        )
        .await?;
        assert!(matches!(wrong.recv().await?, Some(Status::Failed)));
        let mut owner = dial(&guest, Dial::Return { address, pin }).await?;
        assert!(matches!(
            owner.recv().await?,
            Some(Status::Connected {
                remembered: true,
                ..
            })
        ));
        let returned = state(&mut manager, |s| !s.incoming.is_empty()).await?;
        assert_eq!(returned.incoming[0].fingerprint, visitor);
        assert!(visit.call(list()).await.is_err());
        manager
            .send(&HostCommand::Revoke {
                fingerprint: visitor,
            })
            .await?;
        assert!(matches!(owner.recv().await?, Some(Status::Closed)));
        drop(manager);
        assert!(restarted.wait().await?.success());
        assert!(a.wait().await?.success());
        Ok(())
    })
    .await?
}
