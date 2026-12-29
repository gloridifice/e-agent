use super::*;
use crate::{
    shared_session::BranchLaunch,
    storage::{Binding, BindingId, Record, RecordContent, RecordId, RunId, Store},
};
use e_runtime::{
    lan::{
        streams::{call, session},
        Identity,
    },
    prompt_queue::PromptDelivery,
    remote_resources::{Occurrence, ResourceKind, UploadKind, UploadSource},
    session_client::{remote::Open, Intent, RequestKey, SendError, SessionClient},
    shared_session::{Action, Route, ServerMessage, ToolFacts, ToolKind, ToolStatus, Update},
    tool_observation::Operation,
    BackendId,
};

fn private_root() -> Result<tempfile::TempDir> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(std::env::temp_dir().canonicalize()?)?)
    }
    #[cfg(windows)]
    Ok(tempfile::tempdir()?)
}

#[tokio::test]
async fn activity_stream_requires_current_mount_and_only_exposes_live_members() -> Result<()> {
    use crate::shared_session::activity::Publisher;
    use e_runtime::{
        lan::visit::Transport,
        session_activity::{Activity, Mount},
    };
    let root = private_root()?;
    let guest_root = private_root()?;
    let host = Identity::load_or_create(root.path())?;
    let guest = Identity::load_or_create(guest_root.path())?;
    let listener = host.listen("127.0.0.1:0".parse()?)?;
    let addr = listener.local_addr()?;
    let (server, client) = tokio::join!(
        async { listener.accept().await.unwrap().await },
        guest.connect(addr, host.fingerprint())
    );
    let server = server?;
    let client = client?;
    let state = root.path().join("state");
    let store = Store::open(Some(state.clone())).await?;
    let path = root.path().join("project");
    std::fs::create_dir(&path)?;
    let id = ConversationId::random()?;
    let _lease = store
        .create(id.clone(), path.clone(), "not for publication".into())
        .await?;
    let catalog = HostCatalog::open(Some(state), root.path().join("config.toml")).await?;
    let workspace = catalog.register(path.clone()).await?;
    let sibling_path = root.path().join("sibling");
    std::fs::create_dir(&sibling_path)?;
    let sibling = catalog.register(sibling_path).await?;
    let service = Service::new(store);
    let link = Link::new(service.clone(), catalog.clone(), "visitor")?;
    let serving = link.clone();
    let handler = tokio::spawn(async move { serving.run(&server).await });
    let transport = Transport::from(&client);
    let mounts = [Mount {
        workspace: workspace.clone(),
        revision: 0,
    }];
    let wait = Duration::from_secs(3);
    let mut unmounted = transport.activity(&mounts).await?;
    assert!(timeout(wait, unmounted.next()).await?.is_err());
    assert!(matches!(
        call(
            &client,
            Request::Mount {
                workspace: workspace.clone(),
                revision: 0
            }
        )
        .await?,
        Reply::Ok
    ));
    let publisher = |session| -> Result<Publisher> {
        Ok(Publisher::new(
            service.0.activity.clone(),
            session,
            ConversationId::random()?.as_str().into(),
        ))
    };
    let mut private = publisher(ConversationId::random()?)?;
    private.publish(&path, false, Activity::Working);
    let mut foreign = publisher(ConversationId::random()?)?;
    foreign.publish(root.path(), true, Activity::Working);
    let mut original = publisher(id.clone())?;
    original.publish(&path, true, Activity::Background);
    let mut stream = transport.activity(&mounts).await?;
    let snapshot = timeout(wait, stream.next()).await??;
    assert_eq!(snapshot.sequence, 0);
    assert!(snapshot.valid_for(&mounts));
    assert!(!serde_json::to_string(&snapshot)?.contains("not for publication"));
    let [(key, Some(sample))] = snapshot.changes.as_slice() else {
        anyhow::bail!("expected only the mounted session")
    };
    assert_eq!(key.conversation, id.as_str());
    assert_eq!(sample.state, Activity::Background);
    assert!(service.0.sessions.lock().unwrap().entries.is_empty());
    original.publish(&path, true, Activity::Background);
    let mut replacement = publisher(id.clone())?;
    replacement.publish(&path, true, Activity::Background);
    drop(original);
    let change = timeout(wait, stream.next()).await??;
    assert_eq!(change.sequence, 1);
    assert!(
        matches!(change.changes.as_slice(), [(k, Some(next))] if k == key && next.stream != sample.stream)
    );
    use e_runtime::session_activity::{Decision, Outcome};
    let request = |id: &str, kind| {
        Some(crate::shared_session::activity::Request {
            owner: None,
            task: None,
            id: id.into(),
            kind,
        })
    };
    let hidden = || request("not for publication", Decision::Approval);
    replacement.alerts([hidden(), None], None);
    replacement.publish(&path, true, Activity::Background);
    for revision in 1..=2 {
        replacement.alerts(
            [
                hidden(),
                request(&format!("visitor-{revision}"), Decision::Question),
            ],
            None,
        );
        replacement.publish(&path, true, Activity::Background);
        let update = timeout(wait, stream.next()).await??;
        assert_eq!(update.sequence, revision + 1);
        let [(k, Some(row))] = update.changes.as_slice() else {
            anyhow::bail!("missing decision")
        };
        assert_eq!(key, k);
        assert_eq!(row.decision.unwrap().kind, Decision::Question);
        assert_eq!(row.decision.unwrap().revision.get(), revision);
        assert!(!serde_json::to_string(&update)?.contains("not for publication"));
    }
    replacement.alerts([None, None], Some(Outcome::Failed));
    replacement.publish(&path, true, Activity::Failed);
    let result = timeout(wait, stream.next()).await??;
    assert!(
        matches!(result.changes.as_slice(), [(_, Some(row))] if row.decision.is_none() && row.outcome.is_some_and(|o| o.kind == Outcome::Failed))
    );
    assert!(matches!(
        call(
            &client,
            Request::Mount {
                workspace: sibling.clone(),
                revision: 0
            }
        )
        .await?,
        Reply::Ok
    ));
    // Hold the replacement in membership validation as a sibling retires.
    let mut opened = None;
    let directory = link.request(Request::Directory);
    tokio::pin!(directory);
    crate::host_catalog::tests::while_catalog_busy(&catalog, &workspace, async {
        assert!(futures_util::poll!(&mut directory).is_pending());
        let mut reader = transport.activity(&mounts).await?;
        assert!(timeout(Duration::from_millis(100), reader.next())
            .await
            .is_err());
        assert!(matches!(
            call(
                &client,
                Request::Unmount {
                    workspace: sibling.clone(),
                    revision: 0
                }
            )
            .await?,
            Reply::Unmounted { revision: 1 }
        ));
        opened = Some(reader);
        Ok(())
    })
    .await?;
    assert!(
        matches!(directory.await?, Reply::Directory(rows) if rows.iter().any(|row| row.workspace.id == sibling && row.revision == 1))
    );
    let mut resumed = opened.unwrap();
    let snapshot = timeout(wait, resumed.next()).await??;
    assert_eq!(snapshot.sequence, 0);
    assert!(
        matches!(snapshot.changes.as_slice(), [(k, Some(next))] if k == key && next.state == Activity::Failed)
    );
    // The request can arrive before the previous reader's STOP_SENDING.
    let mut next = transport.activity(&mounts).await?;
    assert!(timeout(Duration::from_millis(100), next.next())
        .await
        .is_err());
    drop(stream);
    let snapshot = timeout(wait, next.next()).await??;
    assert_eq!(snapshot.sequence, 0);
    assert!(
        matches!(snapshot.changes.as_slice(), [(k, Some(next))] if k == key && next.state == Activity::Failed)
    );
    drop(next);
    assert!(matches!(
        call(
            &client,
            Request::Unmount {
                workspace: workspace.clone(),
                revision: 0
            }
        )
        .await?,
        Reply::Unmounted { revision: 1 }
    ));
    let removed = timeout(wait, resumed.next()).await??;
    assert!(matches!(removed.changes.as_slice(), [(k, None)] if k == key));
    assert!(matches!(
        call(
            &client,
            Request::Mount {
                workspace,
                revision: 1
            }
        )
        .await?,
        Reply::Ok
    ));
    drop(resumed);
    let mut stale = transport.activity(&mounts).await?;
    assert!(timeout(wait, stale.next()).await?.is_err());
    client.close(0u32.into(), b"done");
    handler.await?;
    Ok(())
}

#[tokio::test]
async fn admitted_streams_cannot_bypass_mount_or_directory_membership() -> Result<()> {
    let root = private_root()?;
    let visitor = private_root()?;
    let host = Identity::load_or_create(root.path())?;
    let guest = Identity::load_or_create(visitor.path())?;
    let listener = host.listen("127.0.0.1:0".parse()?)?;
    let addr = listener.local_addr()?;
    let connect = async |link: &Arc<Link>| -> Result<_> {
        let (server, client) = tokio::join!(
            async { listener.accept().await.unwrap().await },
            guest.connect(addr, host.fingerprint())
        );
        let server = server?;
        let link = link.clone();
        Ok((
            client?,
            tokio::spawn(async move { link.run(&server).await }),
        ))
    };
    let state = root.path().join("state");
    let store = Store::open(Some(state.clone())).await?;
    let workspace = root.path().join("project");
    let foreign = root.path().join("other");
    std::fs::create_dir(&workspace)?;
    std::fs::create_dir(&foreign)?;
    let git = |args: &[&str]| -> Result<()> {
        let result = e_runtime::host_catalog::Branch::command(&workspace)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .output()?;
        ensure!(result.status.success(), "git fixture failed: {args:?}");
        Ok(())
    };
    git(&["init", "-b", "upstream"])?;
    std::fs::write(workspace.join("tracked"), "original")?;
    git(&["add", "tracked"])?;
    git(&["commit", "-m", "base"])?;
    git(&["branch", "--track", "work", "upstream"])?;
    git(&["commit", "--allow-empty", "-m", "behind"])?;
    git(&["switch", "work"])?;
    for name in ["one", "two"] {
        git(&["commit", "--allow-empty", "-m", name])?;
    }
    std::fs::write(workspace.join("tracked"), "modified")?;
    let hidden = ConversationId::random()?;
    store
        .create(hidden.clone(), foreign.clone(), "private".into())
        .await?;
    let catalog = HostCatalog::open(Some(state), root.path().join("config.toml")).await?;
    let id = catalog.register(workspace.clone()).await?;
    let service = Service::new(store);
    let link = Link::new(service.clone(), catalog.clone(), "admitted")?;
    let (client, handler) = connect(&link).await?;
    let branch = |revision| Request::Branch {
        workspace: id.clone(),
        revision,
    };
    let list = |revision| Request::Conversations {
        workspace: id.clone(),
        revision,
        before: None,
    };
    let Reply::Directory(items) = call(&client, Request::Directory).await? else {
        anyhow::bail!("missing directory");
    };
    assert_eq!(items.len(), 2);
    let revision = items
        .iter()
        .find(|row| row.workspace.id == id)
        .unwrap()
        .revision;
    assert!(matches!(
        call(&client, branch(revision)).await?,
        Reply::Unavailable
    ));
    assert!(matches!(
        call(&client, list(revision)).await?,
        Reply::Unavailable
    ));
    assert!(matches!(
        call(
            &client,
            Request::Mount {
                workspace: id.clone(),
                revision
            }
        )
        .await?,
        Reply::Ok
    ));
    assert!(
        matches!(call(&client, list(revision)).await?, Reply::Conversations(page) if page.conversations.is_empty())
    );
    let Reply::Branch(Some(status)) = call(&client, branch(revision)).await? else {
        anyhow::bail!("missing checkout status")
    };
    assert_eq!(
        (
            status.name.as_str(),
            status.dirty,
            status.behind,
            status.ahead
        ),
        ("work", true, 1, 2)
    );
    let observe = |conversation: String, revision| Open::Observe {
        workspace: id.0.clone(),
        revision,
        conversation,
        cursor: None,
    };
    assert!(session(&client)
        .await?
        .attach(observe(hidden.as_str().into(), revision))
        .await
        .is_err());
    let create = Open::Create {
        workspace: id.0.clone(),
        revision,
        route: Route {
            backend: BackendId::Pi,
            model: None,
        },
    };
    let (mut subscription, attached) = session(&client).await?.attach(create).await?;
    assert!(attached.control.controller);
    let other = items.iter().find(|row| row.workspace.id != id).unwrap();
    let other_root = &other.workspace.id;
    assert!(matches!(
        call(
            &client,
            Request::Mount {
                workspace: other_root.clone(),
                revision: other.revision,
            }
        )
        .await?,
        Reply::Ok
    ));
    crate::host_catalog::tests::while_catalog_busy(&catalog, other_root, async {
        let deadline = Instant::now() + Duration::from_millis(3500);
        while let Ok(event) = tokio::time::timeout_at(deadline, subscription.next()).await {
            let event = event.context("catalog saturation dropped an unrelated subscription")?;
            if let ServerMessage::Update {
                update: Update::Control(control),
                ..
            } = &event.message
            {
                assert!(control.controller);
                assert_eq!(control.generation, attached.control.generation);
            }
            subscription.commit(event.token)?;
        }
        Ok(())
    })
    .await?;
    assert!(
        matches!(
            call(&client, list(revision)).await?,
            Reply::Conversations(_)
        ),
        "catalog saturation retired an unrelated mount"
    );
    std::fs::write(workspace.join("tracked"), "original")?;
    git(&["add", "tracked"])?;
    std::fs::write(workspace.join("untracked"), "untracked")?;
    assert!(matches!(call(&client, branch(revision)).await?, Reply::Branch(Some(b)) if !b.dirty));
    assert!(matches!(
        call(
            &client,
            Request::Branch {
                workspace: other_root.clone(),
                revision: other.revision
            }
        )
        .await?,
        Reply::Branch(None)
    ));
    let other_list = || Request::Conversations {
        workspace: other_root.clone(),
        revision: other.revision,
        before: None,
    };
    assert!(matches!(
        call(&client, other_list()).await?,
        Reply::Conversations(_)
    ));
    let moved = root.path().join("other-moved");
    std::fs::rename(&foreign, &moved)?;
    assert!(matches!(
        call(&client, other_list()).await?,
        Reply::Unavailable
    ));
    std::fs::rename(moved, &foreign)?;
    assert!(matches!(
        call(&client, other_list()).await?,
        Reply::Unavailable
    ));
    assert!(matches!(
        call(&client, list(revision)).await?,
        Reply::Conversations(_)
    ));
    let stop = subscription
        .request(Intent::Act(Action::StopAll))
        .await
        .unwrap();
    assert!(
        reply(&mut subscription, stop, None).await?,
        "unrelated mount lost control"
    );
    let file = visitor.path().join("client-only.txt");
    std::fs::write(&file, b"visitor bytes")?;
    let files = || vec![(7, UploadKind::Text, UploadSource::File(file.clone()))];
    let send = |text: &str| {
        Intent::Act(Action::Submit {
            text: text.into(),
            route: Route {
                backend: BackendId::Pi,
                model: None,
            },
            delivery: PromptDelivery::AfterTurn,
        })
    };
    // A provisional conversation must be able to stage files, but a rejected
    // submission must not promote even a fully verified body.
    let key = subscription
        .request_files(
            &client,
            &id.0,
            send("/not-an-ordinary-prompt"),
            files(),
            || true,
        )
        .await
        .unwrap();
    assert!(!reply(&mut subscription, key, None).await?);
    let private = service.0.store.root.join("remote-resources");
    let attachments = |chat: &str| -> Result<Vec<_>> {
        Ok(std::fs::read_dir(private.join(chat))?
            .filter_map(|item| item.ok())
            .filter(|item| {
                item.file_name()
                    .to_string_lossy()
                    .starts_with("attachment-")
            })
            .map(|item| item.path())
            .collect())
    };
    assert!(attachments(&attached.conversation)?.is_empty());

    let saved = ConversationId::random()?;
    let lease = service
        .0
        .store
        .create(saved.clone(), workspace.clone(), "tool history".into())
        .await?;
    let binding = BindingId::random()?;
    lease
        .add_binding(Binding {
            id: binding.clone(),
            agent_instance: "pi".into(),
            compatibility: "test".into(),
            native: None,
        })
        .await?;
    lease
        .activate(None, binding.clone(), RecordId::random()?)
        .await?;
    let photo = workspace.join("photo.png");
    image::DynamicImage::new_rgb8(512, 128).save(&photo)?;
    let call_id = RecordId::random()?;
    let resources = crate::remote_resources::ConversationResources::open(&lease).await?;
    resources
        .publish_image(call_id.as_str(), photo.clone())
        .await?;
    drop(resources);
    std::fs::write(&photo, b"not the original")?;
    let snapshot = e_runtime::tool_snapshot::ToolSnapshot {
        conversation: saved.as_str().to_owned(),
        call: Some(call_id.as_str().to_owned()),
        raw_call: None,
        result: None,
    };
    let record = |preview| -> Result<Record> {
        Ok(Record {
            id: RecordId::random()?,
            binding: binding.clone(),
            run: Some(RunId::random()?),
            native_item: None,
            attachments: vec![],
            content: RecordContent::ToolSummary {
                tool: "Read".into(),
                summary: "private output".into(),
                preview,
                facts: ToolFacts {
                    operation: Some(Operation::Read),
                    kind: ToolKind::File,
                    status: ToolStatus::Completed,
                    operand: Some("photo.png".into()),
                    shell: None,
                },
            },
        })
    };
    use e_runtime::{
        agent::ActivityState,
        tool_observation::{Shell, ToolCall, ToolResult},
        tool_snapshot,
    };
    let mut command = record(None)?;
    let command_call = RecordId::random()?;
    let result = RecordId::random()?;
    let fact = ToolCall::command(Shell::Bash, Some("printf pages"), None)
        .invoke("older", ActivityState::Running)
        .fact();
    tool_snapshot::write(
        &service.0.store.root,
        saved.as_str(),
        command_call.as_str(),
        &fact,
    )?;
    let output = ToolResult {
        output: Some("older failure detail".into()),
        ..Default::default()
    };
    tool_snapshot::write(
        &service.0.store.root,
        saved.as_str(),
        result.as_str(),
        &output.project("older".into(), ActivityState::Failure, false),
    )?;
    command.content = RecordContent::ToolSummary {
        tool: "Command".into(),
        summary: "Failed".into(),
        preview: Some((
            "bash".into(),
            Box::new(tool_snapshot::ToolSnapshot {
                call: Some(command_call.as_str().into()),
                result: Some(result.as_str().into()),
                ..snapshot.clone()
            }),
        )),
        facts: ToolFacts {
            operation: Some(Operation::Command),
            kind: ToolKind::Command,
            status: ToolStatus::Failed,
            ..Default::default()
        },
    };
    let older = lease.append(command).await?.sequence();
    for _ in 0..130 {
        lease.append(record(None)?).await?;
    }
    let sequence = lease.append(record(None)?).await?.sequence();
    let published = lease
        .append(record(Some(("read".into(), Box::new(snapshot))))?)
        .await?
        .sequence();
    drop(lease);
    // Hold startup before dispatch so the queue is cancellable across a transport loss.
    #[cfg(windows)]
    let worker = {
        let path = root.path().join("pending.cmd");
        std::fs::write(
            &path,
            "@echo off\r\n:read\r\nset /p line= || exit /b\r\ngoto read\r\n",
        )?;
        path
    };
    #[cfg(unix)]
    let worker = {
        use std::os::unix::fs::PermissionsExt;
        let path = root.path().join("pending");
        std::fs::write(&path, "#!/bin/sh\nexec /bin/cat >/dev/null\n")?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
        path
    };
    service.0.start_branch(
        saved.clone(),
        BranchLaunch {
            executable: Some((BackendId::Pi, worker)),
            ..Default::default()
        },
    )?;
    let (mut other, opened) = session(&client)
        .await?
        .attach(observe(saved.as_str().into(), revision))
        .await?;
    let stream = other.remote_stream(&client, &id.0)?;
    let preview = async |client: &Connection, session| {
        streams::download(
            client,
            session,
            Occurrence::History(sequence),
            ResourceKind::Preview,
        )
        .await
    };
    let earlier = async || {
        streams::download(
            &client,
            stream,
            Occurrence::History(older),
            ResourceKind::Preview,
        )
        .await
    };
    assert!(earlier().await.is_err(), "undelivered page was readable");
    while other.can_page() {
        other.older().await?;
        loop {
            let delivery = timeout(Duration::from_secs(3), other.next()).await??;
            other.commit(delivery.token)?;
            if matches!(delivery.message, ServerMessage::History { .. }) {
                break;
            }
        }
    }
    let (_, detail) = earlier().await?;
    let detail = String::from_utf8(detail)?;
    assert!(detail.contains("printf pages") && detail.contains("older failure detail"));
    let (_, bytes) = preview(&client, stream)
        .await
        .context("paged history evicted a visible preview")?;
    let text = String::from_utf8(bytes)?;
    assert!(text.contains("photo.png") && !text.contains("private output"));
    assert!(
        preview(&client, subscription.remote_stream(&client, &id.0)?)
            .await
            .is_err()
    );
    assert!(streams::download(
        &client,
        stream,
        Occurrence::History(sequence),
        ResourceKind::ImagePng
    )
    .await
    .is_err());
    for (kind, width) in [
        (ResourceKind::ThumbnailPng, 256),
        (ResourceKind::ImagePng, 512),
    ] {
        let (_, bytes) =
            streams::download(&client, stream, Occurrence::History(published), kind).await?;
        assert_eq!(image::load_from_memory(&bytes)?.width(), width);
    }
    let history = opened.page.context("missing history")?;
    assert!(history.entries.iter().any(|entry| entry.sequence == published && matches!(
        &entry.fact, e_runtime::shared_session::HistoryFact::Tool { tool, .. } if tool == "Image"
    )));
    let key = other.request(Intent::TakeControl).await.unwrap();
    assert!(reply(&mut other, key, None).await?);
    let staged = other
        .stage_files((&client).into(), &id.0, send("stale"), files())
        .await?;
    assert_eq!(attachments(saved.as_str())?.len(), 1);
    let key = other.request(Intent::TakeControl).await.unwrap();
    assert!(reply(&mut other, key, None).await?);
    assert!(matches!(
        other.commit_files(staged).await,
        Err(SendError::Unsent(_))
    ));
    assert!(
        attachments(saved.as_str())?.is_empty(),
        "abandoned batch survived a control change"
    );
    let key = other.request(send("check this")).await.unwrap();
    assert!(reply(&mut other, key, Some("check this")).await?);
    // Lose the reply after the host has admitted a second prompt.
    other
        .request_files(
            &client,
            &id.0,
            send("once only"),
            vec![(
                7,
                UploadKind::Text,
                UploadSource::Bytes(b"visitor bytes".as_slice().into()),
            )],
            || true,
        )
        .await
        .unwrap();
    let queued = queue_pair(&mut other).await?;
    let accepted = attachments(saved.as_str())?;
    assert_eq!(accepted.len(), 1);
    assert_eq!(std::fs::read(&accepted[0])?, b"visitor bytes");

    let mut point = other.resume_point();
    point.require_snapshot();
    client.close(1u32.into(), b"transport lost");
    assert!(!handler.await?);
    let (client, handler) = connect(&link).await?;
    let (mut subscription, restored) = session(&client)
        .await?
        .resume(id.0.clone(), revision, &point)
        .await?;
    assert!(restored.control.controller);
    assert_eq!(queue_pair(&mut subscription).await?, queued);
    let stream = subscription.remote_stream(&client, &id.0)?;
    preview(&client, stream).await?;

    let edit = || {
        Intent::Act(Action::EditQueuedPrompt {
            submission: queued[1],
            expected: "once only".into(),
            text: "updated body".into(),
        })
    };
    let key = subscription.request(edit()).await.unwrap();
    let mut updated = false;
    loop {
        let delivery = timeout(Duration::from_secs(4), subscription.next()).await??;
        subscription.commit(delivery.token)?;
        match delivery.message {
            ServerMessage::Update {
                update: Update::Submissions(queue),
                ..
            } => {
                updated = queue
                    .iter()
                    .any(|entry| entry.id == queued[1] && entry.text == "updated body");
            }
            ServerMessage::Reply { error, .. } if delivery.request.as_ref() == Some(&key) => {
                assert_eq!(error, None, "editing a waiting attachment failed");
                assert!(updated);
                break;
            }
            _ => (),
        }
    }
    let stale = subscription.request(edit()).await.unwrap();
    assert!(!reply(&mut subscription, stale, None).await?);
    let remove = |expected: &str| {
        Intent::Act(Action::RemoveQueuedPrompt {
            submission: queued[1],
            expected: expected.into(),
        })
    };
    let stale = subscription.request(remove("once only")).await.unwrap();
    assert!(!reply(&mut subscription, stale, None).await?);
    let remove = subscription.request(remove("updated body")).await.unwrap();
    assert!(reply(&mut subscription, remove, Some("check this")).await?);
    let key = subscription.request(send("another prompt")).await.unwrap();
    let upload_id = key.id() + 1;
    assert!(reply(&mut subscription, key, Some("check this")).await?);
    // Leave a second body outstanding while stopping both queued prompts.
    let (mut slow, _response) = client.open_bi().await?;
    let request = streams::TransferRequest::Upload {
        session: stream,
        id: upload_id,
        generation: restored.control.generation,
        binding: restored.binding,
        count: 2,
    };
    use sha2::{Digest, Sha256};
    let meta = e_runtime::remote_resources::Upload {
        index: 1,
        kind: UploadKind::Text,
        length: 3,
        sha256: Sha256::digest(b"one").into(),
    };
    slow.write_all(&[3]).await?;
    for header in [serde_json::to_vec(&request)?, serde_json::to_vec(&meta)?] {
        slow.write_all(&(header.len() as u16).to_be_bytes()).await?;
        slow.write_all(&header).await?;
    }
    slow.write_all(b"one").await?;
    timeout(Duration::from_secs(5), async {
        while attachments(saved.as_str())?.len() < 2 {
            assert!(matches!(call(&client, Request::Ping).await?, Reply::Ok));
        }
        let key = subscription
            .request(Intent::Act(Action::StopAll))
            .await
            .unwrap();
        let mut cleared = false;
        loop {
            let delivery = subscription.next().await?;
            subscription.commit(delivery.token)?;
            match delivery.message {
                ServerMessage::Update {
                    update: Update::Submissions(queue),
                    ..
                } => {
                    assert!(queue.len() <= 2);
                    cleared = queue.is_empty();
                }
                ServerMessage::Reply { error, .. } if delivery.request.as_ref() == Some(&key) => {
                    assert_eq!(error, None);
                    assert!(cleared);
                    break;
                }
                _ => (),
            }
        }
        assert!(slow.stopped().await?.is_some());
        while attachments(saved.as_str())?.len() > 1 {
            assert!(matches!(call(&client, Request::Ping).await?, Reply::Ok));
        }
        assert_eq!(attachments(saved.as_str())?, accepted);
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    assert!(matches!(
        call(
            &client,
            Request::Unmount {
                workspace: id.clone(), revision
            }
        )
        .await?,
        Reply::Unmounted { revision: next } if next > revision
    ));
    timeout(Duration::from_secs(3), async {
        while let Ok(event) = subscription.next().await {
            subscription.commit(event.token).unwrap();
        }
    })
    .await?;
    assert!(session(&client)
        .await?
        .attach(observe(restored.conversation, revision))
        .await
        .is_err());
    assert!(preview(&client, stream).await.is_err());
    let current = async || -> Result<u64> {
        let Reply::Directory(rows) = call(&client, Request::Directory).await? else {
            anyhow::bail!("missing directory")
        };
        Ok(rows
            .into_iter()
            .find(|r| r.workspace.id == id)
            .context("workspace missing")?
            .revision)
    };
    let mount = async |revision| -> Result<()> {
        assert!(matches!(
            call(
                &client,
                Request::Mount {
                    workspace: id.clone(),
                    revision
                }
            )
            .await?,
            Reply::Ok
        ));
        Ok(())
    };
    let previous = current().await?;
    mount(previous).await?;
    let moved = root.path().join("temporarily-moved");
    std::fs::rename(&workspace, &moved)?;
    assert!(matches!(
        call(&client, list(previous)).await?,
        Reply::Unavailable
    ));
    std::fs::rename(&moved, &workspace)?;
    assert!(
        matches!(call(&client, list(previous)).await?, Reply::Unavailable),
        "a failed scoped read left the mount reusable"
    );
    let previous = current().await?;
    mount(previous).await?;
    let (mut opened, _) = session(&client)
        .await?
        .attach(observe(saved.as_str().into(), previous))
        .await?;
    std::fs::rename(&workspace, &moved)?;
    timeout(Duration::from_secs(6), async {
        while let Ok(event) = opened.next().await {
            opened.commit(event.token).unwrap();
        }
    })
    .await?;
    std::fs::rename(moved, &workspace)?;
    let renewed = current().await?;
    assert_ne!(
        renewed, previous,
        "expired scope still advertised as mounted"
    );
    mount(renewed).await?;
    assert!(matches!(
        call(&client, list(previous)).await?,
        Reply::Unavailable
    ));
    assert!(session(&client)
        .await?
        .attach(observe(saved.as_str().into(), previous))
        .await
        .is_err());
    assert!(
        matches!(call(&client, Request::Unmount { workspace: id.clone(), revision: previous }).await?, Reply::Unmounted { revision } if revision == renewed)
            && matches!(call(&client, branch(previous)).await?, Reply::Unavailable)
    );
    session(&client)
        .await?
        .attach(observe(saved.as_str().into(), renewed))
        .await?;
    catalog.set_shared(&id, false).await?;
    assert!(matches!(
        call(
            &client,
            Request::Mount {
                workspace: id,
                revision: renewed
            }
        )
        .await?,
        Reply::Unavailable
    ));
    client.close(0u32.into(), b"test complete");
    assert!(!handler.await?);
    link.close().await;
    drop(link);
    service.shutdown().await;
    Ok(())
}

async fn queue_pair(client: &mut SessionClient) -> Result<[u64; 2]> {
    timeout(Duration::from_secs(4), async {
        loop {
            let delivery = client.next().await?;
            client.commit(delivery.token)?;
            match delivery.message {
                ServerMessage::Update {
                    update: Update::Submissions(queue),
                    ..
                } if queue.len() >= 2 => {
                    assert_eq!(queue.len(), 2);
                    assert_eq!(queue[0].text, "check this");
                    assert_eq!(queue[1].text, "once only");
                    return Ok([queue[0].id, queue[1].id]);
                }
                ServerMessage::Reply { error, .. } => {
                    anyhow::bail!("unexpected prompt reply: {error:?}")
                }
                _ => (),
            }
        }
    })
    .await?
}

async fn reply(
    client: &mut SessionClient,
    key: RequestKey,
    expected: Option<&str>,
) -> Result<bool> {
    timeout(Duration::from_secs(4), async {
        let mut projected = None;
        loop {
            let delivery = client.next().await?;
            client.commit(delivery.token)?;
            match delivery.message {
                ServerMessage::Update {
                    update: Update::Submissions(queue),
                    ..
                } if !queue.is_empty() => projected = Some(queue[0].text.clone()),
                ServerMessage::Reply { error, .. } if delivery.request.as_ref() == Some(&key) => {
                    assert_eq!(projected.as_deref(), expected);
                    return Ok(error.is_none());
                }
                _ => (),
            }
        }
    })
    .await?
}
