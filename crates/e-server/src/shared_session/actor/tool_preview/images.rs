use super::super::*;
use crate::shared_session::gateway::tests::pair;
use anyhow::Result;
use e_runtime::{
    agent::{ActivityState, TimelineFact, TimelineRecord},
    lan::streams::{self, Reply, Request},
    remote_resources::{Occurrence, ResourceKind},
    session_client::remote::Open,
    shared_session::ToolStatus,
    tool_observation::{Targets, ToolCall, ToolResult},
};

async fn emit(actor: &mut Actor, fact: TimelineFact) -> Result<()> {
    capture(actor, fact, None).await
}

async fn capture(
    actor: &mut Actor,
    fact: TimelineFact,
    payload: Option<serde_json::Value>,
) -> Result<()> {
    let record = TimelineRecord {
        sequence: None,
        time_ms: None,
        surface: None,
        source_sequences: vec![],
        fact,
    };
    let mut event = RuntimeEvent {
        binding: actor.binding().unwrap(),
        operation: None,
        kind: match payload {
            Some(payload) => RuntimeEventKind::CapturedTool { record, payload },
            None => RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
        },
    };
    if tool_preview::needs_write(&event) {
        let mut pending = tool_preview::start(actor, event);
        event = tool_preview::receive(&mut pending)
            .await
            .context("publication failed")?;
    }
    actor.native(event).await
}

#[tokio::test]
async fn first_image_request_replays_only_shared_successful_reads() -> Result<()> {
    let pair = pair().await?;
    let service = &pair.service;
    let catalog = service.0.gateway.get().unwrap().publishing().unwrap();
    let workspace = pair._tmp.path().join("images");
    std::fs::create_dir(&workspace)?;
    let project = catalog.register(workspace.clone()).await?;
    let path = workspace.join("sample.png");
    image::RgbImage::new(400, 200).save(&path)?;
    let store = service.0.store.clone();
    let id = ConversationId::random()?;
    let mut actor = Actor::open(
        store.clone(),
        id.clone(),
        1,
        Some(activation::New {
            project_approval: None,
            backend: BackendId::Pi,
            cwd: Some(workspace.clone()),
            executable: None,
            route: None,
            dsh: None,
        }),
        BranchLaunch::default(),
        Arc::downgrade(&service.0),
    )
    .await?;
    let chat = store
        .create(id.clone(), workspace, "Image history".into())
        .await?;
    let session = AttachedSession {
        id: "native".into(),
        status: AgentStatus::Idle,
        protocol_version: None,
        max_frame_bytes: None,
        provider: None,
        model: None,
        mode: None,
        title: None,
        workspace: None,
    };
    actor.log = Some(
        LiveTranscript::attach(
            chat.clone(),
            BackendId::Pi,
            &session,
            None,
            "test".into(),
            None,
            None,
        )
        .await?
        .0,
    );
    actor.lease = Some(chat);
    let worker = e_runtime::spawn_runtime(
        Binding {
            instance: 1,
            epoch: 1,
        },
        |mut endpoint| async move {
            let _ = endpoint.shutdown.wait_for(|stop| *stop).await;
            Ok(())
        },
    );
    actor.bindings.install(worker, None).await?;
    emit(&mut actor, TimelineFact::RunStarted).await?;
    for (key, shared, state) in [
        ("excluded", false, ActivityState::Success),
        ("failed", true, ActivityState::Failure),
        ("read", true, ActivityState::Success),
        ("view", true, ActivityState::Success),
    ] {
        if key == "view" {
            image::RgbImage::new(600, 200).save(&path)?;
        }
        catalog.set_shared(&project, shared).await?;
        let call = ToolCall::Read {
            targets: Targets::one(Some("sample.png")),
            view: key == "view",
        };
        emit(&mut actor, call.invoke(key, ActivityState::Running).fact()).await?;
        emit(
            &mut actor,
            ToolResult::default().project(key.into(), state, false),
        )
        .await?;
    }
    use base64::{engine::general_purpose::STANDARD, Engine};
    let outside = pair._tmp.path().join("observer-2200.png");
    image::RgbImage::new(12, 12).save(&outside)?;
    let image = serde_json::json!({"type":"image", "mimeType":"image/png", "data":STANDARD.encode(std::fs::read(&path)?)});
    for (key, shared, output, payload) in [
        ("no-bytes", true, "", None),
        (
            "private",
            false,
            "",
            Some(serde_json::json!({"content":[image]})),
        ),
        (
            "protected",
            true,
            "password: withheld",
            Some(serde_json::json!({"content":[image]})),
        ),
        (
            "captured",
            true,
            "",
            Some(serde_json::json!({"content":[image]})),
        ),
    ] {
        catalog.set_shared(&project, shared).await?;
        let call = ToolCall::Read {
            targets: Targets::one(outside.to_str()),
            view: true,
        };
        emit(&mut actor, call.invoke(key, ActivityState::Running).fact()).await?;
        capture(
            &mut actor,
            ToolResult {
                output: Some(output.into()),
                ..Default::default()
            }
            .project(key.into(), ActivityState::Success, false),
            payload,
        )
        .await?;
    }
    image::RgbImage::new(12, 12).save(&path)?;
    actor.bindings.stop().await?;
    drop(actor);

    // No visitor mounted the project, let alone opened a thumbnail, during the turn.
    let client = &pair.client;
    let Reply::Directory(rows) = streams::call(client, Request::Directory).await? else {
        anyhow::bail!("no directory")
    };
    let revision = rows
        .iter()
        .find(|row| row.workspace.id == project)
        .unwrap()
        .revision;
    assert!(matches!(
        streams::call(
            client,
            Request::Mount {
                workspace: project.clone(),
                revision
            }
        )
        .await?,
        Reply::Ok
    ));
    let (mut subscription, opened) = streams::session(client)
        .await?
        .attach(Open::Observe {
            workspace: project.0.clone(),
            revision,
            conversation: id.as_str().into(),
            cursor: None,
        })
        .await?;
    let stream = subscription.remote_stream(client, &project.0)?;
    let mut entries = opened.page.unwrap().entries;
    while subscription.can_page() {
        subscription.older().await?;
        loop {
            let event =
                tokio::time::timeout(std::time::Duration::from_secs(5), subscription.next())
                    .await??;
            subscription.commit(event.token)?;
            if let ServerMessage::History { entries: older, .. } = event.message {
                entries.extend(older);
                break;
            }
        }
    }
    let mut records = entries
        .into_iter()
        .filter_map(|entry| match entry.fact {
            HistoryFact::Tool { facts, .. } => Some((entry.sequence, facts.status)),
            _ => None,
        })
        .collect::<Vec<_>>();
    records.sort_by_key(|row| row.0);
    assert_eq!(records.len(), 8);
    assert_eq!(records[1].1, ToolStatus::Failed);
    for &(sequence, _) in records[..2].iter().chain(&records[4..7]) {
        assert!(streams::download(
            client,
            stream,
            Occurrence::History(sequence),
            ResourceKind::ImagePng
        )
        .await
        .is_err());
    }
    for (index, kind, width) in [
        (2, ResourceKind::ThumbnailPng, 256),
        (2, ResourceKind::ImagePng, 400),
        (3, ResourceKind::ImagePng, 600),
        (7, ResourceKind::ThumbnailPng, 256),
        (7, ResourceKind::ImagePng, 600),
    ] {
        let (_, bytes) =
            streams::download(client, stream, Occurrence::History(records[index].0), kind).await?;
        assert_eq!(image::load_from_memory(&bytes)?.width(), width);
    }
    drop(subscription);
    drop(pair.ipc);
    pair.management.await??;
    service.shutdown().await;
    Ok(())
}
