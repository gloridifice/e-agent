use super::*;
use e_runtime::session_client::{attach, Advertisement, Intent, SessionClient};

pub(super) async fn check() {
    tokio::time::timeout(Duration::from_secs(25), lost_second_reply())
        .await
        .expect("shared client convergence timeout")
        .unwrap();
}

async fn event(client: &mut SessionClient) -> anyhow::Result<ServerMessage> {
    let delivery = client.next().await?;
    if let ServerMessage::Update {
        update: Update::Failure(message),
        ..
    }
    | ServerMessage::Reply {
        error: Some(message),
        ..
    } = &delivery.message
    {
        panic!("{message}");
    }
    client.commit(delivery.token)?;
    Ok(delivery.message)
}

async fn lost_second_reply() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (endpoint, mut service, connection, target) = queue_fixture(tmp.path()).await;
    let (mut owner, initial) = attach(connection, target, Advertisement::Standard).await?;
    assert!(initial.control.controller);
    let cwd = initial.cwd;
    let (mut observer, watching) = attach(
        endpoint.connect().await?,
        AttachTarget::Existing {
            conversation: initial.conversation.clone(),
            cursor: None,
        },
        Advertisement::Prompts(e_runtime::prompt::Frontend::Desktop, |_| {
            Ok(["desktop.image", "desktop.chart", "desktop.component"]
                .map(|id| e_runtime::prompt::Section {
                    id: id.into(),
                    text: "observer-only".into(),
                })
                .into())
        }),
    )
    .await?;
    assert!(!watching.control.controller);
    assert!(!cwd.join("native-wire").exists());
    let send = |text| Intent::Act(submit(text, PromptDelivery::AfterTurn));
    let first = owner.request(send("initial")).await.unwrap();
    let mut accepted = false;
    loop {
        match event(&mut owner).await? {
            ServerMessage::Reply { id, .. } => {
                assert_eq!(id, first.id());
                assert!(!accepted);
                accepted = true;
            }
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                ..
            } if matches!(record.fact, TimelineFact::AutoCompactionStarted { .. }) => break,
            _ => (),
        }
    }
    assert!(accepted);
    owner.request(send("second")).await.unwrap();
    // Observe the queue independently, then drop the owner without consuming its private reply.
    let mut seen = Vec::new();
    loop {
        match event(&mut observer).await? {
            ServerMessage::Update {
                update: Update::SubmissionEcho { submission, .. },
                ..
            } => seen.push(submission),
            ServerMessage::Update {
                update: Update::Submissions(entries),
                ..
            } if entries.iter().any(|entry| entry.text == "second") => break,
            _ => (),
        }
    }
    assert_eq!(seen, [1]);
    let resume = owner.resume_point();
    drop(owner);
    loop {
        if matches!(event(&mut observer).await?, ServerMessage::Update {
            update: Update::Control(control), ..
        } if control.generation > watching.control.generation)
        {
            break;
        }
    }
    fs::write(cwd.join("release-compaction"), [])?;
    fs::write(cwd.join("release-initial"), [])?;
    loop {
        if let ServerMessage::Update {
            update: Update::SubmissionEcho { submission, .. },
            ..
        } = event(&mut observer).await?
        {
            assert_eq!(submission, 2);
            break;
        }
    }
    let (mut returned, state) = resume
        .reconnect(endpoint.connect().await?, Advertisement::Standard)
        .await?;
    assert!(state.page.is_none());
    assert_eq!(state.conversation, initial.conversation);
    assert!(state.binding.is_some());
    let takeover = returned.request(Intent::TakeControl).await.unwrap();
    let mut replayed = Vec::new();
    let mut gained = false;
    loop {
        match event(&mut returned).await? {
            ServerMessage::Update {
                update: Update::Control(control),
                ..
            } => gained = control.controller,
            ServerMessage::Update {
                update: Update::SubmissionEcho { submission, .. },
                ..
            } => replayed.push(submission),
            ServerMessage::Reply { id, .. } => {
                assert_eq!(id, takeover.id());
                assert!(gained);
                break;
            }
            _ => (),
        }
    }
    assert_eq!(replayed, [2]);
    returned.detach().await?;
    observer.detach().await?;
    assert!(service.wait().await?.success());
    assert_eq!(
        fs::read_to_string(cwd.join("native-wire"))?,
        "start\ninitial\nsecond\n"
    );
    let pending = Store::inspect_pending(
        Some(endpoint.state_dir().into()),
        ConversationId::parse(&initial.conversation)?,
        None,
    )
    .await?;
    assert!(pending.is_empty());
    Ok(())
}
