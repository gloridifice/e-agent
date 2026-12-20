use super::super::recovery::ReplyGate;
use super::*;
use crate::{fleet::Visitors, visitor::RemoteWorkspace};
use e_runtime::{
    agent::{ActivityState, InteractionEvent, TimelineEvent, TimelineFact},
    remote_resources::{Inspection, PreviewBody, PreviewSection},
    session_client::SessionClient,
    shared_session::{Route, Update},
    tool_data::ToolPreviewPrimary,
    AgentEvent, ApprovalDecision, ApprovalKey, ApprovalScope,
};
use std::{env, fs, os::unix::fs::PermissionsExt, process::Command};

// The service reads process-wide configuration. Run the whole scenario in a private
// child so other tests can neither launch this peer nor supply a real Pi executable.
pub(super) fn run_isolated() -> Result<bool> {
    if let Some(root) = env::var_os("E_CLIENT_FIXTURE_ROOT") {
        let peer = std::path::Path::new(&root).join("pi");
        assert_eq!(env::var_os("EAGENT_PI_EXECUTABLE"), Some(peer.into()));
        assert_eq!(env::var_os("EAGENT_CONFIG_DIR"), Some(root));
        return Ok(false);
    }
    let root = tempfile::tempdir_in("/private/tmp")?;
    let peer = root.path().join("pi");
    fs::write(&peer, include_bytes!("pi.py"))?;
    fs::write(
        root.path().join("config.toml"),
        "[permissions]\nlevel = 'manual'\n",
    )?;
    fs::set_permissions(&peer, fs::Permissions::from_mode(0o700))?;
    let thread = std::thread::current();
    let status = Command::new(env::current_exe()?)
        .args([
            "--exact",
            "--include-ignored",
            thread.name().context("missing test name")?,
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", root.path())
        .env("TMPDIR", root.path())
        .env("PATH", "/usr/bin:/bin")
        .env("EAGENT_CONFIG_DIR", root.path())
        .env("EAGENT_PI_EXECUTABLE", peer)
        .env("E_CLIENT_FIXTURE_ROOT", root.path())
        .status()?;
    assert!(status.success());
    // Includes any worker restarted during remount or remembered return.
    assert_eq!(
        fs::read_to_string(root.path().join("wire"))?,
        "fixture/sample: inspect once\nread-once True\nabort\n"
    );
    Ok(true)
}

// A 512 x 1 grayscale strip: the thumbnail and original have distinct widths.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x02\0\0\0\0\x01\x08\0\0\0\0\x8d\xd0I\xaa\
    \0\0\0\x0eIDATx\x9cc`\x18\x05#\x1a\0\0\x02\x01\0\x01\xc1\xa4\x0c\x08\0\0\0\0IEND\xaeB`\x82";

pub(super) async fn seed_host(
    endpoint: &Endpoint,
    project: &std::path::Path,
) -> Result<std::collections::HashSet<String>> {
    use e_server::storage::{ConversationId, PAGE_SIZE};
    fs::write(project.join("sample.png"), PNG)?;
    let store = e_server::storage::Store::open(Some(endpoint.state_dir().into())).await?;
    let providers: Vec<_> = serde_json::from_str(
        r#"[{"id":"fixture","name":"Fixture","models":[{"id":"sample","name":"Sample"}]}]"#,
    )?;
    store
        .save_detached_model_catalog(BackendId::Pi, &providers)
        .await?;
    let mut saved = std::collections::HashSet::new();
    for i in 0..=PAGE_SIZE {
        let id = ConversationId::random()?;
        saved.insert(id.as_str().to_owned());
        store
            .create(id, project.canonicalize()?, format!("Saved {i}"))
            .await?;
    }
    Ok(saved)
}

// The correlated reply and the visible effect may arrive in either order.
async fn act_until(
    client: &mut SessionClient,
    action: Action,
    mut observed: impl FnMut(u64, Update) -> bool,
) -> Result<()> {
    let request = client.request(Intent::Act(action)).await.unwrap();
    let mut acknowledged = false;
    let mut seen = false;
    while !acknowledged || !seen {
        let delivery = client.next().await?;
        client.commit(delivery.token)?;
        match delivery.message {
            ServerMessage::Reply { error, .. } if delivery.request.as_ref() == Some(&request) => {
                assert_eq!(error, None);
                acknowledged = true;
            }
            ServerMessage::Update {
                update: Update::Failure(message),
                ..
            }
            | ServerMessage::Error { message } => bail!(message),
            ServerMessage::Update { sequence, update } => seen |= observed(sequence, update),
            _ => (),
        }
    }
    Ok(())
}

async fn expect_rejection(client: &mut SessionClient, action: Action) -> Result<()> {
    let request = client.request(Intent::Act(action)).await.unwrap();
    loop {
        let delivery = client.next().await?;
        client.commit(delivery.token)?;
        if delivery.request.as_ref() == Some(&request) {
            assert!(matches!(
                delivery.message,
                ServerMessage::Reply { error: Some(_), .. }
            ));
            return Ok(());
        }
    }
}

pub(super) async fn start_turn(
    workspace: &RemoteWorkspace,
    client: &mut SessionClient,
    route: Route,
) -> Result<()> {
    let submit = Action::Submit {
        text: "inspect once".into(),
        route,
        delivery: PromptDelivery::AfterTurn,
    };
    let mut streamed = String::new();
    let mut call = None;
    let mut review = None;
    let mut completed = false;
    act_until(client, submit, |sequence, update| {
        let record = match update {
            Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                review: Some(pending),
                ..
            })) => {
                assert_eq!(pending.scope, ApprovalScope::Once);
                assert_eq!(pending.key.request_id, "read-once");
                review = Some(pending.key);
                return completed;
            }
            Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => record,
            _ => return false,
        };
        match record.fact {
            TimelineFact::AssistantChunk { text, .. } => streamed.push_str(&text),
            TimelineFact::ToolCall(tool) => {
                assert!(tool.preview.is_none());
                call = Some((sequence, tool.id));
            }
            TimelineFact::ToolResult {
                activity_id,
                state,
                output,
                ..
            } => {
                assert_eq!(state, ActivityState::Success);
                assert!(output.is_empty());
                assert_eq!(
                    call.as_ref().expect("missing projected call").1,
                    activity_id
                );
                completed = true;
                return review.is_some();
            }
            TimelineFact::TurnEnd { .. } => panic!("turn ended before stop"),
            _ => (),
        }
        false
    })
    .await?;
    assert_eq!(streamed, "checking workspace");
    let (sequence, activity) = call.unwrap();
    let occurrence = |activity| Occurrence::Timeline {
        sequence: Some(sequence),
        activity,
    };
    assert!(workspace
        .resource(client, occurrence("unseen".into()), ResourceKind::Preview)
        .await
        .is_err());
    let (_, bytes) = workspace
        .resource(client, occurrence(activity), ResourceKind::Preview)
        .await?;
    let body: PreviewBody = serde_json::from_slice(&bytes)?;
    assert!(
        matches!(body.preview.primary, ToolPreviewPrimary::Command {command, ..} if command == "echo sample")
    );
    let Some(Inspection::Available { sections, .. }) = body.inspection else {
        bail!("no inspection")
    };
    assert!(
        sections
            .iter()
            .any(|(kind, text)| *kind == PreviewSection::Terminal && text == "sample output"),
        "{sections:?}"
    );

    approve_read(workspace, client, review.unwrap()).await
}

async fn approve_read(
    workspace: &RemoteWorkspace,
    client: &mut SessionClient,
    key: ApprovalKey,
) -> Result<()> {
    assert_eq!(workspace.complete("sam".into()).await?, ["sample.png"]);
    let approve = Action::DecideApproval {
        key: key.clone(),
        decision: ApprovalDecision::Approve,
    };
    let mut read = None;
    act_until(client, approve, |sequence, update| {
        let Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) = update else {
            return false;
        };
        match record.fact {
            TimelineFact::ToolCall(tool) => read = Some((sequence, tool.id)),
            TimelineFact::ToolResult {
                activity_id, state, ..
            } => {
                assert_eq!(state, ActivityState::Success);
                assert_eq!(read.as_ref().unwrap().1, activity_id);
                return true;
            }
            _ => (),
        }
        false
    })
    .await?;
    expect_rejection(
        client,
        Action::DecideApproval {
            key,
            decision: ApprovalDecision::Deny,
        },
    )
    .await?;
    let (sequence, activity) = read.unwrap();
    let image = Occurrence::Timeline {
        sequence: Some(sequence),
        activity,
    };
    for (kind, width) in [
        (ResourceKind::ThumbnailPng, 256u32),
        (ResourceKind::ImagePng, 512),
    ] {
        let (_, bytes) = workspace.resource(client, image.clone(), kind).await?;
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(bytes[16..20], width.to_be_bytes());
    }
    Ok(())
}

const QUEUED: &str = "wait for [#1] and [#2]";
const EDITED: &str = "compare [#1] with [#2]";
const FILE: &[u8] = b"sample file\0bytes";

// Only the local subscription sees the host attachment paths.
async fn host_queue(local: &mut SessionClient, body: &str) -> Result<(u64, String)> {
    loop {
        let delivery = local.next().await?;
        local.commit(delivery.token)?;
        let ServerMessage::Update {
            update: Update::Submissions(queue),
            ..
        } = delivery.message
        else {
            continue;
        };
        for entry in queue {
            if let Some(mapping) = entry.text.strip_prefix(body) {
                assert!(entry.editable());
                let paths = mapping
                    .strip_prefix("\n\nAttachments:\n[#1] ")
                    .context("no attachment mapping")?;
                let (file, image) = paths.split_once("\n[#2] ").context("missing image")?;
                assert_eq!(fs::read(serde_json::from_str::<String>(file)?)?, FILE);
                assert_eq!(fs::read(serde_json::from_str::<String>(image)?)?, PNG);
                return Ok((entry.id, mapping.into()));
            }
        }
    }
}

async fn edit_queue(
    client: &mut SessionClient,
    local: &mut SessionClient,
    original: (u64, String),
) -> Result<()> {
    let submission = original.0;
    let edit = Action::EditQueuedPrompt {
        submission,
        expected: QUEUED.into(),
        text: EDITED.into(),
    };
    act_until(client, edit, |_, update| {
        let Update::Submissions(queue) = update else {
            return false;
        };
        matches!(queue.as_slice(), [item] if item.id == submission && item.text == EDITED)
    })
    .await?;
    assert_eq!(host_queue(local, EDITED).await?, original);
    let remove = |expected: &str| Action::RemoveQueuedPrompt {
        submission,
        expected: expected.into(),
    };
    expect_rejection(client, remove(QUEUED)).await?;
    act_until(
        client,
        remove(EDITED),
        |_, update| matches!(update, Update::Submissions(queue) if queue.is_empty()),
    )
    .await
}

pub(super) async fn recover(
    visitors: &mut Visitors,
    gate: &ReplyGate,
    workspace: RemoteWorkspace,
    mut client: SessionClient,
    local: &mut SessionClient,
    route: Route,
    fresh_consent: Option<&mut Connection>,
) -> Result<(RemoteWorkspace, SessionClient)> {
    let file = tempfile::NamedTempFile::new()?;
    fs::write(file.path(), FILE)?;
    let staged = workspace
        .stage_files(
            &client,
            Intent::Act(Action::Submit {
                text: QUEUED.into(),
                route,
                delivery: PromptDelivery::AfterTurn,
            }),
            vec![
                (1, UploadKind::File, UploadSource::File(file.path().into())),
                (2, UploadKind::Image, UploadSource::Bytes(PNG.into())),
            ],
        )
        .await?;
    drop(file);
    gate.block(true);
    let request = client.commit_files(staged).await.unwrap();
    let original = host_queue(local, QUEUED).await?;
    while let Ok(delivery) = client.next().await {
        assert_ne!(delivery.request.as_ref(), Some(&request));
        client.commit(delivery.token)?;
    }
    let mut point = client.resume_point();
    point.require_snapshot();
    let saved = workspace.checkpoint(point);
    assert!(matches!(visitors.next().await, Event::Changed));
    assert!(!workspace.live() && visitors.view().outgoing[0].reconnecting);
    let expired = fresh_consent.is_some();
    if let Some(manager) = fresh_consent {
        loop {
            match visitors.next().await {
                Event::Failed => break,
                Event::Changed => assert!(!visitors.view().outgoing.iter().any(|d| d.connected)),
                _ => bail!("unexpected recovery event"),
            }
        }
        wait(manager, |s| s.incoming.is_empty()).await?;
        assert!(visitors
            .command(VisitorCommand::Retry(workspace.key().server.clone()))
            .is_err());
        gate.block(false);
        super::super::recovery::pair_with_host(visitors, manager, gate.address, 3, false).await?;
    } else {
        gate.block(false);
    }
    if !visitors
        .workspace(workspace.key())
        .is_some_and(|ws| ws.borrow().is_some())
    {
        assert!(matches!(visitors.next().await, Event::Changed));
    }
    let restored = visitors
        .workspace(workspace.key())
        .and_then(|ws| ws.borrow().clone())
        .context("mount not restored")?;
    let (mut client, snapshot) = restored.resume(&saved).await?;
    assert_eq!(snapshot.control.controller, !expired);
    // This short conversation reopens from its initial page plus ordered replay.
    assert!(snapshot.page.is_some());
    let mut prompts = Vec::new();
    loop {
        let delivery = client.next().await?;
        client.commit(delivery.token)?;
        let ServerMessage::Update { update, .. } = delivery.message else {
            continue;
        };
        match update {
            Update::SubmissionEcho { record, .. }
            | Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => {
                if let TimelineFact::UserMessage { text, .. } = record.fact {
                    prompts.push(text);
                }
            }
            Update::Submissions(queue) if queue.iter().any(|entry| entry.id == original.0) => {
                let [entry] = queue.as_slice() else {
                    bail!("unexpected recovered queue: {queue:?}")
                };
                assert!(entry.editable() && entry.text == QUEUED);
                break;
            }
            _ => (),
        }
    }
    assert_eq!(prompts, ["inspect once"]);
    if expired {
        assert!(matches!(
            client.request(Intent::Act(Action::StopAll)).await,
            Err(SendError::Unsent(_))
        ));
        take_control(&mut client).await?;
    }
    edit_queue(&mut client, local, original).await?;

    act_until(&mut client, Action::StopAll, |_, update| {
        let Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) = update else {
            return false;
        };
        let TimelineFact::TurnEnd { reason, .. } = record.fact else {
            return false;
        };
        assert_eq!(reason.as_deref(), Some("aborted"));
        true
    })
    .await?;
    Ok((restored, client))
}
