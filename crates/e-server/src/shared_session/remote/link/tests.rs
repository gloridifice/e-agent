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
    remote_resources::{Occurrence, ResourceKind, UploadKind},
    session_client::{remote::Open, Intent, RequestKey, SendError, SessionClient},
    shared_session::{Action, Route, ServerMessage, ToolFacts, ToolKind, ToolStatus, Update},
    tool_observation::Operation,
    BackendId,
};

#[tokio::test]
async fn admitted_streams_cannot_bypass_mount_or_directory_membership() -> Result<()> {
    let root = tempfile::tempdir()?;
    let visitor = tempfile::tempdir()?;
    let host = Identity::load_or_create(root.path())?;
    let guest = Identity::load_or_create(visitor.path())?;
    let listener = host.listen("127.0.0.1:0".parse()?)?;
    let addr = listener.local_addr()?;
    let (server, client) = tokio::join!(
        async { listener.accept().await.unwrap().await },
        guest.connect(addr, host.fingerprint())
    );
    let (server, client) = (server?, client?);
    let state = root.path().join("state");
    let store = Store::open(Some(state.clone())).await?;
    let workspace = root.path().join("project");
    let foreign = root.path().join("other");
    std::fs::create_dir(&workspace)?;
    std::fs::create_dir(&foreign)?;
    let hidden = ConversationId::random()?;
    store
        .create(hidden.clone(), foreign, "private".into())
        .await?;
    let catalog = HostCatalog::open(Some(state), root.path().join("config.toml")).await?;
    let id = catalog.register(workspace.clone()).await?;
    let service = Service::new(store);
    let link = Link::new(service.clone(), catalog.clone(), "admitted")?;
    let handler = tokio::spawn({
        let link = link.clone();
        async move { link.run(&server).await }
    });
    let list = || Request::Conversations {
        workspace: id.clone(),
        before: None,
    };
    assert!(
        matches!(call(&client, Request::Directory).await?, Reply::Directory(items) if items.len() == 2)
    );
    assert!(matches!(call(&client, list()).await?, Reply::Unavailable));
    assert!(matches!(
        call(
            &client,
            Request::Mount {
                workspace: id.clone()
            }
        )
        .await?,
        Reply::Ok
    ));
    assert!(
        matches!(call(&client, list()).await?, Reply::Conversations(page) if page.conversations.is_empty())
    );
    let observe = |conversation: String| Open::Observe {
        workspace: id.0.clone(),
        conversation,
        cursor: None,
    };
    assert!(session(&client)
        .await?
        .attach(observe(hidden.as_str().into()))
        .await
        .is_err());
    let create = Open::Create {
        workspace: id.0.clone(),
        route: Route {
            backend: BackendId::Pi,
            model: None,
        },
    };
    let (mut subscription, attached) = session(&client).await?.attach(create).await?;
    assert!(attached.control.controller);
    let file = visitor.path().join("client-only.txt");
    std::fs::write(&file, b"visitor bytes")?;
    let files = || vec![(7, UploadKind::Text, file.clone())];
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
    let next_id = key.id() + 1;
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

    // Hold the second body open. A controller command must finish and cancel
    // the first staged file without waiting for either upload deadline.
    let (mut slow, _response) = client.open_bi().await?;
    let request = streams::TransferRequest::Upload {
        session: subscription.remote_stream(&client, &id.0)?,
        id: next_id,
        generation: attached.control.generation,
        binding: attached.binding,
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
    timeout(Duration::from_secs(4), async {
        while attachments(&attached.conversation)?.is_empty() {
            assert!(matches!(call(&client, Request::Ping).await?, Reply::Ok));
        }
        let key = subscription.request(Intent::TakeControl).await.unwrap();
        assert!(reply(&mut subscription, key, None).await?);
        assert!(slow.stopped().await?.is_some());
        // A filesystem write already on a blocking worker may still be unwinding.
        while !attachments(&attached.conversation)?.is_empty() {
            assert!(matches!(call(&client, Request::Ping).await?, Reply::Ok));
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;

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
    let sequence = lease.append(record(None)?).await?.sequence();
    let published = lease
        .append(record(Some(("read".into(), Box::new(snapshot))))?)
        .await?
        .sequence();
    drop(lease);
    // Never invoke an installed native worker in a transport test.
    service.0.start_branch(
        saved.clone(),
        BranchLaunch {
            executable: Some((BackendId::Pi, root.path().join("missing.exe"))),
            ..Default::default()
        },
    )?;
    let (mut other, opened) = session(&client)
        .await?
        .attach(observe(saved.as_str().into()))
        .await?;
    let stream = other.remote_stream(&client, &id.0)?;
    let preview = |session| {
        streams::download(
            &client,
            session,
            Occurrence::History(sequence),
            ResourceKind::Preview,
        )
    };
    let (_, bytes) = preview(stream).await?;
    let text = String::from_utf8(bytes)?;
    assert!(text.contains("photo.png") && !text.contains("private output"));
    assert!(preview(subscription.remote_stream(&client, &id.0)?)
        .await
        .is_err());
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
        .stage_files(&client, &id.0, send("stale"), files())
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
    let key = other
        .request_files(&client, &id.0, send("check this"), files(), || true)
        .await
        .unwrap();
    assert!(reply(&mut other, key, Some("check this")).await?);
    let accepted = attachments(saved.as_str())?;
    assert_eq!(accepted.len(), 1);
    assert_eq!(std::fs::read(&accepted[0])?, b"visitor bytes");
    assert!(matches!(
        call(
            &client,
            Request::Unmount {
                workspace: id.clone()
            }
        )
        .await?,
        Reply::Ok
    ));
    timeout(Duration::from_secs(3), async {
        while subscription.next().await.is_ok() {}
    })
    .await?;
    assert!(session(&client)
        .await?
        .attach(observe(attached.conversation))
        .await
        .is_err());
    assert!(preview(stream).await.is_err());
    catalog.set_shared(&id, false).await?;
    assert!(matches!(
        call(&client, Request::Mount { workspace: id }).await?,
        Reply::Unavailable
    ));
    client.close(0u32.into(), b"test complete");
    assert!(!handler.await?);
    link.close().await;
    drop(link);
    service.shutdown().await;
    Ok(())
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
