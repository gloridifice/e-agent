use super::*;
use e_client::devices::{DeviceCommand as Device, Devices};
use e_runtime::remote::HostCommand as Host;

mod activity;
mod native;
#[path = "../../../../e-agent/tests/support/visitor_service.rs"]
mod visitor_service;

struct Driver {
    tx: Commands,
    events: Events,
    task: tokio::task::JoinHandle<Result<()>>,
}

impl Driver {
    fn start(root: PathBuf) -> Self {
        let (tx, commands) = bounded(8);
        let (out, events) = bounded(32);
        let task = tokio::spawn(run(
            root,
            Preferences::default(),
            commands,
            out,
            None,
            false,
        ));
        Self { tx, events, task }
    }

    async fn send(&self, command: Device) -> Result<()> {
        self.tx.send(Command::Device(command)).await?;
        Ok(())
    }

    async fn until<T>(&self, mut select: impl FnMut(Event) -> Option<T>) -> Result<T> {
        timeout(Duration::from_secs(12), async {
            loop {
                match self.events.recv().await? {
                    Event::Notification(n) => bail!(n.text),
                    Event::Disconnected(_, error) => bail!(error),
                    event => {
                        if let Some(data) = select(event) {
                            return Ok(data);
                        }
                    }
                }
            }
        })
        .await?
    }

    async fn devices(&self, ready: impl Fn(&Devices) -> bool) -> Result<Box<Devices>> {
        self.until(|event| match event {
            Event::Devices(state) if ready(&state) => Some(state),
            _ => None,
        })
        .await
    }

    async fn close(self) -> Result<()> {
        drop(self.tx);
        drop(self.events);
        self.task.await?
    }
}

async fn pair(host: &Driver, guest: &Driver) -> Result<Box<Devices>> {
    host.send(Device::Host(Host::Start {
        address: "127.0.0.1:0".parse()?,
        name: "A".into(),
    }))
    .await?;
    let started = host.devices(|d| d.host.listening.is_some()).await?.host;
    host.send(Device::Host(Host::Issue {
        request: 1,
        password: None,
    }))
    .await?;
    let code = host
        .until(|event| match event {
            Event::PairingIssued {
                request: 1,
                code: Some(code),
                ..
            } => Some(code),
            _ => None,
        })
        .await?;
    guest
        .send(Device::Pair {
            request: 1,
            address: started.listening.unwrap(),
            secret: code,
            remember: false,
        })
        .await?;
    let request = host
        .devices(|d| !d.host.pending.is_empty())
        .await?
        .host
        .pending[0]
        .request;
    host.send(Device::Host(Host::Decide {
        request,
        allow: true,
    }))
    .await?;
    let devices = guest
        .devices(|d| d.outgoing.iter().any(|n| n.connected))
        .await?;
    Ok(devices)
}

#[tokio::test]
async fn remote_history_stays_on_host_across_desktop_takeover_and_restart() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let host_root = tmp.path().join("host");
    let visitor_root = tmp.path().join("visitor");
    let cwd = tmp.path().join("shared");
    std::fs::create_dir(&cwd)?;
    let repo = e_runtime::host_catalog::Branch::command(&cwd)
        .env("GIT_CONFIG_GLOBAL", "NUL")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["init", "-b", "inspection-host"])
        .output()?;
    assert!(repo.status.success());
    std::fs::write(cwd.join("host-only.txt"), "not part of a completion")?;
    let store = Store::open(Some(host_root.clone())).await?;
    let id = ConversationId::random()?;
    let conversation = store
        .create(id.clone(), cwd.clone(), "A-only title".into())
        .await?;
    let binding = BindingId::random()?;
    conversation
        .add_binding(storage::Binding {
            id: binding.clone(),
            agent_instance: "codex".into(),
            compatibility: "test".into(),
            native: None,
        })
        .await?;
    conversation
        .activate(None, binding.clone(), RecordId::random()?)
        .await?;
    conversation
        .append(Record {
            id: RecordId::random()?,
            binding: binding.clone(),
            run: Some(storage::RunId::random()?),
            native_item: None,
            content: RecordContent::User {
                text: "host message sentinel".into(),
            },
            attachments: vec![],
        })
        .await?;
    use e_runtime::{
        remote_resources::ResourceKind,
        shared_session::{ToolFacts, ToolKind, ToolStatus},
        tool_observation::Operation,
    };
    let read = |operand: &str, preview| -> Result<Record> {
        Ok(Record {
            id: RecordId::random()?,
            binding: binding.clone(),
            run: Some(storage::RunId::random()?),
            native_item: None,
            attachments: vec![],
            content: RecordContent::ToolSummary {
                tool: "Read".into(),
                summary: "raw secret output".into(),
                preview,
                facts: ToolFacts {
                    operation: Some(Operation::Read),
                    kind: ToolKind::File,
                    status: ToolStatus::Completed,
                    operand: Some(operand.into()),
                    shell: None,
                },
            },
        })
    };
    use e_runtime::{
        agent::ActivityState,
        tool_observation::{Targets, ToolCall, ToolResult},
        tool_snapshot,
    };
    let call_id = RecordId::random()?;
    let result_id = RecordId::random()?;
    let invocation = ToolCall::Read {
        targets: Targets::one(Some("example.txt")),
        view: false,
    }
    .invoke("sample", ActivityState::Running);
    tool_snapshot::write(
        &host_root,
        id.as_str(),
        call_id.as_str(),
        &invocation.fact(),
    )?;
    let result = ToolResult {
        output: Some("captured source line".into()),
        ..Default::default()
    };
    tool_snapshot::write_capture(
        &host_root,
        id.as_str(),
        result_id.as_str(),
        &result.project("sample".into(), ActivityState::Success, false),
        Some(serde_json::json!({"native": "private adapter payload"})),
    )?;
    std::fs::write(cwd.join("example.txt"), "changed on disk")?;
    let capture = tool_snapshot::ToolSnapshot {
        conversation: id.as_str().into(),
        call: Some(call_id.as_str().into()),
        result: Some(result_id.as_str().into()),
        raw_call: None,
    };
    let tool = conversation
        .append(read(
            "example.txt",
            Some(("read".into(), Box::new(capture))),
        )?)
        .await?;
    let photo = cwd.join("host-gallery.png");
    image::DynamicImage::new_rgb8(512, 128).save(&photo)?;
    let call = RecordId::random()?;
    e_server::remote_resources::ConversationResources::open(&conversation)
        .await?
        .publish_image(call.as_str(), photo.clone())
        .await?;
    let snapshot = e_runtime::tool_snapshot::ToolSnapshot {
        conversation: id.as_str().into(),
        call: Some(call.as_str().into()),
        raw_call: None,
        result: None,
    };
    conversation
        .append(read(
            "host-gallery.png",
            Some(("read".into(), Box::new(snapshot))),
        )?)
        .await?;
    std::fs::remove_file(photo)?;
    drop(conversation);
    let service = Service::new(store);
    let mut listener = Endpoint::new(&host_root)?.listen()?;
    let handler = tokio::spawn({
        let service = service.clone();
        async move {
            service
                .serve(listener.accept().await?.negotiate().await?)
                .await
        }
    });
    let host = Driver::start(host_root);
    let visitor = visitor_service::start(&visitor_root).await?;
    let guest = Driver::start(visitor_root.clone());
    let mut hidden: Vec<_> = (0..e_runtime::remote::VISIBILITY_BATCH)
        .map(|i| format!("{i:032x}"))
        .collect();
    hidden.push(id.as_str().to_owned());
    host.send(Device::Visibility(hidden)).await?;
    let devices = pair(&host, &guest).await?;
    assert!(devices.projects.is_empty());
    let node = &devices.outgoing[0];
    let key = e_client::directory::WorkspaceKey {
        server: node.server.clone(),
        workspace: node.available[0].id.0.clone(),
    };
    guest.send(Device::Attach(key.clone())).await?;
    guest
        .devices(|d| d.projects.iter().any(|p| p.path.is_some()))
        .await?;
    let (reply, status) = tokio::sync::oneshot::channel();
    guest
        .tx
        .send(Command::RemoteBranch(key.clone(), reply))
        .await?;
    let branch = timeout(Duration::from_secs(6), status).await??;
    assert_eq!(branch.status.name, "inspection-host");
    let ticket = branch.mount.context("unfenced checkout status")?;
    assert!(ticket.live() && ticket.key() == &key);
    guest
        .tx
        .send(Command::RemoteList(key.clone(), None, 72))
        .await?;
    let (page, _) = guest
        .until(|event| match event {
            Event::RemoteList {
                request: 72,
                result,
                ..
            } => Some(result),
            _ => None,
        })
        .await?
        .map_err(anyhow::Error::msg)?;
    assert_eq!(page.conversations.len(), 1);
    assert!(page.conversations[0].hidden);
    let second_root = tmp.path().join("second-visitor");
    let second_service = visitor_service::start(&second_root).await?;
    let second = Driver::start(second_root.clone());
    pair(&host, &second).await?;
    second.send(Device::Attach(key.clone())).await?;
    second
        .devices(|d| d.projects.iter().any(|p| p.path.is_some()))
        .await?;
    let mut visitor_choice = crate::settings::Visibility::default();
    visitor_choice.set(&key, id.as_str(), false);
    second
        .tx
        .send(Command::RemoteList(key.clone(), None, 74))
        .await?;
    let (other_page, _) = second
        .until(|event| match event {
            Event::RemoteList {
                request: 74,
                result,
                ..
            } => Some(result),
            _ => None,
        })
        .await?
        .map_err(anyhow::Error::msg)?;
    assert_eq!(page, other_page);
    assert!(!visitor_choice.hidden(&key, id.as_str(), page.conversations[0].hidden));
    second.close().await?;
    second_service.close().await;
    check_private(second_root, &[id.as_str(), "A-only title"])?;
    host.send(Device::Visibility(vec![])).await?;
    let attach = |chat| Command::RemoteAttach {
        key: chat,
        workspace: key.clone(),
        route: Route {
            backend: BackendId::Codex,
            model: None,
        },
        existing: Some(id.as_str().into()),
    };
    guest.tx.send(attach(2)).await?;
    let old_media = guest
        .until(|event| match event {
            Event::RemoteMedia(2, media) => Some(media),
            _ => None,
        })
        .await?;
    let old_preview = || {
        old_media.read(
            e_runtime::remote_resources::Occurrence::History(tool.sequence()),
            ResourceKind::Preview,
        )
    };
    assert!(old_preview().await.is_some());
    // An entire exclusion can fit between two directory refreshes. The
    // bookmark survives, but access must go offline until a fresh mount.
    for enabled in [false, true] {
        host.send(Device::Host(Host::Share {
            workspace: node.available[0].id.clone(),
            enabled,
        }))
        .await?;
        host.devices(|d| {
            d.host
                .projects
                .iter()
                .any(|(w, shared)| w.id.0 == key.workspace && *shared == enabled)
        })
        .await?;
    }
    timeout(Duration::from_secs(16), async {
        let (mut offline, mut remounted, mut retired) = (false, false, false);
        while !remounted || !retired {
            match guest.events.recv().await? {
                Event::Disconnected(2, _) => retired = true,
                Event::Notification(n) => bail!(n.text),
                Event::Devices(d) => {
                    let project = d
                        .projects
                        .iter()
                        .find(|p| p.key == key)
                        .context("lost bookmark")?;
                    assert!(!project.reconnecting && d.outgoing[0].connected);
                    if project.path.is_none() {
                        offline = true;
                    } else if offline {
                        remounted = true;
                    }
                }
                _ => (),
            }
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    assert!(old_preview().await.is_none());
    assert!(!ticket.live(), "checkout status survived remount");
    host.close().await?;
    handler.await??;
    guest
        .tx
        .send(Command::RemoteList(key.clone(), None, 73))
        .await?;
    let (page, _) = guest
        .until(|event| match event {
            Event::RemoteList {
                request: 73,
                result,
                ..
            } => Some(result),
            _ => None,
        })
        .await?
        .map_err(anyhow::Error::msg)?;
    assert_eq!(page.conversations[0].id, id.as_str());
    assert!(!page.conversations[0].hidden);
    guest.tx.send(attach(1)).await?;
    let mut screen = Screen::default();
    let mut observing = false;
    guest
        .until(|event| {
            match event {
                Event::Control(1, controller) => observing = !controller,
                Event::Attached(1, session) => assert!(session.cwd.as_os_str().is_empty()),
                Event::Transcript(1, batch) => {
                    screen.receive(batch);
                }
                _ => (),
            }
            (observing
                && screen
                    .items
                    .iter()
                    .any(|row| matches!(row, Item::User(text) if text == "host message sentinel")))
            .then_some(())
        })
        .await?;
    let occurrence = screen
        .items
        .iter()
        .find_map(|item| match item {
            Item::Tool { detail, .. } => detail.remote.clone(),
            _ => None,
        })
        .context("missing remote tool")?;
    let media = guest
        .until(|event| match event {
            Event::RemoteMedia(1, media) => Some(media),
            _ => None,
        })
        .await?;
    assert_eq!(
        media.complete("host-".into()).await.unwrap(),
        ["host-only.txt"]
    );
    assert!(media.complete("../".into()).await.is_none());
    let preview = timeout(
        Duration::from_secs(5),
        media.read(occurrence.clone(), ResourceKind::Preview),
    )
    .await?
    .context("missing preview")?;
    let detail = crate::live::remote_preview(&preview).map_err(anyhow::Error::msg)?;
    assert!(
        detail.raw.contains("captured source line"),
        "{}",
        detail.raw
    );
    assert!(detail.sections.iter().any(|(range, section)| {
        matches!(section, crate::port::Section::Source { path, start: 1 } if path == "example.txt")
            && &detail.raw[range.clone()] == "captured source line"
    }));
    let preview = String::from_utf8(preview)?;
    assert!(preview.contains("example.txt") && !preview.contains("raw secret output"));
    for forbidden in [
        "changed on disk",
        "private adapter payload",
        call_id.as_str(),
        result_id.as_str(),
    ] {
        assert!(!preview.contains(forbidden));
    }
    assert!(
        media
            .read(occurrence.clone(), ResourceKind::ImagePng)
            .await
            .is_none()
    );
    let image = screen
        .items
        .iter()
        .find_map(|item| match item {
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
        .context("missing remote gallery entry")?;
    for (kind, width) in [
        (ResourceKind::ThumbnailPng, 256),
        (ResourceKind::ImagePng, 512),
    ] {
        let bytes = media
            .read(image.clone(), kind)
            .await
            .context("missing saved image")?;
        assert_eq!(image::load_from_memory(&bytes)?.width(), width);
    }
    guest.tx.send(Command::TakeControl(1)).await?;
    guest
        .until(|event| matches!(event, Event::Control(1, true)).then_some(()))
        .await?;
    let attachment = tmp.path().join("vanished.txt");
    std::fs::write(&attachment, "visitor-only file")?;
    let file =
        crate::attachments::File::inspect(attachment.clone(), None).map_err(anyhow::Error::msg)?;
    std::fs::remove_file(attachment)?;
    guest
        .tx
        .send(Command::RemoteSend(
            1,
            "unsent visitor draft".into(),
            vec![(1, file)],
            Route {
                backend: BackendId::Codex,
                model: None,
            },
            PromptDelivery::AfterTurn,
        ))
        .await?;
    let rejected = guest
        .until(|event| match event {
            Event::Rejected(1, text, _, _) => Some(text),
            Event::Accepted(1, _) => panic!("admitted a prompt without its missing attachment"),
            _ => None,
        })
        .await?;
    assert_eq!(rejected, "unsent visitor draft");
    guest.send(Device::Disconnect(key.server.clone())).await?;
    guest
        .devices(|d| {
            d.projects
                .iter()
                .any(|p| p.path.is_none() && !p.reconnecting)
        })
        .await?;
    guest.close().await?;
    visitor.close().await;
    assert!(
        media
            .read(occurrence, ResourceKind::Preview)
            .await
            .is_none()
    );
    service.shutdown().await;
    let restarted = Driver::start(visitor_root.clone());
    let offline = restarted.devices(|d| !d.projects.is_empty()).await?;
    assert_eq!(offline.projects[0].key, key);
    assert!(offline.projects[0].path.is_none() && offline.outgoing[0].available.is_empty());
    restarted.tx.send(Command::List).await?;
    let rows = restarted
        .until(|event| match event {
            Event::Sessions(rows) => Some(rows),
            _ => None,
        })
        .await?;
    assert!(rows.is_empty());
    restarted.close().await?;
    check_private(
        visitor_root,
        &[
            id.as_str(),
            "A-only title",
            "host message sentinel",
            "captured source line",
            "inspection-host",
            "example.txt",
            "host-only.txt",
            "host-gallery.png",
            "unsent visitor draft",
            "vanished.txt",
        ],
    )
}

fn check_private(visitor_root: PathBuf, markers: &[&str]) -> Result<()> {
    let mut directories = vec![visitor_root];
    while let Some(dir) = directories.pop() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                directories.push(entry.path());
                continue;
            }
            let bytes = std::fs::read(entry.path())?;
            assert!(
                !bytes.windows(8).any(|w| w == b"\x89PNG\r\n\x1a\n"),
                "remote image persisted in {:?}",
                entry.path()
            );
            for marker in markers {
                assert!(
                    !bytes
                        .windows(marker.len())
                        .any(|chunk| chunk == marker.as_bytes()),
                    "remote data persisted in {:?}",
                    entry.path()
                );
            }
        }
    }
    Ok(())
}
