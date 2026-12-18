use super::*;
use e_client::devices::{DeviceCommand as Device, Devices};
use e_runtime::remote::HostCommand as Host;

struct Driver {
    tx: Commands,
    events: Events,
    task: tokio::task::JoinHandle<Result<()>>,
}

impl Driver {
    fn start(root: PathBuf) -> Self {
        let (tx, commands) = bounded(8);
        let (out, events) = bounded(32);
        let task = tokio::spawn(run(root, Preferences::default(), commands, out, None));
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
                    Event::Error(_, error) | Event::Disconnected(_, error) => bail!(error),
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

#[tokio::test]
async fn remote_history_stays_on_host_across_desktop_takeover_and_restart() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let host_root = tmp.path().join("host");
    let visitor_root = tmp.path().join("visitor");
    let cwd = tmp.path().join("shared");
    std::fs::create_dir(&cwd)?;
    std::fs::write(cwd.join("host-only.txt"), "not part of a completion")?;
    let store = Store::open(Some(host_root.clone())).await?;
    let id = ConversationId::random()?;
    let conversation = store.create(id.clone(), cwd, "A-only title".into()).await?;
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
    conversation
        .append(Record {
            id: RecordId::random()?,
            binding,
            run: Some(storage::RunId::random()?),
            native_item: None,
            attachments: vec![],
            content: RecordContent::ToolSummary {
                tool: "Read".into(),
                summary: "raw secret output".into(),
                preview: None,
                facts: ToolFacts {
                    operation: Some(Operation::Read),
                    kind: ToolKind::File,
                    status: ToolStatus::Completed,
                    operand: Some("example.txt".into()),
                    shell: None,
                },
            },
        })
        .await?;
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
    host.send(Device::Host(Host::Start {
        address: "127.0.0.1:0".parse()?,
        name: "A".into(),
    }))
    .await?;
    let started = host.devices(|d| d.host.listening.is_some()).await?.host;
    host.send(Device::Host(Host::Issue { password: None }))
        .await?;
    let code = host
        .until(|event| match event {
            Event::PairingCode(code) => Some(code),
            _ => None,
        })
        .await?;
    let guest = Driver::start(visitor_root.clone());
    guest
        .send(Device::Connect {
            address: started.listening.unwrap(),
            fingerprint: started.identity.unwrap().fingerprint,
            password: Some(code),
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
    assert!(devices.projects.is_empty());
    let node = &devices.outgoing[0];
    let key = e_client::directory::WorkspaceKey {
        server: node.server.clone(),
        workspace: node.available[0].id.0.clone(),
    };
    guest.send(Device::Attach(key.clone())).await?;
    guest.devices(|d| !d.projects.is_empty()).await?;
    host.close().await?;
    handler.await??;
    guest
        .tx
        .send(Command::RemoteList(key.clone(), None))
        .await?;
    let (page, _) = guest
        .until(|event| match event {
            Event::RemoteList { result, .. } => Some(result),
            _ => None,
        })
        .await?
        .map_err(anyhow::Error::msg)?;
    assert_eq!(page.conversations[0].id, id.as_str());
    guest
        .tx
        .send(Command::RemoteAttach {
            key: 1,
            workspace: key.clone(),
            route: Route {
                backend: BackendId::Codex,
                model: None,
            },
            existing: Some(id.as_str().into()),
        })
        .await?;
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
    let preview = String::from_utf8(preview)?;
    assert!(preview.contains("example.txt") && !preview.contains("raw secret output"));
    assert!(
        media
            .read(occurrence.clone(), ResourceKind::ImagePng)
            .await
            .is_none()
    );
    guest.tx.send(Command::TakeControl(1)).await?;
    guest
        .until(|event| matches!(event, Event::Control(1, true)).then_some(()))
        .await?;
    guest.send(Device::Disconnect(key.server.clone())).await?;
    guest
        .devices(|d| {
            d.projects
                .iter()
                .any(|p| p.path.is_none() && !p.reconnecting)
        })
        .await?;
    guest.close().await?;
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
    assert!(
        !std::fs::read_to_string(visitor_root.join("remote-workspaces-v1.json"))?
            .contains(id.as_str())
    );
    restarted.close().await
}
