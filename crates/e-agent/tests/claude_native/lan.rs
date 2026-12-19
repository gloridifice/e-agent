use super::*;
use anyhow::{bail, Context, Result};
use e_runtime::{
    lan::{
        admission, quinn,
        streams::{self, Reply, Request},
        Identity,
    },
    remote::{HostCommand, HostEvent, HostStatus},
    remote_resources::{Occurrence, ResourceKind},
    session_client::{remote::Open, Intent, SessionClient},
};

async fn state(ipc: &mut Connection, ready: impl Fn(&HostStatus) -> bool) -> Result<HostStatus> {
    loop {
        match timeout(WAIT, ipc.recv()).await?? {
            Some(HostEvent::Status { state }) if ready(&state) => return Ok(state),
            Some(HostEvent::Status { .. }) => (),
            _ => bail!("host management failed"),
        }
    }
}

async fn until<T>(
    session: &mut SessionClient,
    mut select: impl FnMut(ServerMessage) -> Option<T>,
) -> Result<T> {
    timeout(WAIT, async {
        loop {
            let delivery = session.next().await?;
            session.commit(delivery.token)?;
            if let Some(value) = select(delivery.message) {
                return Ok(value);
            }
        }
    })
    .await?
}

fn heartbeat(connection: &quinn::Connection) {
    let link = connection.clone();
    tokio::spawn(async move {
        let mut ping = tokio::time::interval(Duration::from_secs(3));
        loop {
            tokio::select! {
                _ = link.closed() => break,
                _ = ping.tick() => if !matches!(streams::call(&link, Request::Ping).await, Ok(Reply::Ok)) { break; },
            }
        }
    });
}

pub(super) async fn run(
    mut ipc: Connection,
    workspace: &Path,
    write: &Path,
    requests: &mut mpsc::Receiver<(u64, bool)>,
) -> Result<()> {
    let guest = tempfile::tempdir()?;
    let visitor = Identity::load_or_create(guest.path())?;
    ipc.send(&ClientMessage::ManageHost).await?;
    state(&mut ipc, |_| true).await?;
    ipc.send(&HostCommand::Register {
        paths: vec![workspace.into()],
    })
    .await?;
    ipc.send(&HostCommand::Start {
        address: "127.0.0.1:0".parse()?,
        name: "Host".into(),
    })
    .await?;
    let host = state(&mut ipc, |s| s.listening.is_some() && s.projects.len() == 1).await?;
    let address = host.listening.unwrap();
    let pin = host.identity.unwrap().fingerprint;
    ipc.send(&HostCommand::Issue { password: None }).await?;
    let Some(HostEvent::Code { code }) = ipc.recv().await? else {
        bail!("no pairing code")
    };
    let mut link = visitor.connect(address.into(), &pin).await?;
    let (mut welcome, _) = tokio::try_join!(
        admission::join(&link, "Visitor".into(), Some(code), false, None),
        async {
            let pending = state(&mut ipc, |s| !s.pending.is_empty()).await?;
            assert_eq!(pending.pending[0].peer.fingerprint, visitor.fingerprint());
            ipc.send(&HostCommand::Decide {
                request: pending.pending[0].request,
                allow: true,
            })
            .await?;
            Ok::<_, anyhow::Error>(())
        }
    )?;
    heartbeat(&link);
    let Reply::Directory(rows) = streams::call(&link, Request::Directory).await? else {
        bail!("no projects")
    };
    assert_eq!(rows.len(), 1);
    let project = rows[0].workspace.id.clone();
    let revision = rows[0].revision;
    assert!(matches!(
        streams::call(
            &link,
            Request::Mount {
                workspace: project.clone(),
                revision
            }
        )
        .await?,
        Reply::Ok
    ));
    let Reply::Models(models) = streams::call(
        &link,
        Request::Models {
            workspace: project.clone(),
            revision,
        },
    )
    .await?
    else {
        bail!("no host models")
    };
    let route = models.startup.context("missing host startup model")?;
    assert_eq!(route.model.as_ref().unwrap().model, SECOND_MODEL);
    let (mut session, initial) = streams::session(&link)
        .await?
        .attach(Open::Create {
            workspace: project.0.clone(),
            revision,
            route: Route {
                backend: BackendId::Claude,
                model: None,
            },
        })
        .await?;
    assert!(initial.control.controller && initial.binding.is_none());
    assert!(requests.try_recv().is_err());
    session
        .request(Intent::Act(submit("loopback native review")))
        .await
        .unwrap();
    let review = until(&mut session, |message| match agent(message) {
        Some(AgentEvent::Interaction(InteractionEvent::Approval { review, .. })) => review,
        _ => None,
    })
    .await
    .context("waiting for remote write review")?;
    assert_eq!(requests.recv().await, Some((1, false)));
    assert!(!write.exists());
    let decision = || {
        Intent::Act(Action::DecideApproval {
            key: review.key.clone(),
            decision: ApprovalDecision::Approve,
        })
    };
    for answered in [false, true] {
        if answered {
            session.request(decision()).await.unwrap();
            // The CLI must have acted, but the visitor must not consume the reply.
            assert_eq!(timeout(WAIT, requests.recv()).await?, Some((2, true)));
            assert_eq!(fs::read_to_string(write)?, "synthetic native write");
        }
        let mut point = session.resume_point();
        point.require_snapshot();
        link.close(1u32.into(), b"lost transport");
        drop(session);
        (link, welcome) = timeout(WAIT, async {
            loop {
                let next = visitor.connect(address.into(), &pin).await?;
                if let Ok(w) = admission::join(
                    &next,
                    "Visitor".into(),
                    None,
                    false,
                    Some(welcome.resume.clone()),
                )
                .await
                {
                    return Ok::<_, anyhow::Error>((next, w));
                }
                tokio::task::yield_now().await;
            }
        })
        .await??;
        heartbeat(&link);
        let Reply::Directory(rows) = streams::call(&link, Request::Directory).await? else {
            bail!("directory not recovered")
        };
        assert_eq!(rows[0].revision, revision);
        let (next, snapshot) = streams::session(&link)
            .await?
            .resume(project.0.clone(), revision, &point)
            .await?;
        assert!(snapshot.control.controller && snapshot.page.is_some());
        assert_eq!(snapshot.conversation, initial.conversation);
        session = next;
        let mut pending: Vec<_> = snapshot
            .events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Interaction(InteractionEvent::Approval {
                    review: Some(review),
                    ..
                }) => Some(review.key.clone()),
                _ => None,
            })
            .collect();
        // With a complete replay buffer the initial page precedes the live updates.
        if snapshot.binding.is_none() {
            until(&mut session, |message| match message {
                ServerMessage::Update {
                    update: Update::Binding(Some(binding)),
                    ..
                } => {
                    assert_eq!(binding, review.key.binding);
                    Some(())
                }
                _ => None,
            })
            .await?;
            if !answered {
                pending.push(
                    until(&mut session, |message| match agent(message) {
                        Some(AgentEvent::Interaction(InteractionEvent::Approval {
                            review: Some(review),
                            ..
                        })) => Some(review.key),
                        _ => None,
                    })
                    .await?,
                );
            }
        }
        if answered {
            assert!(pending.is_empty(), "retired approval resurfaced");
        } else {
            assert_eq!(pending.as_slice(), std::slice::from_ref(&review.key));
            assert!(!write.exists());
        }
    }
    let stale = session.request(decision()).await.unwrap();
    until(&mut session, |message| match message {
        ServerMessage::Update {
            update: Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval { .. })),
            ..
        } => panic!("retired approval replayed"),
        ServerMessage::Reply { id, error } if id == stale.id() => {
            assert!(error.is_some());
            Some(())
        }
        _ => None,
    })
    .await?;
    let send = |text: &str| {
        Intent::Act(Action::Submit {
            text: text.into(),
            route: route.clone(),
            delivery: PromptDelivery::AfterTurn,
        })
    };
    session
        .request(send("loopback keep prior turn"))
        .await
        .unwrap();
    until(&mut session, |message| match agent(message) {
        Some(AgentEvent::Timeline(TimelineEvent::Append(record))) if matches!(record.fact, TimelineFact::AssistantMessage { ref text, .. } if text == "loopback output 3") => Some(()),
        Some(AgentEvent::Interaction(InteractionEvent::Approval { .. })) => panic!("approval was replayed"),
        _ => None,
    }).await.context("waiting for post-recovery turn")?;
    assert_eq!(requests.recv().await, Some((3, true)));
    session
        .request(send("loopback interrupt now"))
        .await
        .unwrap();
    until(&mut session, |message| match agent(message) {
        Some(AgentEvent::Timeline(TimelineEvent::Append(record))) if matches!(record.fact, TimelineFact::AssistantChunk { ref text, .. } if text == "loopback output 4") => Some(()),
        _ => None,
    }).await.context("waiting for live response before interrupt")?;
    session
        .request(Intent::Act(Action::Interrupt))
        .await
        .unwrap();
    until(&mut session, |message| match agent(message) {
        Some(AgentEvent::Timeline(TimelineEvent::Append(record))) if matches!(record.fact, TimelineFact::TurnEnd { ref reason, .. } if reason.as_deref() == Some("cancelled")) => Some(()),
        _ => None,
    }).await.context("remote interrupt did not settle")?;
    assert_eq!(requests.recv().await, Some((4, true)));
    let photo = write.with_extension("png");
    let mut encoder = png::Encoder::new(fs::File::create(&photo)?, 420, 120);
    encoder.set_color(png::ColorType::Rgb);
    encoder
        .write_header()?
        .write_image_data(&vec![77; 420 * 120 * 3])?;
    session
        .request(send("loopback read host image"))
        .await
        .unwrap();
    verify_image(&mut session, &link, &project.0, &photo).await?;
    assert_eq!(requests.recv().await, Some((6, true)));
    assert_eq!(requests.recv().await, Some((7, true)));
    assert!(requests.try_recv().is_err());
    drop(session);
    ipc.send(&HostCommand::Stop).await?;
    state(&mut ipc, |s| s.listening.is_none()).await?;
    Ok(())
}

async fn verify_image(
    session: &mut SessionClient,
    link: &quinn::Connection,
    workspace: &str,
    photo: &Path,
) -> Result<()> {
    let mut call = None;
    let occurrence = until(session, |message| {
        let Some(AgentEvent::Timeline(TimelineEvent::Append(record))) = agent(message) else {
            return None;
        };
        match record.fact {
            TimelineFact::ToolCall(tool) if tool.label == "Image" => {
                assert!(tool.reference.is_none());
                call = Some((record.sequence, tool.id));
                None
            }
            TimelineFact::ToolResult {
                activity_id, state, ..
            } => {
                assert_eq!(state, e_runtime::agent::ActivityState::Success);
                let (sequence, activity) = call.take().expect("missing projected image call");
                assert_eq!(activity_id, activity);
                Some(Occurrence::Timeline { sequence, activity })
            }
            _ => None,
        }
    })
    .await
    .context("waiting for native image read")?;
    fs::remove_file(photo)?;
    let stream = session.remote_stream(link, workspace)?;
    for (kind, width) in [
        (ResourceKind::ThumbnailPng, 256),
        (ResourceKind::ImagePng, 420),
    ] {
        let (_, bytes) = streams::download(link, stream, occurrence.clone(), kind).await?;
        let png = png::Decoder::new(std::io::Cursor::new(bytes)).read_info()?;
        assert_eq!(png.info().width, width);
    }
    until(session, |message| match agent(message) {
        Some(AgentEvent::Timeline(TimelineEvent::Append(record))) if matches!(record.fact, TimelineFact::AssistantMessage { ref text, .. } if text == "loopback output 7") => Some(()),
        _ => None,
    }).await.context("waiting for native image response")
}
