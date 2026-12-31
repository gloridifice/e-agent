use super::*;
use crate::port::{
    Item, TranscriptOrigin,
    transcript::{Applied, Batch, Index},
};

#[derive(Default)]
struct Screen {
    index: Index,
    items: Vec<Item>,
}

impl Screen {
    fn receive(&mut self, batch: Batch) -> &[Item] {
        assert!(matches!(
            self.index.apply(&mut self.items, batch),
            Applied::Changed { .. } | Applied::Suffix(_)
        ));
        &self.items
    }
}
use e_runtime::{
    ApprovalAction, ApprovalDecision, ApprovalField, ApprovalKey, ApprovalReview, ApprovalScope,
    agent::{TimelineFact, TimelineRecord, ToolCapability},
};
use e_server::{
    shared_session::Service,
    storage::{self, BindingId, ConversationId, Record, RecordContent, RecordId, Store},
};

#[cfg(windows)]
mod lan;

mod trace {
    include!("../../../e-agent/tests/support/session_v1.rs");
}

#[tokio::test]
async fn session_trace_v1() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let endpoint = Endpoint::new(tmp.path().join("state"))?;
    let server = trace::serve(endpoint.listen()?, true);
    let (commands, rx) = bounded(8);
    let (out, events) = bounded(16);
    let (models, _updates) = bounded(1);
    let host = local_host(endpoint);
    let driver = subscribe(
        &host,
        AttachTarget::Existing {
            conversation: trace::ID.into(),
            cursor: None,
        },
        1,
        &rx,
        &out,
        models,
        OpenOptions::default(),
    );
    let client = async {
        let send = |text: &str| {
            Command::Send(
                1,
                text.into(),
                Route {
                    backend: BackendId::Pi,
                    model: None,
                },
                PromptDelivery::AfterTurn,
            )
        };
        let mut screen = Screen::default();
        let mut attached = 0;
        let mut queues = Vec::new();
        let mut accepted = 0;
        let mut rejected = Vec::new();
        let mut titles = Vec::new();
        let mut tasks = false;
        let mut question = None;
        let mut replaced = false;
        let mut sent = false;
        let mut takeover = false;
        loop {
            match next(&events).await {
                Event::Attached(1, session) => {
                    assert_eq!(session.id, trace::ID);
                    attached += 1;
                }
                Event::Queue(1, entries) => {
                    queues.push(entries.iter().map(|e| e.entry.id).collect::<Vec<_>>());
                    if queues.len() == 1 {
                        assert_eq!(entries[0].entry.route.backend, BackendId::Pi);
                        commands.send(send("first")).await?;
                    }
                }
                Event::Accepted(1, _) => accepted += 1,
                Event::DeliveryUnknown(1, text, _) => rejected.push(text),
                Event::Title(1, title) => {
                    titles.push(title);
                    commands.send(Command::TakeControl(1)).await?;
                }
                Event::Control(1, true) if attached == 1 && !titles.is_empty() => takeover = true,
                Event::Children(1, rows) if attached == 2 => {
                    assert!(
                        matches!(rows.as_slice(), [row, queued] if row.waiting && row.task.task == "child"
                            && queued.task.task == "queued" && queued.task.returning() && !queued.waiting)
                    );
                    tasks = true;
                }
                Event::Questions(1, Some(prompt)) if attached == 2 => {
                    assert_eq!(prompt.questions[0].question, "Child question");
                    assert!(prompt.source.as_deref().unwrap().ends_with(" · task"));
                    question = Some(prompt.nonce);
                }
                Event::Transcript(1, batch) => {
                    let older = batch.older;
                    let items = screen.receive(batch);
                    let users = items
                        .iter()
                        .filter_map(|item| match item {
                            Item::User(s) => Some(s.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    if attached == 2 {
                        assert_eq!(users, ["same", "same"]);
                        assert_eq!(
                            items
                                .iter()
                                .filter(
                                    |item| matches!(item, Item::Answer(s) if s.text == "partial")
                                )
                                .count(),
                            1
                        );
                        assert!(!items.iter().any(
                            |item| matches!(item, Item::Notice(s) if s.contains("Child question"))
                        ));
                        replaced = true;
                    } else if older {
                        assert_eq!(users, ["same", "same"]);
                    } else if !sent {
                        assert_eq!(users, ["one", "five", "same", "same"]);
                        assert_eq!(accepted, 1);
                        commands.send(send("unknown")).await?;
                        sent = true;
                    }
                }
                Event::State(1, Status::Blocked) if attached == 2 => break,
                _ => (),
            }
        }
        assert_eq!(queues, [vec![40], vec![], vec![40]]);
        assert_eq!(accepted, 1);
        assert_eq!(rejected, ["unknown"]);
        assert_eq!(titles, ["resumed"]);
        assert!(takeover && tasks && replaced);
        Ok::<_, anyhow::Error>((
            question.context("missing structured child question")?,
            screen,
        ))
    };
    tokio::time::timeout(Duration::from_secs(12), async {
        tokio::select! {
            result = driver => panic!("subscription stopped: {result:?}"),
            result = async {
                use e_runtime::shared_session::ObservationStatus;
                let (mut peer, (nonce, mut screen)) = tokio::try_join!(server, client)?;
                let notices = |screen: &Screen, marker: &str| screen.items.iter().filter(|item|
                    matches!(item, Item::Notice(s) if s.contains(marker))).count();
                assert_eq!(notices(&screen, "2/3"), 1);
                for (sequence, update, restored) in [
                    (13, Update::Agent(ObservationStatus::Restored { omitted: 7 }.event()), 1),
                    (14, Update::Binding(None), 0),
                ] {
                    peer.send(&ServerMessage::Update { sequence, update }).await?;
                    loop {
                        match next(&events).await {
                            Event::Questions(_, None) => panic!("retiring the parent withdrew the child's question"),
                            Event::CallbacksPaused(_, false) => panic!("retiring the parent resumed callbacks"),
                            Event::Transcript(1, batch) => {
                                screen.receive(batch);
                                if notices(&screen, "7") == restored { break; }
                            }
                            _ => ()
                        }
                    }
                    assert_eq!(notices(&screen, "2/3"), 0);
                }
                let answers = vec![e_runtime::QuestionAnswer {
                    id: "one".into(), selected: vec![], custom: Some("Child answer".into()),
                }];
                commands.send(Command::AnswerQuestions(1, nonce, answers.clone())).await?;
                let (id, task, request_id, sent) = loop {
                    match peer.recv().await? {
                        Some(ClientMessage::Older { before: 9 }) => {
                            peer.send(&ServerMessage::History { before: None, entries: vec![] }).await?;
                        }
                        Some(ClientMessage::Act {
                            id, generation: 10, binding: None,
                            action: Action::RespondToChild {
                                task, response: e_runtime::shared_session::ChildResponse::Answers { request_id, answers: sent },
                            },
                        }) => break (id, task, request_id, sent),
                        other => panic!("child answer not fenced to replacement: {}", serde_json::to_string(&other)?),
                    }
                };
                assert_eq!((task.as_str(), request_id.as_str(), sent), ("child", "q", answers));
                peer.send(&ServerMessage::Reply { id, error: None }).await?;
                peer.send(&ServerMessage::Update { sequence: 15, update: Update::ChildDecisions(vec![]) }).await?;
                while !matches!(next(&events).await, Event::Questions(1, None)) {}
                let missing = ObservationStatus::Degraded {
                    reason: e_runtime::shared_session::ObservationReason::Preview,
                    count: 1,
                };
                peer.send(&ServerMessage::Update { sequence: 16, update: Update::Agent(missing.event()) }).await?;
                peer.send(&ServerMessage::Update { sequence: 17, update: Update::Notice("later".into()) }).await?;
                loop {
                    if let Event::Transcript(1, batch) = next(&events).await {
                        screen.receive(batch);
                        if notices(&screen, "later") == 1 {
                            assert!(screen.items.windows(2).any(|pair| matches!(pair,
                                [Item::PreviewUnavailable, Item::Notice(text)] if text == "later")));
                            break;
                        }
                    }
                }
                Ok::<_, anyhow::Error>(())
            } => result,
        }
    })
    .await??;
    Ok(())
}

async fn registration(peer: &mut e_runtime::local_ipc::Connection) -> Result<()> {
    peer.send(&e_runtime::prompt::Settings {
        desktop: "desktop-only".into(),
        chart: false,
        ..Default::default()
    })
    .await?;
    let sections = peer
        .recv::<Vec<e_runtime::prompt::Section>>()
        .await?
        .unwrap();
    assert!(sections.iter().any(|s| s.text == "desktop-only"));
    assert!(!sections.iter().any(|s| s.text.contains("echart")));
    Ok(())
}

async fn next(events: &Events) -> Event {
    match timeout(Duration::from_secs(8), events.recv())
        .await
        .unwrap()
        .unwrap()
    {
        Event::Notification(n) => panic!("{}", n.text),
        Event::Disconnected(_, error) => panic!("{error}"),
        event => event,
    }
}

#[tokio::test]
async fn accepted_send_identifies_the_projected_message_even_if_startup_fails() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("state");
    let endpoint = Endpoint::new(&root)?;
    let mut listener = endpoint.listen()?;
    let service = Service::new(Store::open(Some(root)).await?);
    let handler = async {
        service
            .serve(listener.accept().await?.negotiate().await?)
            .await
    };
    let (commands, rx) = bounded(1);
    let (out, events) = bounded(16);
    let (models, _updates) = bounded(1);
    let host = local_host(endpoint);
    let driver = subscribe(
        &host,
        AttachTarget::NewCodex {
            executable: Some(tmp.path().join("missing-agent.exe")),
            cwd: Some(tmp.path().to_owned()),
            route: None,
        },
        1,
        &rx,
        &out,
        models,
        OpenOptions::default(),
    );
    let client = async {
        let mut screen = Screen::default();
        let mut accepted = None;
        while !matches!(next(&events).await, Event::Control(1, true)) {}
        commands
            .try_send(Command::Send(
                1,
                "first".into(),
                Route {
                    backend: BackendId::Codex,
                    model: None,
                },
                PromptDelivery::Asap,
            ))
            .unwrap();
        loop {
            match next(&events).await {
                Event::Rejected(_, _, reason, _) => panic!("queue refused: {reason}"),
                Event::Accepted(1, id) => accepted = Some(id.expect("missing queue identity")),
                Event::Transcript(1, batch) => {
                    screen.receive(batch);
                    let rows: Vec<_> = screen
                        .items
                        .iter()
                        .enumerate()
                        .filter_map(|(i, item)| {
                            matches!(item, Item::User(body) if body == "first").then_some(i)
                        })
                        .collect();
                    if !rows.is_empty() {
                        let id = accepted.expect("preview and actor row must not overlap");
                        assert_eq!(rows.len(), 1);
                        assert!(matches!(&screen.index.stamp(rows[0]).unwrap().key,
                            e_runtime::transcript_key::RowKey::Submission { id: row, .. } if *row == id));
                    }
                    if screen
                        .items
                        .iter()
                        .any(|item| matches!(item, Item::Failure { .. }))
                    {
                        assert_eq!(rows.len(), 1, "startup failure must retain the message");
                        break;
                    }
                }
                _ => (),
            }
        }
    };
    tokio::select! {
        result = handler => panic!("service disconnected before projection: {result:?}"),
        result = driver => panic!("driver disconnected before projection: {result:?}"),
        () = client => (),
    }
    service.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn observer_marks_live_reply_unread_without_sending_a_request() -> Result<()> {
    observer_reply(false).await
}

#[tokio::test]
async fn workspace_bot_replies_emit_saved_sequences_only_after_live_completion() -> Result<()> {
    observer_reply(true).await
}

async fn observer_reply(bot: bool) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let endpoint = Endpoint::new(tmp.path().join("observer"))?;
    let mut listener = endpoint.listen()?;
    let (_commands, rx) = bounded(1);
    let (out, events) = bounded(16);
    let (models, _updates) = bounded(1);
    let peer = tokio::spawn(async move {
        subscribe(
            &local_host(endpoint),
            AttachTarget::Existing {
                conversation: "chat".into(),
                cursor: None,
            },
            1,
            &rx,
            &out,
            models,
            OpenOptions { bot, restore: None },
        )
        .await
    });
    let mut ipc = listener.accept().await?.negotiate().await?;
    assert!(matches!(
        ipc.recv().await?,
        Some(ClientMessage::AttachWithPrompts { .. })
    ));
    registration(&mut ipc).await?;
    ipc.send(&ServerMessage::Attached {
        conversation: "chat".into(),
        backend: BackendId::Pi,
        route: None,
        cwd: tmp.path().into(),
        title: "chat".into(),
        seed_draft: None,
        stream: "actor".into(),
        mode: AttachMode::Initial,
        sequence: 0,
        replay_through: 3,
        control: Control {
            generation: 1,
            controller: false,
        },
        binding: None,
        before: None,
        worktree_discovery_us: None,
        worktree_count: 0,
        permissions: Default::default(),
    })
    .await?;
    ipc.send(&ServerMessage::History {
        before: None,
        entries: vec![],
    })
    .await?;

    let mut sequence = 0;
    for (turn, text, expected) in [
        (1, "Historical answer", Status::Idle),
        (2, "New answer", Status::Unread),
    ] {
        for fact in [
            TimelineFact::TurnStart,
            TimelineFact::AssistantMessage {
                saved_sequence: Some(turn),
                text: text.into(),
                reasoning: String::new(),
                content: vec![],
                turn: Some(turn),
                step: Some(1),
                usage: None,
            },
            TimelineFact::TurnEnd {
                reason: bot.then(|| "stop".into()),
                error_message: None,
                error_code: None,
            },
        ] {
            sequence += 1;
            let record = TimelineRecord {
                sequence: None,
                time_ms: None,
                surface: None,
                source_sequences: vec![],
                fact,
            };
            ipc.send(&ServerMessage::Update {
                sequence,
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
            })
            .await?;
        }
        let mut worked = false;
        let mut replies = Vec::new();
        loop {
            match next(&events).await {
                Event::BotReply(1, reply) => replies.push(reply),
                Event::State(1, Status::Working) => worked = true,
                Event::State(1, status) if worked => {
                    assert_eq!(status, expected, "{text}");
                    break;
                }
                _ => (),
            }
        }
        let expected = (bot && turn == 2).then_some(turn);
        assert_eq!(replies, expected.as_slice(), "{text}");
    }

    peer.abort();
    Ok(())
}

#[tokio::test]
async fn gallery_fixture_reads_only_new_samples_after_reattach() -> Result<()> {
    let (commands, events, _) = crate::demo::start(include_str!("../demo.json"))?;
    let route = Route {
        backend: BackendId::Codex,
        model: None,
    };
    let attach = |key| Command::Attach {
        key,
        restore: false,
        bot: false,
        cwd: Default::default(),
        route: route.clone(),
        existing: Some("demo-gallery".into()),
    };
    let send = |text: &str| Command::Send(2, text.into(), route.clone(), PromptDelivery::Asap);
    let mut screen = Screen::default();
    let mut check = async |command, origin, visible: usize| -> Result<()> {
        commands.send(command).await?;
        let items = loop {
            if let Event::Transcript(_, batch) = next(&events).await {
                assert!(batch.origin == origin);
                break screen.receive(batch);
            }
        };
        let loaded = items
            .iter()
            .flat_map(Item::read_images)
            .filter(|read| {
                e_runtime::transcript_image::load(
                    std::path::Path::new(""),
                    &read.path,
                    20 * 1024 * 1024,
                )
                .is_some_and(|data| image::load_from_memory(&data).is_ok())
            })
            .count();
        assert_eq!(loaded, visible);
        Ok(())
    };
    check(attach(1), TranscriptOrigin::Live, 6).await?;
    commands.send(Command::Detach(1)).await?;
    check(attach(2), TranscriptOrigin::History, 0).await?;
    check(send("异常"), TranscriptOrigin::Live, 1).await?;
    check(send("2"), TranscriptOrigin::Live, 3).await
}

#[tokio::test]
async fn fixture_preferences_are_exact_and_isolated_between_drivers() -> Result<()> {
    async fn next(events: &Events) -> Event {
        loop {
            match super::tests::next(events).await {
                Event::Usage(..) | Event::Bots(e_runtime::bot::Request::List, Ok(_)) => continue,
                event => return event,
            }
        }
    }
    let (commands, events, _) = crate::demo::start("[]")?;
    commands.send(Command::List).await?;
    let Event::Models(models) = next(&events).await else {
        panic!("missing choices")
    };
    let target = models
        .into_iter()
        .find(|r| r.backend == BackendId::Codex && r.model.is_some())
        .unwrap();
    assert!(matches!(next(&events).await, Event::Efforts(_)));
    assert!(matches!(next(&events).await, Event::Preferences(None, _)));
    assert!(matches!(next(&events).await, Event::Sessions(_)));
    assert!(matches!(next(&events).await, Event::PasteLimit(4096)));
    commands
        .send(Command::SetPermissionLevel(
            1,
            e_runtime::PermissionLevel::Manual,
        ))
        .await?;
    assert!(matches!(
        next(&events).await,
        Event::PermissionLevel(Some(e_runtime::PermissionLevel::Manual))
    ));
    commands.send(Command::PasteLimit(0)).await?;
    assert!(matches!(next(&events).await, Event::PasteLimit(0)));
    use crate::port::ModelPreference::{Mark, Startup};
    for letter in [None, Some('c')] {
        commands
            .send(Command::Preference(
                target.clone(),
                letter.map_or(Startup, Mark),
            ))
            .await?;
        let Event::Models(routes) = next(&events).await else {
            panic!("missing updated choices")
        };
        assert_eq!(routes[0], target);
        assert!(matches!(next(&events).await, Event::Efforts(_)));
        let Event::Preferences(startup, marks) = next(&events).await else {
            panic!("missing preferences")
        };
        assert_eq!(startup.as_ref(), Some(&target));
        assert_eq!(
            marks,
            letter
                .map(|c| (c, target.clone()))
                .into_iter()
                .collect::<Vec<_>>()
        );
    }
    for enabled in [false, true] {
        commands
            .send(Command::SetAgent(target.backend, enabled))
            .await?;
        let Event::Models(routes) = next(&events).await else {
            panic!("missing updated catalog")
        };
        assert_eq!(routes.iter().any(|r| r.backend == target.backend), enabled);
        let Event::Efforts(choices) = next(&events).await else {
            panic!("missing efforts")
        };
        assert_eq!(
            choices.iter().any(|(r, _)| r.backend == target.backend),
            enabled
        );
        let Event::Preferences(startup, marks) = next(&events).await else {
            panic!("missing preferences")
        };
        assert_eq!(startup.as_ref(), enabled.then_some(&target));
        assert_eq!(
            marks.first().map(|(_, route)| route),
            enabled.then_some(&target)
        );
    }
    let (other, events, _) = crate::demo::start("[]")?;
    other.send(Command::List).await?;
    assert!(matches!(next(&events).await, Event::Models(_)));
    assert!(matches!(next(&events).await, Event::Efforts(_)));
    assert!(matches!(next(&events).await, Event::Preferences(None, marks) if marks.is_empty()));
    assert!(matches!(next(&events).await, Event::Sessions(_)));
    assert!(matches!(next(&events).await, Event::PasteLimit(4096)));
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn local_probes_cancel_native_reads_and_resume_on_registration() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    const CHILD: &str = "EAGENT_TEST_CATALOG_ROOT";
    let Some(dir) = std::env::var_os(CHILD).map(PathBuf::from) else {
        let tmp = tempfile::tempdir()?;
        let agy = tmp.path().join("agy");
        fs::write(
            &agy,
            r#"#!/bin/sh
if [ -f hold ]; then
    : > "started-$1"
    exec /bin/sleep 30
fi
case "$*" in
    models) printf 'sample\tSample\n' ;;
    'usage --json') echo '{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Trial","buckets":[{"window":"5h","remaining_fraction":0.42,"reset_time":"2026-12-23T01:59:29Z"}]}]}}}' ;;
    *) exit 1 ;;
esac
"#,
        )?;
        fs::set_permissions(&agy, fs::Permissions::from_mode(0o700))?;
        let result = std::process::Command::new(std::env::current_exe()?)
            .arg("local_probes_cancel_native_reads_and_resume_on_registration")
            .env_clear()
            .env(CHILD, tmp.path())
            .env("PATH", tmp.path())
            .env("HOME", tmp.path())
            .env("EAGENT_CONFIG_DIR", tmp.path().join("config"))
            .output()?;
        assert!(result.status.success(), "{result:?}");
        assert!(tmp.path().join("started-usage").exists());
        return Ok(());
    };
    let root = dir.join("state");
    let service = Service::new(Store::open(Some(root.clone())).await?);
    let mut listener = Endpoint::new(&root)?.listen()?;
    let host = local_host(Endpoint::new(&root)?);
    let server = tokio::spawn(async move {
        let mut requests = JoinSet::new();
        for _ in 0..6 {
            let incoming = listener.accept().await?;
            let service = service.clone();
            requests.spawn(async move { service.serve(incoming.negotiate().await?).await });
        }
        while let Some(request) = requests.join_next().await {
            request??;
        }
        service.shutdown().await;
        Ok::<_, anyhow::Error>(())
    });
    let backend = BackendId::Antigravity;
    let mut probes = Probes::new(host.clone(), dir.clone());
    timeout(Duration::from_secs(8), async {
        assert!(host.installed_agents().await?.contains(&backend));
        fs::write(dir.join("hold"), [])?;
        probes.register(backend);
        while !dir.join("started-models").exists() || !dir.join("started-usage").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        probes.unregister(backend);
        fs::remove_file(dir.join("hold"))?;
        probes.register(backend);
        let mut saw_models = false;
        let mut saw_usage = false;
        for _ in 0..2 {
            match probes.next().await.unwrap() {
                Probe::Models(_, Ok(providers)) => {
                    host.save_model_catalog(backend, providers).await?;
                    let saved = Inspection::new(Some(root.clone()))
                        .detached_model_catalogs()
                        .await?;
                    saw_models = saved.iter().any(|(id, providers)| {
                        *id == backend && providers[0].models[0].id == "sample"
                    });
                }
                Probe::Usage(_, Some(windows)) => {
                    saw_usage = windows[0].remaining == 42
                        && windows[0].minutes == 300
                        && windows[0].reset_unix_ms.is_some()
                }
                _ => panic!("unexpected probe failure"),
            }
        }
        assert!(saw_models && saw_usage);
        server.await??;
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    Ok(())
}

#[tokio::test]
async fn offline_project_refusal_distinguishes_lease_from_empty_private_checkpoint() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("state");
    let cwd = tmp.path().join("project");
    std::fs::create_dir(&cwd)?;
    let store = Store::open(Some(root.clone())).await?;
    let id = ConversationId::random()?;
    let lease = store
        .create(id.clone(), cwd.clone(), "Saved".into())
        .await?;
    let drafts = root.join("private-drafts/client-test");
    std::fs::create_dir_all(&drafts)?;
    let checkpoint = drafts.join(format!("{}.json", id.as_str()));
    std::fs::write(&checkpoint, "")?;
    let (commands, inbox) = bounded(1);
    let (out, events) = bounded(1);
    let driver = tokio::spawn(run(
        root.clone(),
        Preferences::default(),
        inbox,
        out,
        None,
        false,
    ));
    let refusal = async || -> Result<String> {
        commands.send(Command::DeleteProject(cwd.clone())).await?;
        let Event::ProjectDeleted(path, Err(message)) = next(&events).await else {
            panic!("expected a refusal")
        };
        assert_eq!(path, cwd);
        Ok(message)
    };
    assert!(refusal().await?.contains(tr("占用", "in use")));
    drop(lease);
    assert!(refusal().await?.contains(tr("私有草稿", "private draft")));
    assert!(checkpoint.is_file());
    drop(store.acquire(id.clone()).await?);
    std::fs::remove_file(checkpoint)?;
    commands.send(Command::DeleteProject(cwd.clone())).await?;
    assert!(matches!(next(&events).await, Event::ProjectDeleted(path, Ok(())) if path == cwd));
    assert!(matches!(
        store.acquire(id).await,
        Err(storage::Error::Missing(_))
    ));
    assert!(cwd.is_dir());
    assert!(!root.join(".e-session-server.lock").exists());
    drop(commands);
    driver.await??;
    Ok(())
}

#[tokio::test]
async fn temporary_session_delete_releases_subscription_and_preserves_a_failed_workspace()
-> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("state");
    let store = Store::open(Some(root.clone())).await?;
    let service = Service::new(store.clone());
    let mut listener = Endpoint::new(&root)?.listen()?;
    let server = service.clone();
    let handler = tokio::spawn(async move {
        server
            .serve(listener.accept().await?.negotiate().await?)
            .await
    });
    let (commands, inbox) = bounded(8);
    let (out, events) = bounded(16);
    let inspection = Inspection::new(Some(root.clone()));
    let driver = tokio::spawn(run(root, Preferences::default(), inbox, out, None, false));
    let route = Route {
        backend: BackendId::Codex,
        model: None,
    };
    commands
        .send(Command::CreateTemporary(None, route.clone(), None))
        .await?;
    let Event::TemporaryCreated(info, _) = next(&events).await else {
        panic!("expected temporary session")
    };
    commands
        .send(Command::Attach {
            key: 1,
            restore: false,
            bot: false,
            cwd: info.cwd.clone(),
            route,
            existing: Some(info.id.clone()),
        })
        .await?;
    while !matches!(next(&events).await, Event::Control(1, true)) {}
    let file = info.cwd.join("open.txt");
    std::fs::write(&file, "work")?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)?;
        commands
            .send(Command::DeleteTemporary(1, info.id.clone()))
            .await?;
        loop {
            if let Event::TemporaryDeleted(1, result) = next(&events).await {
                assert!(result.is_err());
                break;
            }
        }
        assert!(file.exists());
        assert!(
            catalog::recent(&inspection)
                .await?
                .iter()
                .any(|r| r.id == info.id && r.temporary)
        );
        drop(locked);
    }
    commands.send(Command::DeleteTemporary(1, info.id)).await?;
    loop {
        if let Event::TemporaryDeleted(1, result) = next(&events).await {
            result.map_err(anyhow::Error::msg)?;
            break;
        }
    }
    assert!(!info.cwd.exists());
    assert!(catalog::recent(&inspection).await?.is_empty());
    drop(commands);
    driver.await??;
    handler.await??;
    service.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn workspace_bot_opens_by_saved_id_outside_the_ordinary_picker() -> Result<()> {
    use e_runtime::bot::Request;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("state");
    let store = Store::open(Some(root.clone())).await?;
    let service = Service::new(store);
    let mut listener = Endpoint::new(&root)?.listen()?;
    let server = service.clone();
    let handler = tokio::spawn(async move {
        let mut calls = JoinSet::new();
        for _ in 0..3 {
            let incoming = listener.accept().await?;
            let server = server.clone();
            calls.spawn(async move { server.serve(incoming.negotiate().await?).await });
        }
        while let Some(result) = calls.join_next().await {
            result??;
        }
        Ok::<_, anyhow::Error>(())
    });
    let (commands, inbox) = bounded(8);
    let (out, events) = bounded(32);
    let inspection = Inspection::new(Some(root.clone()));
    let driver = tokio::spawn(run(root, Preferences::default(), inbox, out, None, false));
    commands
        .send(Command::Bot(Request::Create {
            cwd: tmp.path().to_owned(),
        }))
        .await?;
    let Event::Bots(Request::Create { .. }, Ok(created)) = next(&events).await else {
        panic!("Bot creation failed")
    };
    let profile = &created.profiles[0];
    assert!(created.created);
    assert_eq!(
        profile.name,
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    assert_eq!(created.selected.as_ref(), Some(&profile.id));
    assert!(catalog::recent(&inspection).await?.is_empty());
    commands
        .send(Command::Attach {
            key: 7,
            restore: false,
            bot: true,
            cwd: profile.root.clone(),
            existing: Some(profile.id.clone()),
            route: Route {
                backend: BackendId::Pi,
                model: None,
            },
        })
        .await?;
    let mut attached = false;
    loop {
        match next(&events).await {
            Event::Attached(7, session) => {
                assert_eq!(session.id, profile.id);
                attached = true;
            }
            Event::Control(7, true) => break,
            _ => {}
        }
    }
    assert!(attached);
    commands
        .send(Command::Bot(Request::Visibility {
            id: profile.id.clone(),
            hidden: true,
        }))
        .await?;
    loop {
        if let Event::Bots(Request::Visibility { .. }, result) = next(&events).await {
            let hidden = result.map_err(anyhow::Error::msg)?;
            assert_eq!(hidden.profiles[0].id, profile.id);
            assert!(hidden.profiles[0].hidden);
            break;
        }
    }
    drop(commands);
    driver.await??;
    handler.await??;
    service.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn shared_history_takeover_and_rejection_without_native_activation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("state");
    let store = Store::open(Some(root.clone())).await?;
    let id = ConversationId::random()?;
    let conversation = store
        .create(id.clone(), tmp.path().into(), "test".into())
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
    let records = 2 * storage::PAGE_SIZE + 10;
    for i in 0..records {
        conversation
            .append(Record {
                id: RecordId::random()?,
                binding: binding.clone(),
                run: Some(storage::RunId::random()?),
                native_item: None,
                content: RecordContent::User {
                    text: i.to_string(),
                },
                attachments: Vec::new(),
            })
            .await?;
    }
    use e_runtime::shared_session::{BtwExchange, BtwState};
    conversation
        .append(Record {
            id: RecordId::random()?,
            binding,
            run: None,
            native_item: None,
            content: RecordContent::Btw {
                exchange: BtwExchange {
                    question: "display only".into(),
                    state: BtwState::Pending,
                },
            },
            attachments: Vec::new(),
        })
        .await?;
    drop(conversation);
    let prefs = toml::from_str(
        r#"
        paste_file_bytes = 12345
        startup_model = { agent = "codex", provider = "provider", model = "desktop" }
        [[runtime_models]]
        backend = "codex"
        model_default_efforts = [{ provider = "provider", model = "desktop", effort = "high" }]
        model_marks = [{ letter = "d", provider = "provider", model = "desktop" }, { letter = "s", provider = "provider", model = "stale" }]
    "#,
    )?;
    let inspection = Inspection::new(Some(root.clone()));
    let mut discovery = Catalog::new(&inspection, Preferences::default()).await?;
    let host = local_host(Endpoint::new(&root)?);
    let service = Service::new(store);
    let mut listener = Endpoint::new(&root)?.listen()?;
    let server = service.clone();
    let (stop, mut stopped) = tokio::sync::oneshot::channel();
    let handlers = tokio::spawn(async move {
        let mut tasks = JoinSet::new();
        loop {
            let server = server.clone();
            let incoming = tokio::select! {
                _ = &mut stopped => break,
                incoming = listener.accept() => incoming?,
            };
            tasks.spawn(async move { server.serve(incoming.negotiate().await?).await });
        }
        while let Some(task) = tasks.join_next().await {
            task??;
        }
        Ok::<_, anyhow::Error>(())
    });
    discovery
        .replace(
            &host,
            BackendId::Codex,
            vec![ModelProvider {
                id: "provider".into(),
                name: "Provider".into(),
                models: vec![e_runtime::agent::ModelDescriptor {
                    id: "desktop".into(),
                    name: "Desktop".into(),
                    context_window: None,
                    description: None,
                    reasoning: Some(e_runtime::agent::ModelReasoning {
                        efforts: vec![e_runtime::agent::ReasoningEffort {
                            id: "high".into(),
                            name: "High".into(),
                            description: None,
                        }],
                        default_effort: None,
                    }),
                }],
            }],
            false,
            None,
        )
        .await?;
    discovery
        .replace(
            &host,
            BackendId::Cursor,
            vec![ModelProvider {
                id: "cursor".into(),
                name: "Cursor".into(),
                models: vec![e_runtime::agent::ModelDescriptor {
                    id: "native-variant".into(),
                    name: "Native variant".into(),
                    context_window: None,
                    description: None,
                    reasoning: None,
                }],
            }],
            false,
            None,
        )
        .await?;
    let cursor_catalog = Catalog::new(&inspection, Preferences::default()).await?;
    let (commands, inbox) = bounded(8);
    let (out, events) = bounded(8);
    let driver = tokio::spawn(run(root, prefs, inbox, out, None, false));
    let (reply, dialogue) = tokio::sync::oneshot::channel();
    commands
        .send(Command::ReadDictationContext(id.as_str().to_owned(), reply))
        .await?;
    let dialogue = timeout(Duration::from_secs(5), dialogue).await??;
    assert_eq!(
        dialogue.last().map(|message| message.text.as_str()),
        Some((records - 1).to_string().as_str())
    );
    commands.send(Command::List).await?;
    let Event::Models(routes) = next(&events).await else {
        panic!("missing routes")
    };
    assert!(
        routes
            .iter()
            .any(|r| r.backend == BackendId::Cursor && r.model.is_none())
    );
    let cursor = routes
        .iter()
        .find(|r| r.backend == BackendId::Cursor && r.model.is_some())
        .expect("desktop Cursor route from detached catalog");
    assert!(
        matches!(cursor_catalog.target(tmp.path().to_owned(), cursor.clone(), None)?,
        AttachTarget::NewCursor { cwd: Some(cwd), route: Some(model), .. }
        if cwd == tmp.path() && model.provider == "cursor" && model.model == "native-variant")
    );
    assert_eq!(routes[0].backend, BackendId::Codex);
    let startup = routes[0].model.as_ref().unwrap();
    assert_eq!(startup.model, "desktop");
    assert_eq!(startup.reasoning_effort.as_deref(), Some("high"));
    let Event::Efforts(choices) = next(&events).await else {
        panic!("missing efforts")
    };
    assert_eq!(choices, vec![(routes[0].clone(), vec!["high".into()])]);
    let Event::Preferences(Some(explicit), marks) = next(&events).await else {
        panic!("missing preferences")
    };
    assert_eq!(explicit.model.unwrap().model, "desktop");
    assert_eq!(marks, vec![('d', routes[0].clone())]);
    assert!(
        !routes
            .iter()
            .any(|r| r.model.as_ref().is_some_and(|m| m.model == "stale"))
    );
    assert!(
        matches!(next(&events).await, Event::Bots(e_runtime::bot::Request::List, Ok(snapshot)) if snapshot.profiles.is_empty())
    );
    assert!(matches!(next(&events).await, Event::Activity(_)));
    let Event::Sessions(rows) = next(&events).await else {
        panic!("missing history")
    };
    assert_eq!(rows[0].id, id.as_str());
    assert!(matches!(next(&events).await, Event::PasteLimit(12345)));
    let mut screens = [Screen::default(), Screen::default()];
    for key in [1, 2] {
        commands
            .send(Command::Attach {
                key,
                restore: true,
                bot: false,
                existing: Some(rows[0].id.clone()),
                cwd: PathBuf::new(),
                route: rows[0].route.clone(),
            })
            .await?;
        let mut controller = None;
        loop {
            match next(&events).await {
                Event::Control(k, role) if k == key => controller = Some(role),
                Event::Transcript(k, batch) if k == key => {
                    assert!(batch.older && batch.origin == TranscriptOrigin::History);
                    let items = screens[key as usize - 1].receive(batch);
                    if items.len() < 50 {
                        continue;
                    }
                    assert!(
                        matches!(items, [.., Item::User(text), Item::Btw(BtwExchange {
                        question, state: BtwState::Interrupted,
                    })] if text == &(records - 1).to_string() && question == "display only")
                    );
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(controller, Some(key == 1));
    }
    commands.send(Command::Older(1)).await?;
    loop {
        if let Event::Transcript(1, batch) = next(&events).await {
            assert!(batch.origin == TranscriptOrigin::History);
            let older = batch.older;
            let items = screens[0].receive(batch);
            if older {
                continue;
            }
            let text: Vec<_> = items
                .iter()
                .filter_map(|item| {
                    if let Item::User(text) = item {
                        Some(text.as_str())
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(
                text,
                (0..records).map(|i| i.to_string()).collect::<Vec<_>>()
            );
            break;
        }
    }
    commands
        .send(Command::Resync(1, screens[0].index.view))
        .await?;
    loop {
        if let Event::Transcript(1, batch) = next(&events).await {
            let mut rebuilt = Screen::default();
            assert!(rebuilt.receive(batch) == screens[0].items);
            break;
        }
    }
    commands.send(Command::TakeControl(2)).await?;
    let (mut lost, mut gained) = (false, false);
    while !lost || !gained {
        match next(&events).await {
            Event::Control(1, false) => lost = true,
            Event::Control(2, true) => gained = true,
            _ => {}
        }
    }
    commands.send(Command::Older(2)).await?;
    while !matches!(
        next(&events).await,
        Event::Transcript(2, batch) if !batch.older && batch.origin == TranscriptOrigin::History
    ) {}
    let draft = "/btw  not yet attached";
    commands.send(Command::Btw(2, draft.into())).await?;
    loop {
        if let Event::Rejected(2, text, reason, NoticeSource::Service) = next(&events).await {
            assert_eq!(text, draft);
            assert!(reason.contains("attached agent"), "{reason}");
            break;
        }
    }
    commands.send(Command::Detach(1)).await?;
    commands.send(Command::Detach(2)).await?;
    drop(commands);
    timeout(Duration::from_secs(5), driver).await???;
    let _ = stop.send(());
    timeout(Duration::from_secs(5), handlers).await???;
    service.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn native_commands_use_the_advertising_pi_binding_and_acknowledge_only_on_reply() -> Result<()>
{
    use e_runtime::{agent::Skill, shared_session::NativeControl};

    let tmp = tempfile::tempdir()?;
    let endpoint = Endpoint::new(tmp.path().join("service"))?;
    let mut listener = endpoint.listen()?;
    let (commands, rx) = bounded(8);
    let (out, events) = bounded(16);
    let (models, _updates) = bounded(1);
    let peer = tokio::spawn(async move {
        let target = AttachTarget::Existing {
            conversation: "test".into(),
            cursor: None,
        };
        subscribe(
            &local_host(endpoint),
            target,
            1,
            &rx,
            &out,
            models,
            OpenOptions::default(),
        )
        .await
    });
    let mut ipc = listener.accept().await?.negotiate().await?;
    let Some(ClientMessage::AttachWithPrompts {
        frontend: e_runtime::prompt::Frontend::Desktop,
        continuity: Some(original),
        ..
    }) = ipc.recv().await?
    else {
        panic!("missing initial Desktop registration");
    };
    assert!(original.previous.is_none());
    registration(&mut ipc).await?;
    let binding = Binding {
        instance: 1,
        epoch: 5,
    };
    ipc.send(&ServerMessage::Attached {
        conversation: "test".into(),
        backend: BackendId::Pi,
        route: None,
        cwd: tmp.path().into(),
        title: "test".into(),
        seed_draft: None,
        stream: "test".into(),
        mode: AttachMode::Snapshot {
            durable_through: 0,
            state_events: 1,
        },
        sequence: 0,
        replay_through: 0,
        control: Control {
            generation: 7,
            controller: true,
        },
        permissions: Default::default(),
        worktree_count: 0,
        binding: Some(binding),
        before: None,
        worktree_discovery_us: None,
    })
    .await?;
    ipc.send(&ServerMessage::History {
        before: None,
        entries: vec![],
    })
    .await?;
    ipc.send(&ServerMessage::SnapshotEvent {
        event: AgentEvent::Catalog(CatalogEvent::Skills(vec![Skill {
            name: "review".into(),
            description: "Review".into(),
        }])),
    })
    .await?;
    let mut catalog = None;
    let mut view = None;
    let mut input = None;
    loop {
        match next(&events).await {
            Event::AssignmentInput(1, signal) => input = Some(signal),
            Event::Directory(1, directory) => catalog = directory,
            Event::Transcript(1, batch) => view = Some(batch.view),
            Event::State(1, Status::Idle) => break,
            _ => {}
        }
    }
    let catalog = catalog.expect("Pi catalog");
    for backend in BackendId::ALL {
        assert!(
            matches!(catalog.action(backend," /compact ",PromptDelivery::Asap),Ok(Action::NativeControl{control:NativeControl::Compact{instructions}}) if instructions.is_empty())
        );
        for line in [
            "/compact notes",
            "/compact unset-model",
            "/reload",
            "/skill:review",
        ] {
            assert_eq!(
                catalog.action(backend, line, PromptDelivery::Asap).is_ok(),
                backend == BackendId::Pi,
                "{backend:?}: {line}"
            );
        }
    }
    ipc.send(&ServerMessage::Update {
        sequence: 1,
        update: Update::Submissions(vec![
            e_runtime::shared_session::Submission {
                id: 41,
                route: Route {
                    backend: BackendId::Pi,
                    model: None,
                },
                delivery: PromptDelivery::Asap,
                text: "in flight".into(),
                record: None,
                phase: e_runtime::shared_session::SubmissionPhase::Dispatched,
                agent_transition: false,
                display: None,
            },
            e_runtime::shared_session::Submission {
                id: 40,
                route: Route {
                    backend: BackendId::Pi,
                    model: None,
                },
                delivery: PromptDelivery::AfterTurn,
                text: "original".into(),
                record: None,
                phase: e_runtime::shared_session::SubmissionPhase::Waiting,
                agent_transition: false,
                display: None,
            },
        ]),
    })
    .await?;
    assert!(matches!(next(&events).await, Event::Synchronized(1, stream) if stream == "test"));
    let Event::Queue(1, entries) = next(&events).await else {
        panic!("no waiting submission")
    };
    commands.send(Command::Interrupt(1)).await?;
    let Some(ClientMessage::Act {
        id: withdrawal,
        action:
            Action::WithdrawAsap {
                submission: 41,
                confirmation: None,
            },
        ..
    }) = timeout(Duration::from_secs(5), ipc.recv()).await??
    else {
        panic!("Esc skipped the in-flight steer")
    };
    commands.send(Command::StopMain(1)).await?;
    let Some(ClientMessage::Act {
        id: stop,
        action: Action::StopMain,
        ..
    }) = timeout(Duration::from_secs(5), ipc.recv()).await??
    else {
        panic!("stop blocked by withdrawal or attempted another cancellation")
    };
    ipc.send(&ServerMessage::Reply {
        id: stop,
        error: None,
    })
    .await?;
    ipc.send(&ServerMessage::Reply {
        id: withdrawal,
        error: Some("too late".into()),
    })
    .await?;
    loop {
        if let Event::Notification(notice) =
            timeout(Duration::from_secs(5), events.recv()).await??
        {
            assert_eq!(notice.text, "too late");
            break;
        }
    }
    commands
        .send(Command::Edit(1, entries[1].clone(), "edited".into()))
        .await?;
    let Some(ClientMessage::Act {
        id,
        binding: Some(owner),
        generation: 7,
        action:
            Action::EditQueuedPrompt {
                submission: 40,
                expected,
                text,
            },
    }) = timeout(Duration::from_secs(5), ipc.recv()).await??
    else {
        panic!("missing fenced edit")
    };
    assert_eq!(owner, binding);
    assert_eq!((expected.as_str(), text.as_str()), ("original", "edited"));
    ipc.send(&ServerMessage::Reply { id, error: None }).await?;
    loop {
        if let Event::Edited(1, result) = next(&events).await {
            assert_eq!(result.unwrap(), "edited");
            break;
        }
    }
    for delivery in [PromptDelivery::Asap, PromptDelivery::AfterTurn] {
        commands
            .send(Command::Send(
                1,
                "draft".into(),
                Route {
                    backend: BackendId::Pi,
                    model: None,
                },
                delivery,
            ))
            .await?;
        let Some(ClientMessage::Act {
            id,
            action: Action::Submit {
                delivery: received, ..
            },
            ..
        }) = timeout(Duration::from_secs(5), ipc.recv()).await??
        else {
            panic!("expected submission")
        };
        assert_eq!(received, delivery);
        ipc.send(&ServerMessage::Reply { id, error: None }).await?;
        assert!(matches!(next(&events).await, Event::Accepted(1, None)));
    }
    for input in ["/unknown", "/skill:missing"] {
        commands
            .send(Command::Native(
                1,
                input.into(),
                catalog.clone(),
                PromptDelivery::Asap,
            ))
            .await?;
        assert!(
            matches!(next(&events).await, Event::Rejected(1, text, _, NoticeSource::Local) if text == input)
        );
    }
    for input in [
        "/skill:review check\nthis",
        "/skill review check\nthis",
        "/reload",
    ] {
        commands
            .send(Command::Native(
                1,
                input.into(),
                catalog.clone(),
                PromptDelivery::AfterTurn,
            ))
            .await?;
        let Some(ClientMessage::Act {
            id,
            binding: Some(current),
            generation: 7,
            action,
        }) = timeout(Duration::from_secs(5), ipc.recv()).await??
        else {
            panic!("expected a fenced mutation")
        };
        assert_eq!(current, binding);
        if input == "/reload" {
            assert!(matches!(
                action,
                Action::NativeControl {
                    control: NativeControl::Reload
                }
            ));
            ipc.send(&ServerMessage::Reply {
                id,
                error: Some("busy".into()),
            })
            .await?;
            assert!(
                matches!(next(&events).await, Event::Rejected(1, text, reason, NoticeSource::Service) if text == input && reason == "busy")
            );
        } else {
            assert!(
                matches!(action, Action::SubmitRecord { text, delivery:PromptDelivery::AfterTurn, restore_route: false, .. } if text == input)
            );
            ipc.send(&ServerMessage::Reply { id, error: None }).await?;
            assert!(matches!(next(&events).await, Event::Accepted(1, None)));
        }
    }
    commands
        .send(Command::Rename(1, Some("new title".into())))
        .await?;
    let Some(ClientMessage::Act {
        id,
        action: Action::Rename { .. },
        ..
    }) = timeout(Duration::from_secs(5), ipc.recv()).await??
    else {
        panic!("expected the independent rename request");
    };
    ipc.send(&ServerMessage::Reply {
        id,
        error: Some("rename denied".into()),
    })
    .await?;
    let Event::Notification(notice) = timeout(Duration::from_secs(5), events.recv()).await?? else {
        panic!("a transient private reply changed transcript or submission state");
    };
    assert_eq!(
        (
            notice.source,
            notice.kind,
            notice.chat,
            notice.text.as_str()
        ),
        (
            NoticeSource::Service,
            Kind::Transient,
            Some(1),
            "rename denied"
        )
    );
    ipc.send(&ServerMessage::Update {
        sequence: 2,
        update: Update::Binding(Some(Binding {
            epoch: 6,
            ..binding
        })),
    })
    .await?;
    let Event::Directory(1, Some(replacement)) = next(&events).await else {
        panic!("missing replacement catalog")
    };
    assert!(replacement.skills.is_empty());
    commands
        .send(Command::Native(
            1,
            "/reload".into(),
            catalog,
            PromptDelivery::Asap,
        ))
        .await?;
    loop {
        tokio::select! {
            event = next(&events) => if let Event::Rejected(1, text, _, NoticeSource::Local) = event {
                assert_eq!(text, "/reload");
                break;
            },
            _ = ipc.recv::<ClientMessage>() => panic!("a stale command reached the replacement binding"),
        }
    }
    let fence = e_runtime::bot::Stop {
        owner: "a".repeat(32),
        task: "b".repeat(32),
        dispatch: "c".repeat(32),
    };
    let input = input.context("local controller input signal")?;
    for pending in [true, false] {
        // Fill the subscription queue without yielding to its reader.
        while !commands.is_full() {
            commands.try_send(Command::Older(1))?;
        }
        for value in [pending, !pending, pending] {
            input.send(value)?;
        }
        assert!(
            matches!(timeout(Duration::from_secs(5), ipc.recv()).await??,
            Some(ClientMessage::AssignmentInput { generation: 7, pending: value }) if value == pending)
        );
    }
    let stop_card = || Command::StopAssignment(1, fence.clone(), replacement.clone());
    commands.send(stop_card()).await?;
    let Some(ClientMessage::Act {
        id,
        generation: 7,
        binding: Some(Binding { epoch: 6, .. }),
        action: Action::StopAssignment { task },
    }) = timeout(Duration::from_secs(5), ipc.recv()).await??
    else {
        panic!("card did not send an assignment-scoped stop")
    };
    assert_eq!(task, fence);
    ipc.send(&ServerMessage::Reply {
        id,
        error: Some("assignment retired".into()),
    })
    .await?;
    async fn stop_notice(events: &Events, source: NoticeSource) -> Result<()> {
        loop {
            if let Event::Notification(notice) =
                timeout(Duration::from_secs(5), events.recv()).await??
            {
                assert_eq!(
                    (notice.source, notice.kind, notice.chat),
                    (source, Kind::Stop, Some(1))
                );
                return Ok(());
            }
        }
    }
    stop_notice(&events, NoticeSource::Service).await?;
    let route = Route {
        backend: BackendId::Pi,
        model: None,
    };
    commands
        .send(Command::Send(
            1,
            "lost reply".into(),
            route.clone(),
            PromptDelivery::Asap,
        ))
        .await?;
    assert!(
        matches!(timeout(Duration::from_secs(5), ipc.recv()).await??,
        Some(ClientMessage::Act { action: Action::Submit { text, .. }, .. }) if text == "lost reply")
    );
    ipc.send(&ServerMessage::Update {
        sequence: 4,
        update: Update::Title("gap".into()),
    })
    .await?;
    let mut again = timeout(Duration::from_secs(5), listener.accept())
        .await??
        .negotiate()
        .await?;
    let Some(ClientMessage::AttachWithPrompts {
        target: AttachTarget::Existing {
            cursor: Some(cursor),
            ..
        },
        frontend: e_runtime::prompt::Frontend::Desktop,
        continuity: Some(resumed),
    }) = again.recv().await?
    else {
        panic!("missing Desktop resume registration");
    };
    assert_eq!(cursor.sequence, 2);
    assert!(resumed.previous == Some(original.current) && resumed.current != original.current);
    registration(&mut again).await?;
    again
        .send(&ServerMessage::Attached {
            conversation: "test".into(),
            backend: BackendId::Pi,
            route: None,
            cwd: tmp.path().into(),
            title: "test".into(),
            seed_draft: None,
            stream: "test".into(),
            mode: AttachMode::Resume,
            worktree_count: 0,
            sequence: 2,
            replay_through: 2,
            control: Control {
                generation: 9,
                controller: true,
            },
            permissions: Default::default(),
            binding: Some(Binding {
                epoch: 6,
                ..binding
            }),
            before: None,
            worktree_discovery_us: None,
        })
        .await?;
    let mut rejected = Vec::new();
    loop {
        match next(&events).await {
            Event::DeliveryUnknown(1, text, _) => rejected.push(text),
            Event::Accepted(1, _) | Event::Rejected(..) => panic!("lost reply was settled"),
            Event::Control(1, true) => break,
            _ => {}
        }
    }
    assert_eq!(rejected, ["lost reply"]);
    let resumed_input = loop {
        if let Event::AssignmentInput(1, signal) = next(&events).await {
            break signal;
        }
    };
    assert!(input.send(true).is_err());
    resumed_input.send(true)?;
    assert!(matches!(
        timeout(Duration::from_secs(5), again.recv()).await??,
        Some(ClientMessage::AssignmentInput {
            generation: 9,
            pending: true
        })
    ));
    // Same binding, new control generation: a card clicked before reconnect must not follow it.
    commands.send(stop_card()).await?;
    tokio::select! {
        result = stop_notice(&events, NoticeSource::Local) => result?,
        _ = again.recv::<ClientMessage>() => panic!("old assignment stop reached the new controller"),
    }
    commands
        .send(Command::Send(
            1,
            "new input".into(),
            route,
            PromptDelivery::Asap,
        ))
        .await?;
    assert!(
        matches!(timeout(Duration::from_secs(5), again.recv()).await??,
        Some(ClientMessage::Act { generation: 9, action: Action::Submit { text, .. }, .. }) if text == "new input")
    );
    for (sequence, diagnostic) in [(3, "Worker failed"), (4, "Cleanup failed")] {
        again
            .send(&ServerMessage::Update {
                sequence,
                update: Update::Failure(diagnostic.into()),
            })
            .await?;
    }
    again
        .send(&ServerMessage::Update {
            sequence: 5,
            update: Update::Title("After failure".into()),
        })
        .await?;
    while !matches!(next(&events).await, Event::Title(1, _)) {}
    commands
        .send(Command::Resync(1, view.context("initial transcript view")?))
        .await?;
    loop {
        if let Event::Transcript(1, batch) = next(&events).await
            && batch.reset()
        {
            let mut screen = Screen::default();
            let diagnostics: Vec<_> = screen
                .receive(batch)
                .iter()
                .filter_map(|item| match item {
                    Item::Failure { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(diagnostics, ["Worker failed", "Cleanup failed"]);
            break;
        }
    }
    for (sequence, controller) in [(6, false), (7, true)] {
        again
            .send(&ServerMessage::Update {
                sequence,
                update: Update::Control(Control {
                    generation: sequence + 4,
                    controller,
                }),
            })
            .await?;
        while !matches!(next(&events).await, Event::Control(1, role) if role == controller) {}
    }
    let regained_input = loop {
        if let Event::AssignmentInput(1, signal) = next(&events).await {
            break signal;
        }
    };
    assert!(resumed_input.send(false).is_err());
    regained_input.send(true)?;
    assert!(matches!(
        timeout(Duration::from_secs(5), again.recv()).await??,
        Some(ClientMessage::AssignmentInput {
            generation: 11,
            pending: true
        })
    ));
    peer.abort();
    Ok(())
}

#[tokio::test]
async fn stale_click_cannot_answer_a_replacement_and_final_replaces_stream() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let endpoint = Endpoint::new(tmp.path().join("service"))?;
    let mut listener = endpoint.listen()?;
    let (commands, rx) = bounded(8);
    let (out, events) = bounded(16);
    let (models, _updates) = bounded(1);
    let peer = tokio::spawn(async move {
        let target = AttachTarget::Existing {
            conversation: "test".into(),
            cursor: None,
        };
        subscribe(
            &local_host(endpoint),
            target,
            1,
            &rx,
            &out,
            models,
            OpenOptions::default(),
        )
        .await
    });
    let mut ipc = listener.accept().await?.negotiate().await?;
    assert!(matches!(
        ipc.recv().await?,
        Some(ClientMessage::AttachWithPrompts {
            frontend: e_runtime::prompt::Frontend::Desktop,
            ..
        })
    ));
    registration(&mut ipc).await?;
    let binding = Binding {
        instance: 3,
        epoch: 5,
    };
    ipc.send(&ServerMessage::Attached {
        conversation: "test".into(),
        backend: BackendId::Codex,
        route: None,
        cwd: tmp.path().into(),
        title: "test".into(),
        seed_draft: None,
        stream: "test".into(),
        mode: AttachMode::Snapshot {
            durable_through: 0,
            state_events: 1,
        },
        sequence: 0,
        replay_through: 0,
        control: Control {
            generation: 8,
            controller: true,
        },
        permissions: Default::default(),
        worktree_count: 0,
        binding: Some(binding),
        before: None,
        worktree_discovery_us: None,
    })
    .await?;
    ipc.send(&ServerMessage::History {
        before: None,
        entries: vec![],
    })
    .await?;
    ipc.send(&ServerMessage::SnapshotEvent {
        event: AgentEvent::Catalog(CatalogEvent::Models {
            providers: vec![ModelProvider {
                id: "local".into(),
                name: "Local".into(),
                models: vec![e_runtime::agent::ModelDescriptor {
                    id: "active".into(),
                    name: "Active".into(),
                    context_window: Some(200_000),
                    description: None,
                    reasoning: None,
                }],
            }],
            current: Some(e_runtime::agent::ModelSelection {
                provider: "local".into(),
                model: "active".into(),
                reasoning_effort: None,
            }),
        }),
    })
    .await?;
    let mut screen = Screen::default();
    let mut clicks = Vec::new();
    for sequence in [1, 2] {
        let key = ApprovalKey {
            binding,
            request_id: sequence.to_string(),
        };
        let review = ApprovalReview {
            automation: None,
            key,
            action: ApprovalAction::Command,
            scope: ApprovalScope::Once,
            fields: vec![ApprovalField {
                label: "command".into(),
                value: format!("echo {sequence}"),
            }],
            reason: None,
            policy_reason: Some(e_runtime::ApprovalReason::ManualPolicy),
            child_task: None,
        };
        let ask = InteractionEvent::Approval {
            id: sequence.to_string(),
            capability: ToolCapability::Command,
            label: "shell".into(),
            reason: "check".into(),
            review: Some(review),
        };
        ipc.send(&ServerMessage::Update {
            sequence,
            update: Update::Agent(AgentEvent::Interaction(ask)),
        })
        .await?;
        loop {
            let event = next(&events).await;
            if let Event::Transcript(1, batch) = event {
                screen.receive(batch);
            } else if let Event::Decision(
                1,
                Some((nonce, crate::port::DecisionReview::Standard(text))),
            ) = event
            {
                assert_eq!(text.heading, "shell");
                let policy = crate::i18n::tr(
                    "手动审批模式需要你作出决定。",
                    "Manual approval requires your decision.",
                );
                assert_eq!(text.details, format!("{policy}\ncheck"));
                let tool = text.tool.unwrap();
                assert_eq!(tool.scope, ApprovalScope::Once);
                assert_eq!(tool.fields[0].value, format!("echo {sequence}"));
                clicks.push(nonce);
                break;
            }
        }
    }
    commands.send(Command::Decide(1, clicks[0], true)).await?;
    commands.send(Command::Decide(1, clicks[1], false)).await?;
    let Some(ClientMessage::Act {
        id,
        generation: 8,
        binding: Some(current),
        action:
            Action::DecideApproval {
                key,
                decision: ApprovalDecision::Deny,
            },
        ..
    }) = timeout(Duration::from_secs(5), ipc.recv()).await??
    else {
        panic!("wrong approval or generation")
    };
    assert_eq!(current, binding);
    assert_eq!(key.request_id, "2");
    ipc.send(&ServerMessage::Reply {
        id,
        error: Some("not delivered".into()),
    })
    .await?;
    let mut retry = None;
    loop {
        match timeout(Duration::from_secs(5), events.recv()).await?? {
            Event::Decision(1, Some((nonce, crate::port::DecisionReview::Standard(text)))) => {
                assert_eq!(text.tool.unwrap().fields[0].value, "echo 2");
                assert_ne!(nonce, clicks[1]);
                retry = Some(nonce);
            }
            Event::DecisionFailed(1, reason) if reason == "not delivered" => break,
            _ => {}
        }
    }
    let retry = retry.context("decision failure must follow the renewed review")?;
    commands.send(Command::Decide(1, retry, true)).await?;
    assert!(
        matches!(timeout(Duration::from_secs(5), ipc.recv()).await??,
        Some(ClientMessage::Act {action: Action::DecideApproval { key: accepted, decision: ApprovalDecision::Approve }, ..}) if accepted == key)
    );
    let facts = [
        TimelineFact::AssistantChunk {
            text: "partial".into(),
            reasoning: "thinking".into(),
            turn: Some(1),
            step: Some(1),
            usage: Some(TokenUsage {
                input_tokens: 60_000,
                cache_read_tokens: 10_000,
                ..Default::default()
            }),
        },
        TimelineFact::AssistantMessage {
            saved_sequence: None,
            text: "final".into(),
            reasoning: String::new(),
            content: vec![],
            turn: Some(1),
            step: Some(1),
            usage: None,
        },
    ];
    for (offset, fact) in facts.into_iter().enumerate() {
        let record = TimelineRecord {
            sequence: None,
            time_ms: None,
            surface: None,
            source_sequences: vec![],
            fact,
        };
        ipc.send(&ServerMessage::Update {
            sequence: offset as u64 + 3,
            update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
        })
        .await?;
    }
    let mut context = None;
    loop {
        let event = timeout(Duration::from_secs(5), events.recv()).await??;
        if let Event::ContextUsage(1, usage) = event {
            context = usage;
            continue;
        }
        if let Event::Transcript(1, batch) = event {
            let items = screen.receive(batch);
            if !matches!(items.last(), Some(Item::Answer(answer)) if answer.text == "final") {
                continue;
            }
            assert!(
                matches!(items, [Item::Thinking(reason), Item::Answer(_)] if reason.text == "thinking")
            );
            break;
        }
    }
    assert_eq!(context.as_deref(), Some("35%/200k"));
    drop(ipc);
    let mut resumed = timeout(Duration::from_secs(5), listener.accept())
        .await??
        .negotiate()
        .await?;
    let Some(ClientMessage::AttachWithPrompts {
        frontend: e_runtime::prompt::Frontend::Desktop,
        target:
            AttachTarget::Existing {
                conversation,
                cursor: None,
            },
        ..
    }) = resumed.recv().await?
    else {
        panic!("unknown approval delivery requires an authoritative snapshot")
    };
    registration(&mut resumed).await?;
    assert_eq!(conversation, "test");
    resumed
        .send(&ServerMessage::Attached {
            conversation,
            backend: BackendId::Codex,
            route: None,
            cwd: tmp.path().into(),
            title: "test".into(),
            seed_draft: None,
            stream: "test".into(),
            mode: AttachMode::Snapshot {
                durable_through: 0,
                state_events: 0,
            },
            worktree_count: 0,
            sequence: 4,
            replay_through: 4,
            control: Control {
                generation: 10,
                controller: true,
            },
            permissions: Default::default(),
            binding: Some(binding),
            before: None,
            worktree_discovery_us: None,
        })
        .await?;
    resumed
        .send(&ServerMessage::History {
            before: None,
            entries: vec![],
        })
        .await?;
    while !matches!(
        timeout(Duration::from_secs(5), events.recv()).await??,
        Event::Control(1, true)
    ) {}
    commands.send(Command::Interrupt(1)).await?;
    let Some(ClientMessage::Act {
        id,
        generation: 10,
        binding: Some(current),
        action: Action::Interrupt,
    }) = timeout(Duration::from_secs(5), resumed.recv()).await??
    else {
        panic!("expected a main-session interrupt");
    };
    assert_eq!(current, binding);
    resumed
        .send(&ServerMessage::Reply { id, error: None })
        .await?;
    for (sequence, task) in [(5, "first"), (6, "second")] {
        resumed
            .send(&ServerMessage::Update {
                sequence,
                update: Update::ChildTask(ChildTaskStatus {
                    group: None,
                    watch_target: None,
                    command_log: None,
                    worktree_branch: None,
                    task: task.into(),
                    label: "same label".into(),
                    backend: BackendId::Pi,
                    model: None,
                    started_unix_ms: 0,
                    retrying: false,
                    command: false,
                    finished_unix_ms: None,
                }),
            })
            .await?;
    }
    for (sequence, agent, expected) in [
        (7, AgentStatus::Running, Status::Working),
        (8, AgentStatus::Idle, Status::ChildrenOnly),
    ] {
        resumed
            .send(&ServerMessage::Update {
                sequence,
                update: Update::Agent(AgentEvent::Session(SessionEvent::Status(agent))),
            })
            .await?;
        let mut input = None;
        loop {
            match next(&events).await {
                Event::InputMode(1, mode) => input = Some(mode),
                Event::State(1, status) if status == expected => break,
                _ => {}
            }
        }
        use e_runtime::composer::ComposerMode;
        assert_eq!(
            input,
            Some(if sequence == 7 {
                ComposerMode::FollowUp
            } else {
                ComposerMode::Ordinary
            })
        );
    }
    commands
        .send(Command::CancelChild(1, "second".into()))
        .await?;
    let Some(ClientMessage::Act {
        id,
        generation: 10,
        binding: Some(current),
        action: Action::CancelChild { task },
    }) = timeout(Duration::from_secs(5), resumed.recv()).await??
    else {
        panic!("expected a child stop")
    };
    assert_eq!(current, binding);
    assert_eq!(task, "second");
    resumed
        .send(&ServerMessage::Reply { id, error: None })
        .await?;

    let trust_key = e_runtime::shared_session::WorkspaceTrustKey {
        candidate: Binding {
            instance: binding.instance,
            epoch: binding.epoch + 1,
        },
        submission: 12,
    };
    let path = tmp.path().join("信任测试 with spaces");
    let workspace = path.to_str().unwrap().to_owned();
    resumed
        .send(&ServerMessage::WorkspaceTrustRequired {
            review: e_runtime::shared_session::WorkspaceTrustReview {
                key: trust_key,
                generation: 10,
                source: Some(binding),
                workspace: workspace.clone(),
            },
        })
        .await?;
    let nonce = loop {
        if let Event::Decision(
            1,
            Some((
                nonce,
                crate::port::DecisionReview::WorkspaceTrust {
                    workspace: displayed,
                },
            )),
        ) = next(&events).await
        {
            assert_eq!(displayed, workspace);
            break nonce;
        }
    };
    commands.send(Command::Decide(1, nonce, true)).await?;
    assert!(
        matches!(timeout(Duration::from_secs(5), resumed.recv()).await??,
        Some(ClientMessage::Act { generation: 10, binding: Some(source), action: Action::DecideWorkspaceTrust { key, trust: true }, .. }) if key == trust_key && source == binding)
    );
    resumed
        .send(&ServerMessage::Error {
            message: "done".into(),
        })
        .await?;
    assert!(timeout(Duration::from_secs(5), peer).await??.is_err());
    Ok(())
}
