use super::*;
use e_runtime::remote_resources::{Occurrence, ResourceKind};
use std::{env, fs};

mod gateway {
    include!("../../../../../e-agent/tests/support/claude_gateway.rs");
}

#[tokio::test]
#[ignore = "requires a built e-server.exe and EAGENT_CLAUDE_EXECUTABLE"]
async fn desktop_native_gallery() -> Result<()> {
    gallery_run(true).await
}

#[tokio::test]
#[ignore = "requires a built e-server.exe and EAGENT_CLAUDE_EXECUTABLE"]
async fn desktop_native_gallery_literal_only() -> Result<()> {
    gallery_run(false).await
}

fn edited_body(upload: bool) -> String {
    let kind = if upload {
        "with paste [#8]"
    } else {
        "without paste"
    };
    format!("loopback read host image {kind}\n\nAttachments:\n[#2] \"example.txt\"")
}

async fn gallery_run(upload: bool) -> Result<()> {
    let cli = PathBuf::from(env::var_os("EAGENT_CLAUDE_EXECUTABLE").context("Claude Code path")?);
    assert!(cli.is_absolute() && cli.is_file());
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let cwd = root.join("project");
    fs::create_dir(&cwd)?;
    let host_root = root.join("host");
    let visitor_root = root.join("visitor");
    let mut gateway = gateway::Gateway::start(&cwd).await;
    let photo = gateway.write.with_extension("png");
    image::DynamicImage::new_rgb8(460, 144).save(&photo)?;
    let exe = env::current_exe()?;
    let binary = exe.parent().unwrap().parent().unwrap().join("e-server.exe");
    let mut command = gateway::isolated(&gateway::copy_binary(&binary, root), root);
    gateway.configure(&mut command);
    command
        .arg("--state-dir")
        .arg(&host_root)
        .env("EAGENT_CLAUDE_EXECUTABLE", cli)
        .env("ANTHROPIC_API_KEY", RecordId::random()?.as_str());
    fs::write(
        root.join("config/config.toml"),
        format!(
            "permissions.auto_approve = false\nstartup_model = {{agent='claude', provider='claude', model='{}'}}\n",
            gateway::SECOND_MODEL
        ),
    )?;
    let mut conversation = None;
    let mut original = None;
    for restored in [false, true] {
        let mut server = command.spawn()?;
        let endpoint = Endpoint::new(&host_root)?;
        let guard = timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(connection) = endpoint.connect().await {
                    break connection;
                }
                assert!(server.try_wait().unwrap().is_none());
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
        let host = Driver::start(host_root.clone());
        host.send(Device::Host(Host::Register {
            paths: vec![cwd.clone()],
        }))
        .await?;
        host.devices(|d| !d.host.projects.is_empty()).await?;
        drop(guard);
        let visitor = visitor_service::start(&visitor_root).await?;
        let guest = Driver::start(visitor_root.clone());
        if restored {
            let offline = guest.devices(|d| !d.projects.is_empty()).await?;
            assert!(offline.projects[0].path.is_none());
            assert_eq!(Some(&offline.projects[0].key), original.as_ref());
        }
        let devices = pair(&host, &guest).await?;
        let node = &devices.outgoing[0];
        let key = e_client::directory::WorkspaceKey {
            server: node.server.clone(),
            workspace: node.available[0].id.0.clone(),
        };
        if restored {
            assert_eq!(original.as_ref(), Some(&key));
        } else {
            assert!(devices.projects.is_empty());
            guest.send(Device::Attach(key.clone())).await?;
            original = Some(key.clone());
        }
        if !devices.projects.iter().any(|p| p.path.is_some()) {
            guest
                .devices(|d| d.projects.iter().any(|p| p.path.is_some()))
                .await?;
        }
        guest
            .tx
            .send(Command::RemoteList(key.clone(), None, 1))
            .await?;
        let (page, models) = guest
            .until(|event| match event {
                Event::RemoteList {
                    request: 1, result, ..
                } => Some(result),
                _ => None,
            })
            .await?
            .map_err(anyhow::Error::msg)?;
        assert_eq!(page.conversations.len(), usize::from(restored));
        if restored {
            assert_eq!(Some(&page.conversations[0].id), conversation.as_ref());
        }
        let route = models.startup.context("missing host route")?;
        assert_eq!(route.model.as_ref().unwrap().model, gateway::SECOND_MODEL);
        let default = Route {
            backend: BackendId::Claude,
            model: None,
        };
        guest
            .tx
            .send(Command::RemoteAttach {
                key: 1,
                workspace: key.clone(),
                route: default.clone(),
                existing: conversation.clone(),
            })
            .await?;
        let mut screen = Screen::default();
        let mut controller = false;
        let mut media = None;
        guest
            .until(|event| {
                match event {
                    Event::Attached(1, session) => conversation = Some(session.id),
                    Event::RemoteMedia(1, channel) => media = Some(channel),
                    Event::Control(1, value) => controller = value,
                    Event::Transcript(1, batch) => {
                        screen.receive(batch);
                    }
                    _ => (),
                }
                media.is_some().then_some(())
            })
            .await?;
        assert_ne!(controller, restored);
        let image = if restored {
            let image = gallery(&screen.items).context("saved gallery row")?;
            assert!(matches!(image, Occurrence::History(_)));
            image
        } else {
            let paste =
                crate::attachments::File::paste(b"desktop paste sentinel".to_vec(), Some(1))
                    .map_err(anyhow::Error::msg)?;
            guest
                .tx
                .send(Command::RemoteSend(
                    1,
                    "loopback native review [#1]".into(),
                    vec![(1, paste)],
                    default,
                    PromptDelivery::AfterTurn,
                ))
                .await?;
            guest
                .until(|event| match event {
                    Event::Decision(1, Some(_)) => Some(()),
                    Event::Transcript(1, batch) => {
                        screen.receive(batch);
                        None
                    }
                    Event::Rejected(1, _, why, _) => panic!("send rejected: {why}"),
                    _ => None,
                })
                .await
                .context("native approval")?;
            assert!(!gateway.write.exists());
            let decision = queue_image_request(
                &host,
                &guest,
                &mut screen,
                route,
                upload,
                conversation.as_deref().context("missing conversation")?,
            )
            .await?;
            assert!(!gateway.write.exists());
            guest.tx.send(Command::Decide(1, decision, true)).await?;
            guest
                .until(|event| match event {
                    Event::Transcript(1, batch) => screen
                        .receive(batch)
                        .iter()
                        .any(|i| answer(i, "loopback output 2"))
                        .then_some(()),
                    _ => None,
                })
                .await
                .context("approved write")?;
            assert_eq!(
                fs::read_to_string(&*gateway.write)?,
                "synthetic native write"
            );
            let image = guest
                .until(|event| match event {
                    Event::Transcript(1, batch) => gallery(screen.receive(batch)),
                    _ => None,
                })
                .await
                .context("live gallery row")?;
            assert!(matches!(image, Occurrence::Timeline { .. }));
            fs::remove_file(&photo)?;
            image
        };
        let media = media.unwrap();
        for (kind, width) in [
            (ResourceKind::ThumbnailPng, 256),
            (ResourceKind::ImagePng, 460),
        ] {
            let bytes = media
                .read(image.clone(), kind)
                .await
                .context("live gallery pixels")?;
            assert_eq!(image::load_from_memory(&bytes)?.width(), width);
        }
        if !restored {
            if !screen.items.iter().any(|i| answer(i, "loopback output 7")) {
                guest
                    .until(|event| match event {
                        Event::Transcript(1, batch) => screen
                            .receive(batch)
                            .iter()
                            .any(|i| answer(i, "loopback output 7"))
                            .then_some(()),
                        _ => None,
                    })
                    .await
                    .context("image response")?;
            }
            for expected in [(1, false), (2, true), (6, true), (7, true)] {
                assert_eq!(gateway.requests.try_recv()?, expected);
            }
        }
        if restored
            && !screen
                .items
                .iter()
                .any(|item| matches!(item, Item::User(_)))
        {
            guest.tx.send(Command::Older(1)).await?;
            guest
                .until(|event| match event {
                    Event::Transcript(1, batch) => screen
                        .receive(batch)
                        .iter()
                        .any(|item| matches!(item, Item::User(_)))
                        .then_some(()),
                    _ => None,
                })
                .await
                .context("older history with the edited prompt")?;
        }
        let expected = edited_body(upload);
        assert!(
            screen
                .items
                .iter()
                .any(|item| matches!(item, Item::User(text) if text == &expected)),
            "missing complete edited user message (restored={restored}, upload={upload})"
        );
        assert!(gateway.requests.try_recv().is_err());
        guest.send(Device::Disconnect(key.server)).await?;
        guest
            .devices(|d| d.projects.iter().any(|p| p.path.is_none()))
            .await?;
        guest.close().await?;
        visitor.close().await;
        host.send(Device::Host(Host::Stop)).await?;
        host.devices(|d| d.host.listening.is_none()).await?;
        host.close().await?;
        assert!(
            timeout(Duration::from_secs(30), server.wait())
                .await??
                .success()
        );
        check_private(
            visitor_root.clone(),
            &[
                conversation.as_deref().unwrap(),
                "desktop paste sentinel",
                "queued paste sentinel",
                "example.txt",
                "loopback output",
                "loopback native review",
                "native-review.txt",
                "native-review.png",
                "synthetic native write",
                "attachment-",
            ],
        )?;
    }
    gateway.tasks.shutdown().await;
    Ok(())
}

async fn queue_image_request(
    host: &Driver,
    guest: &Driver,
    screen: &mut Screen,
    route: Route,
    upload: bool,
    conversation: &str,
) -> Result<u64> {
    let body = "before edit\n\nAttachments:\n[#2] \"example.txt\"";
    let mut files = vec![];
    if upload {
        let paste = crate::attachments::File::paste(b"queued paste sentinel".to_vec(), Some(1))
            .map_err(anyhow::Error::msg)?;
        files.push((8, paste));
    }
    guest
        .tx
        .send(Command::RemoteSend(
            1,
            body.into(),
            files,
            route.clone(),
            PromptDelivery::AfterTurn,
        ))
        .await?;
    let mut accepted = false;
    let mut waiting = None;
    let row = guest
        .until(|event| {
            match event {
                Event::Transcript(1, batch) => {
                    screen.receive(batch);
                }
                Event::Accepted(1, Some(_)) => accepted = true,
                Event::Queue(1, rows) => {
                    waiting = rows.into_iter().find(|row| row.entry.editable())
                }
                Event::Rejected(1, _, why, _) => panic!("queue rejected: {why}"),
                _ => (),
            }
            if accepted { waiting.take() } else { None }
        })
        .await
        .context("waiting for attached queue entry")?;
    assert_eq!(
        row.entry.text, body,
        "queue truncated an attachment example"
    );
    host.tx
        .send(Command::Attach {
            key: 2,
            restore: false,
            bot: false,
            cwd: Default::default(),
            route,
            existing: Some(conversation.into()),
        })
        .await?;
    host.until(|event| matches!(event, Event::Control(2, false)).then_some(()))
        .await?;
    host.tx.send(Command::TakeControl(2)).await?;
    host.until(|event| matches!(event, Event::Control(2, true)).then_some(()))
        .await?;
    let local = host
        .until(|event| match event {
            Event::Queue(2, rows) => rows.into_iter().find(|item| item.entry.id == row.entry.id),
            _ => None,
        })
        .await
        .context("host queue after takeover")?;
    let revision = local.entry.text.replacen("before edit", "host revision", 1);
    host.tx
        .send(Command::Edit(2, local, revision.clone()))
        .await?;
    let saved = host
        .until(|event| match event {
            Event::Edited(2, result) => Some(result),
            _ => None,
        })
        .await?
        .map_err(anyhow::Error::msg)?;
    assert_eq!(saved, revision);
    let observed = guest
        .until(|event| match event {
            Event::Queue(1, rows) => rows
                .into_iter()
                .find(|item| item.entry.text.starts_with("host revision")),
            Event::Transcript(1, batch) => {
                screen.receive(batch);
                None
            }
            _ => None,
        })
        .await
        .context("visitor observing host edit")?;
    let visible = body.replace("before edit", "host revision");
    assert_eq!(
        observed.entry.text, visible,
        "host edit changed the literal appendix"
    );
    guest.tx.send(Command::TakeControl(1)).await?;
    let mut decision = None;
    let mut waiting = None;
    let (decision, row) = guest
        .until(|event| {
            match event {
                Event::Decision(1, Some((id, _))) => decision = Some(id),
                Event::Queue(1, rows) => {
                    waiting = rows.into_iter().find(|item| item.entry.id == row.entry.id)
                }
                Event::Transcript(1, batch) => {
                    screen.receive(batch);
                }
                _ => (),
            }
            decision.zip(waiting.clone())
        })
        .await
        .context("visitor regained pending decision and queue")?;
    assert_eq!(row.entry.text, visible);
    host.tx.send(Command::Detach(2)).await?;
    let replacement = edited_body(upload);
    guest
        .tx
        .send(Command::Edit(1, row, replacement.clone()))
        .await?;
    let edited = guest
        .until(|event| match event {
            Event::Edited(1, result) => Some(result),
            Event::Transcript(1, batch) => {
                screen.receive(batch);
                None
            }
            _ => None,
        })
        .await?
        .map_err(anyhow::Error::msg)?;
    assert_eq!(edited, replacement);
    Ok(decision)
}

fn answer(item: &Item, expected: &str) -> bool {
    matches!(item, Item::Answer(a) if !a.unfinished && a.text == expected)
}

fn gallery(items: &[Item]) -> Option<Occurrence> {
    items.iter().find_map(|item| match item {
        Item::Tool {
            label,
            detail,
            snapshot: None,
            ..
        } if label == "Image" && detail.succeeded && item.read_images().is_empty() => {
            detail.remote.clone()
        }
        _ => None,
    })
}
