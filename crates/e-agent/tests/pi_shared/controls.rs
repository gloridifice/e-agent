use super::*;
use e_runtime::{
    agent::{CatalogEvent, ModelSelection},
    shared_session::{Control, NativeControl, Route},
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

fn control(control: NativeControl) -> Action {
    Action::NativeControl { control }
}

pub(super) async fn settled(client: &mut Connection) {
    loop {
        match next(client).await {
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Session(SessionEvent::ControlPending(false))),
                ..
            } => return,
            ServerMessage::Update {
                update: Update::ContextRecovery(notice),
                ..
            } => {
                panic!("control reported context recovery: {notice:?}")
            }
            _ => (),
        }
    }
}

struct Snapshot {
    control: Control,
    pending: bool,
    route: Route,
    current: Option<ModelSelection>,
}

async fn attach_existing(endpoint: &Endpoint, conversation: &str) -> (Connection, u64, bool) {
    let (client, snapshot) = snapshot(endpoint, conversation).await;
    (client, snapshot.control.generation, snapshot.pending)
}

async fn snapshot(endpoint: &Endpoint, conversation: &str) -> (Connection, Snapshot) {
    let mut client = endpoint.connect().await.unwrap();
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.into(),
                cursor: Some(Cursor {
                    stream: "expired".into(),
                    sequence: 0,
                    before: None,
                }),
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        control,
        backend,
        route,
        mode: AttachMode::Snapshot { state_events, .. },
        ..
    } = next(&mut client).await
    else {
        panic!("snapshot required")
    };
    assert!(matches!(
        next(&mut client).await,
        ServerMessage::History { .. }
    ));
    let mut pending = false;
    let mut current = None;
    let (mut commands, mut skills) = (false, false);
    for _ in 0..state_events {
        match next(&mut client).await {
            ServerMessage::SnapshotEvent {
                event: AgentEvent::Session(SessionEvent::ControlPending(true)),
            } => pending = true,
            ServerMessage::SnapshotEvent {
                event: AgentEvent::Catalog(CatalogEvent::Models { current: model, .. }),
            } => current = model,
            ServerMessage::SnapshotEvent {
                event: AgentEvent::Catalog(e_runtime::agent::CatalogEvent::Commands(items)),
            } => {
                commands = items.iter().any(|item| item.name == "inspect");
                assert!(
                    items
                        .iter()
                        .all(|item| item.name != "login" && item.name != "logout"),
                    "native catalog re-advertised provider credentials commands"
                );
            }
            ServerMessage::SnapshotEvent {
                event: AgentEvent::Catalog(e_runtime::agent::CatalogEvent::Skills(items)),
            } => skills = items.iter().any(|item| item.name == "review"),
            ServerMessage::SnapshotEvent {
                event:
                    AgentEvent::Mcp(
                        e_runtime::mcp::McpEvent::Prompt { .. }
                        | e_runtime::mcp::McpEvent::Authorization { .. }
                        | e_runtime::mcp::McpEvent::Snapshot { .. },
                    ),
            } => panic!("MCP private event leaked into replacement snapshot"),
            _ => (),
        }
    }
    assert!(
        commands && skills,
        "replacement snapshot lost command/skill discovery"
    );
    (
        client,
        Snapshot {
            control,
            pending,
            route: Route {
                backend,
                model: route,
            },
            current,
        },
    )
}

pub(super) async fn check() {
    tokio::time::timeout(Duration::from_secs(30), run())
        .await
        .expect("native control fixture timed out");
}

async fn run() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    let config = temp.path().join("config");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join("controls-fixture"), []).unwrap();
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .env("EAGENT_CONFIG_DIR", &config)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut client = loop {
        assert!(server.try_wait().unwrap().is_none());
        if let Ok(client) = endpoint.connect().await {
            break client;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::NewPi {
                cwd: Some(cwd.clone()),
                executable: Some(std::env::current_exe().unwrap()),
                route: None,
                project_approval: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        control: owner,
        conversation,
        ..
    } = next(&mut client).await
    else {
        panic!("attach")
    };
    client
        .send(&ClientMessage::Act {
            generation: owner.generation,
            id: 1,
            binding: None,
            action: submit("initial", PromptDelivery::Asap),
        })
        .await
        .unwrap();
    let mut binding = None;
    let mut running = false;
    let mut titled = false;
    let mut idle = false;
    while !titled || !idle {
        match next(&mut client).await {
            ServerMessage::Update {
                update: Update::Title(title),
                ..
            } => {
                assert_eq!(title, "First topic");
                titled = true;
            }
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::GeneratedText { .. }),
                ..
            } => panic!("private result leaked"),
            ServerMessage::Update {
                update: Update::Binding(value),
                ..
            } => binding = value,
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Session(SessionEvent::Status(
                        e_runtime::agent::AgentStatus::Running,
                    ))),
                ..
            } => running = true,
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Session(SessionEvent::Status(
                        e_runtime::agent::AgentStatus::Idle,
                    ))),
                ..
            } if running => idle = true,
            _ => (),
        }
    }
    let binding = binding.unwrap();
    assert_eq!(
        act(
            &mut client,
            owner.generation,
            2,
            binding,
            control(NativeControl::SetCompactionModel {
                provider: "fixture".into(),
                model: "compact-model".into(),
            })
        )
        .await,
        None
    );
    settled(&mut client).await;
    let saved: Value =
        serde_json::from_str(&fs::read_to_string(config.join("compaction-model.json")).unwrap())
            .unwrap();
    assert_eq!(saved["model"], "compact-model");
    assert_eq!(
        act(
            &mut client,
            owner.generation,
            3,
            binding,
            control(NativeControl::Compact {
                instructions: "keep decisions".into()
            })
        )
        .await,
        None
    );
    let (mut observer, generation, pending) = attach_existing(&endpoint, &conversation).await;
    assert!(
        pending,
        "reattachment lost the control barrier before native completion"
    );
    assert!(act(
        &mut observer,
        generation,
        1,
        binding,
        control(NativeControl::Reload)
    )
    .await
    .unwrap()
    .contains("Observer"));
    observer
        .send(&ClientMessage::TakeControl { generation, id: 2 })
        .await
        .unwrap();
    let mut generation = generation;
    loop {
        match next(&mut observer).await {
            ServerMessage::Update {
                update: Update::Control(value),
                ..
            } => {
                assert!(value.controller);
                generation = value.generation;
            }
            ServerMessage::Reply { id: 2, error: None } => break,
            _ => (),
        }
    }
    assert!(act(
        &mut client,
        owner.generation,
        4,
        binding,
        control(NativeControl::Reload)
    )
    .await
    .unwrap()
    .contains("Stale control"));
    let stale = Binding {
        epoch: binding.epoch + 1,
        ..binding
    };
    assert!(act(
        &mut observer,
        generation,
        3,
        stale,
        control(NativeControl::Reload)
    )
    .await
    .unwrap()
    .contains("Stale native binding"));
    assert!(act(
        &mut observer,
        generation,
        4,
        binding,
        control(NativeControl::Reload)
    )
    .await
    .is_some());
    assert_eq!(
        act(
            &mut observer,
            generation,
            5,
            binding,
            submit("after compact", PromptDelivery::Asap)
        )
        .await,
        None
    );
    drop(client);
    drop(observer);
    let (mut client, _, pending) = attach_existing(&endpoint, &conversation).await;
    assert!(pending, "last detach retired accepted native work");
    fs::write(cwd.join("release-compact"), []).unwrap();
    let mut released = false;
    let mut echo = false;
    let mut idle = false;
    while !idle {
        match next(&mut client).await {
            ServerMessage::Update {
                update: Update::Title(title),
                ..
            } => panic!("an unqualified native summary changed the title to {title}"),
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Session(SessionEvent::ControlPending(false))),
                ..
            } => released = true,
            ServerMessage::Update {
                update: Update::SubmissionEcho { record, .. },
                ..
            } if matches!(&record.fact, TimelineFact::UserMessage { text, .. } if text == "after compact") =>
            {
                assert!(
                    released,
                    "queued input overtook compaction/model restoration"
                );
                echo = true;
            }
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Session(SessionEvent::Status(
                        e_runtime::agent::AgentStatus::Idle,
                    ))),
                ..
            } if echo => idle = true,
            _ => (),
        }
    }
    // A fresh subscription obtains the current generation after both earlier owners left.
    drop(client);
    let (mut client, generation, pending) = attach_existing(&endpoint, &conversation).await;
    assert!(!pending);
    client
        .send(&ClientMessage::TakeControl { generation, id: 1 })
        .await
        .unwrap();
    let mut generation = generation;
    loop {
        match next(&mut client).await {
            ServerMessage::Update {
                update: Update::Control(value),
                ..
            } => generation = value.generation,
            ServerMessage::Reply { id: 1, error: None } => break,
            _ => (),
        }
    }
    assert_eq!(
        act(
            &mut client,
            generation,
            2,
            binding,
            control(NativeControl::Reload)
        )
        .await,
        None
    );
    settled(&mut client).await;
    assert_eq!(
        act(
            &mut client,
            generation,
            3,
            binding,
            control(NativeControl::ResetCompactionModel)
        )
        .await,
        None
    );
    settled(&mut client).await;
    assert_eq!(
        fs::read_to_string(config.join("compaction-model.json"))
            .unwrap()
            .trim(),
        "null"
    );
    fs::write(cwd.join("fail-fence"), []).unwrap();
    assert_eq!(
        act(
            &mut client,
            generation,
            4,
            binding,
            control(NativeControl::Compact {
                instructions: "native default".into()
            })
        )
        .await,
        None
    );
    loop {
        match client.recv::<ServerMessage>().await.unwrap().unwrap() {
            ServerMessage::Update {
                update: Update::Failure(message),
                ..
            } if message.contains("not be replayed") => break,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Session(SessionEvent::ControlPending(false))),
                ..
            } => panic!("failed state fence released the control"),
            _ => (),
        }
    }
    assert!(act(
        &mut client,
        generation,
        5,
        binding,
        control(NativeControl::Reload)
    )
    .await
    .is_some());
    assert_eq!(
        act(&mut client, generation, 6, binding, Action::Interrupt).await,
        None
    );
    settled(&mut client).await;
    let wire = fs::read_to_string(cwd.join("native-controls")).unwrap();
    assert_eq!(wire, "prompt initial\nmodel compact-model\ncompact keep decisions\nmodel fixture-model\nprompt after compact\nreload\ncompact native default\n");
    check_records(
        &mut client,
        generation,
        binding,
        &cwd,
        &endpoint,
        &conversation,
    )
    .await;
    check_mcp(
        &mut client,
        generation,
        binding,
        &endpoint,
        &conversation,
        &cwd,
    )
    .await;
    drop(client);
    check_record_disconnect(&endpoint, &conversation, binding, &cwd).await;
    server.kill().await.unwrap();
    let store = Store::open(Some(endpoint.state_dir().to_owned()))
        .await
        .unwrap();
    let lease = store
        .acquire(ConversationId::parse(&conversation).unwrap())
        .await
        .unwrap();
    assert!(lease.unsettled(None).await.unwrap().is_empty());
    let records = lease
        .records(lease.watermark().await.unwrap(), Default::default())
        .await
        .unwrap()
        .records;
    for expected in [
        "/inspect exact  body\nwith trailing spaces  ",
        "/skill:review inspect together\nsecond line",
        "temporary plain body",
        "temporary fail restore",
    ] {
        assert_eq!(records.iter().filter(|(_, row)| matches!(&row.content, RecordContent::User { text } if text == expected)).count(), 1, "missing or duplicated durable Record: {expected}");
    }
    assert!(!records.iter().any(|(_, row)| matches!(&row.content, RecordContent::User { text } if text == "must never dispatch" || text == "/missing" || text == "handled locally")));
    assert_eq!(records.iter().filter(|(_, row)| matches!(&row.content, RecordContent::Assistant { text, .. } if text == "skill with early state finished")).count(), 1, "command-state confirmation prematurely closed the skill run");
}

async fn check_handled_input(
    client: &mut Connection,
    generation: u64,
    binding: Binding,
    cwd: &Path,
) {
    let local = submit("handled locally", PromptDelivery::Asap);
    assert_eq!(act(client, generation, 17, binding, local).await, None);
    let mut admission = None;
    let mut settled = false;
    let mut echoed = false;
    loop {
        let update = match next(client).await {
            ServerMessage::Update { update, .. } => update,
            ServerMessage::Reply { id: 18, error } => {
                assert_eq!(error, None);
                fs::write(cwd.join("release-handled-state"), []).unwrap();
                continue;
            }
            _ => continue,
        };
        match update {
            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                request_id,
                expects_run: false,
                ..
            })) => {
                admission = Some(request_id);
                client
                    .send(&ClientMessage::Act {
                        generation,
                        id: 18,
                        binding: Some(binding),
                        action: submit("after local input", PromptDelivery::AfterTurn),
                    })
                    .await
                    .unwrap();
            }
            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                request_id,
                confirmed: true,
                ..
            })) if admission.as_ref() == Some(&request_id) => settled = true,
            Update::Submissions(entries) if !settled => {
                assert_eq!(
                    entries.first().map(|head| head.text.as_str()),
                    Some("handled locally"),
                    "handled input released without settlement"
                );
            }
            Update::SubmissionEcho { record, .. } => {
                assert!(settled && !echoed);
                assert!(
                    matches!(record.fact, TimelineFact::UserMessage { text, .. } if text == "after local input")
                );
                echoed = true;
            }
            Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
                if matches!(record.fact, TimelineFact::RunFinished) =>
            {
                assert!(echoed);
                break;
            }
            _ => (),
        }
    }
    let wire = fs::read_to_string(cwd.join("native-controls")).unwrap();
    assert!(
        wire.ends_with("prompt handled locally\nprompt after local input\n"),
        "{wire}"
    );
}

async fn check_mcp(
    client: &mut Connection,
    generation: u64,
    binding: Binding,
    endpoint: &Endpoint,
    conversation: &str,
    cwd: &Path,
) {
    use e_runtime::mcp::{McpEvent, McpOperation, McpRequest};
    let action = |request| Action::Mcp { request };
    assert_eq!(
        act(
            client,
            generation,
            32,
            binding,
            action(McpRequest::Get {
                id: "inspect-mcp".into()
            })
        )
        .await,
        None
    );
    let mut saw_snapshot = false;
    loop {
        match next(client).await {
            ServerMessage::Mcp {
                binding: owner,
                event: McpEvent::Snapshot { id, snapshot },
            } => {
                assert_eq!(owner, binding);
                assert_eq!(id, "inspect-mcp");
                assert_eq!(snapshot.servers[0].name, "fixture");
                saw_snapshot = true;
            }
            ServerMessage::Mcp {
                event: McpEvent::Finished { error, .. },
                ..
            } => {
                assert_eq!(error, None, "MCP inspection failed");
                break;
            }
            _ => (),
        }
    }
    assert!(saw_snapshot);
    settled(client).await;
    assert_eq!(
        act(
            client,
            generation,
            33,
            binding,
            action(McpRequest::Action {
                id: "auth-mcp".into(),
                server: "fixture".into(),
                operation: McpOperation::Login
            })
        )
        .await,
        None
    );
    loop {
        match next(client).await {
            ServerMessage::Mcp {
                event: McpEvent::Prompt { id, prompt_id, .. },
                ..
            } => {
                assert_eq!(id, "auth-mcp");
                assert_eq!(prompt_id, "mcp-credential-input");
                break;
            }
            ServerMessage::Mcp {
                event: McpEvent::Finished { error, .. },
                ..
            } => panic!("private prompt missing: {error:?}"),
            _ => (),
        }
    }
    let (mut observer, other_generation, pending) = attach_existing(endpoint, conversation).await;
    assert!(pending);
    assert!(act(
        &mut observer,
        other_generation,
        1,
        binding,
        action(McpRequest::Reply {
            id: "auth-mcp".into(),
            prompt_id: "mcp-credential-input".into(),
            value: "observer must not answer".into()
        })
    )
    .await
    .unwrap()
    .contains("Observer"));
    observer
        .send(&ClientMessage::TakeControl {
            generation: other_generation,
            id: 2,
        })
        .await
        .unwrap();
    loop {
        match next(&mut observer).await {
            ServerMessage::Mcp { .. } => panic!("MCP private event leaked to another controller"),
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Session(SessionEvent::ControlPending(false))),
                ..
            } => break,
            _ => (),
        }
    }
    assert!(cwd.join("mcp-cancelled").is_file());
}

async fn take_control(client: &mut Connection, mut control: Control) -> u64 {
    client
        .send(&ClientMessage::TakeControl {
            generation: control.generation,
            id: 1,
        })
        .await
        .unwrap();
    loop {
        match next(client).await {
            ServerMessage::Update {
                update: Update::Control(value),
                ..
            } => control = value,
            ServerMessage::Reply { id: 1, error } => {
                assert_eq!(error, None);
                assert!(control.controller);
                return control.generation;
            }
            _ => (),
        }
    }
}

async fn check_record_disconnect(
    endpoint: &Endpoint,
    conversation: &str,
    binding: Binding,
    cwd: &Path,
) {
    let (mut client, before) = snapshot(endpoint, conversation).await;
    let generation = take_control(&mut client, before.control).await;
    assert_eq!(
        act(
            &mut client,
            generation,
            2,
            binding,
            Action::SubmitRecord {
                text: "temporary detach".into(),
                restore_route: true,
                state: e_runtime::prompt_queue::PromptState {
                    model: Some(e_runtime::agent::ModelSelection {
                        provider: "fixture".into(),
                        model: "compact-model".into(),
                        reasoning_effort: None
                    }),
                    effort: Some("high".into())
                },
                delivery: PromptDelivery::Asap,
            }
        )
        .await,
        None
    );
    loop {
        if matches!(
            next(&mut client).await,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Session(SessionEvent::Status(
                    e_runtime::agent::AgentStatus::Running
                ))),
                ..
            }
        ) {
            break;
        }
    }
    drop(client);
    tokio::time::sleep(Duration::from_millis(2200)).await;
    let (_owner, _, pending) = attach_existing(endpoint, conversation).await;
    assert!(pending, "last detach lost the Record/restoration owner");
    let (mut observer, snapshot) = snapshot(endpoint, conversation).await;
    assert!(!snapshot.control.controller);
    let live = snapshot.current.unwrap();
    assert_eq!(live.model, "compact-model");
    assert_eq!(live.reasoning_effort.as_deref(), Some("high"));
    let generation = take_control(&mut observer, snapshot.control).await;
    fs::write(cwd.join("release-record"), []).unwrap();
    settled(&mut observer).await;
    let wire = fs::read_to_string(cwd.join("native-controls")).unwrap();
    assert_eq!(wire.matches("prompt temporary detach").count(), 1);
    assert!(
        wire.ends_with("prompt temporary detach\nmodel fixture-model\n"),
        "detached Record did not restore its model: {wire}"
    );
    fs::write(cwd.join("interrupt-selection"), []).unwrap();
    let interrupted = Action::SubmitRecord {
        text: "must never dispatch".into(),
        restore_route: true,
        state: e_runtime::prompt_queue::PromptState {
            model: Some(live.clone()),
            effort: Some("high".into()),
        },
        delivery: PromptDelivery::Asap,
    };
    assert_eq!(
        act(&mut observer, generation, 2, binding, interrupted).await,
        None
    );
    while !cwd.join("setter-applied").exists() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let dependent = Action::Submit {
        text: "after record".into(),
        delivery: PromptDelivery::AfterTurn,
        route: snapshot.route.clone(),
    };
    assert_eq!(
        act(&mut observer, generation, 3, binding, dependent).await,
        None
    );
    assert_eq!(
        act(&mut observer, generation, 4, binding, Action::Interrupt).await,
        None
    );
    fs::write(cwd.join("reject-effort"), []).unwrap();
    settled(&mut observer).await;
    while !matches!(next(&mut observer).await, ServerMessage::Update {
        update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))), ..
    } if matches!(record.fact, TimelineFact::RunFinished))
    {}
    let wire = fs::read_to_string(cwd.join("native-controls")).unwrap();
    assert!(
        wire.ends_with("model compact-model\nmodel fixture-model\nprompt after record\n"),
        "{wire}"
    );
    for (id, text, route) in [
        (5, "after takeover", snapshot.route.clone()),
        (
            6,
            "explicit selection",
            Route {
                backend: BackendId::Pi,
                model: Some(live),
            },
        ),
    ] {
        let action = Action::Submit {
            text: text.into(),
            route,
            delivery: PromptDelivery::Asap,
        };
        assert_eq!(
            act(&mut observer, generation, id, binding, action).await,
            None
        );
        loop {
            if matches!(next(&mut observer).await, ServerMessage::Update {
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))), ..
            } if matches!(record.fact, TimelineFact::RunFinished))
            {
                break;
            }
        }
    }
    let wire = fs::read_to_string(cwd.join("native-controls")).unwrap();
    assert!(
        wire.contains("prompt after takeover fixture-model off\n"),
        "wrong implicit route: {wire}"
    );
    assert_eq!(
        snapshot.route, before.route,
        "override changed the send route"
    );
    assert!(
        wire.contains("prompt explicit selection compact-model high\n"),
        "lost explicit route: {wire}"
    );
}

async fn check_records(
    client: &mut Connection,
    generation: u64,
    binding: Binding,
    cwd: &Path,
    endpoint: &Endpoint,
    conversation: &str,
) {
    use e_runtime::prompt_queue::PromptState;
    let record = |text: &str, model: Option<&str>| Action::SubmitRecord {
        text: text.into(),
        restore_route: true,
        state: PromptState {
            model: model.map(|model| e_runtime::agent::ModelSelection {
                provider: "fixture".into(),
                model: model.into(),
                reasoning_effort: None,
            }),
            effort: None,
        },
        delivery: PromptDelivery::AfterTurn,
    };
    for (id, text, model) in [
        (
            7,
            "/inspect exact  body\nwith trailing spaces  ",
            Some("compact-model"),
        ),
        (8, "/skill:review inspect together\nsecond line", None),
        (9, "temporary plain body", Some("compact-model")),
    ] {
        assert_eq!(
            act(client, generation, id, binding, record(text, model)).await,
            None
        );
        if text.starts_with("/inspect ") {
            settled(client).await;
        } else {
            let mut echoes = 0;
            let mut skill_owner = None;
            loop {
                match next(client).await {
                    ServerMessage::Update {
                        update: Update::SubmissionEcho { submission, record },
                        ..
                    } if matches!(&record.fact, TimelineFact::UserMessage { source_kind, text, .. } if source_kind.as_deref() == Some("skill-invocation") && text.contains("expanded native skill")) =>
                    {
                        assert!(skill_owner.replace(submission).is_none());
                        fs::write(cwd.join("skill-echo-observed"), []).unwrap();
                    }
                    ServerMessage::Update {
                        update: Update::SubmissionEcho { submission, record },
                        ..
                    } if matches!(&record.fact, TimelineFact::UserMessage { text: actual, .. } if actual == text) =>
                    {
                        assert_eq!(
                            skill_owner,
                            text.starts_with("/skill:").then_some(submission)
                        );
                        echoes += 1
                    }
                    ServerMessage::Update {
                        update:
                            Update::Agent(AgentEvent::Timeline(
                                e_runtime::agent::TimelineEvent::Append(record),
                            )),
                        ..
                    } if matches!(&record.fact, TimelineFact::UserMessage { text: actual, .. } if actual == text) =>
                    {
                        panic!("unassociated duplicate user echo: {text}")
                    }
                    ServerMessage::Update {
                        update:
                            Update::Agent(AgentEvent::Session(SessionEvent::ControlPending(false))),
                        ..
                    } => {
                        assert_eq!(echoes, 1, "missing Record echo: {text}");
                        break;
                    }
                    _ => (),
                }
            }
        }
    }
    let wire = fs::read_to_string(cwd.join("native-controls")).unwrap();
    assert!(wire.ends_with("model compact-model\ncommand /inspect exact  body\nwith trailing spaces  \nmodel fixture-model\nprompt /skill:review inspect together\nsecond line\nmodel compact-model\nprompt temporary plain body\nmodel fixture-model\n"), "record ordering or exact body lost: {wire}");
    assert_eq!(
        act(
            client,
            generation,
            10,
            binding,
            record("must never dispatch", Some("unavailable"))
        )
        .await,
        None
    );
    let failed = failed_record(client, e_runtime::prompt_queue::SubmissionPhase::Failed).await;
    assert_eq!(
        act(
            client,
            generation,
            11,
            binding,
            Action::CancelQueuedPrompt { submission: failed }
        )
        .await,
        None
    );
    assert!(!fs::read_to_string(cwd.join("native-controls"))
        .unwrap()
        .contains("must never dispatch"));

    assert_eq!(
        act(
            client,
            generation,
            12,
            binding,
            record("temporary fail restore", Some("compact-model"))
        )
        .await,
        None
    );
    failed_record(client, e_runtime::prompt_queue::SubmissionPhase::Uncertain).await;
    loop {
        if let ServerMessage::Update {
            update: Update::Failure(message),
            ..
        } = client.recv::<ServerMessage>().await.unwrap().unwrap()
        {
            assert!(
                message.contains("Record state is unconfirmed"),
                "unexpected failure: {message}"
            );
            break;
        }
    }
    let (mut observer, observed_generation, pending) =
        attach_existing(endpoint, conversation).await;
    assert!(pending, "snapshot lost restoration hold");
    assert!(act(
        &mut observer,
        observed_generation,
        1,
        binding,
        record("observer", None)
    )
    .await
    .unwrap()
    .contains("Observer"));
    assert_eq!(
        act(
            client,
            generation,
            13,
            binding,
            submit("after record", PromptDelivery::Asap)
        )
        .await,
        None
    );
    assert!(!fs::read_to_string(cwd.join("native-controls"))
        .unwrap()
        .contains("prompt after record"));
    assert_eq!(
        act(client, generation, 14, binding, Action::Interrupt).await,
        None
    );
    settled(client).await;
    loop {
        if matches!(next(client).await, ServerMessage::Update { update: Update::SubmissionEcho { record, .. }, .. } if matches!(&record.fact, TimelineFact::UserMessage { text, .. } if text == "after record"))
        {
            break;
        }
    }
    let wire = fs::read_to_string(cwd.join("native-controls")).unwrap();
    assert_eq!(
        wire.matches("prompt temporary fail restore").count(),
        1,
        "body replayed: {wire}"
    );
    assert!(
        wire.ends_with("model fixture-model\nprompt after record\n"),
        "dependent prompt escaped restoration: {wire}"
    );
    assert_eq!(
        act(
            client,
            generation,
            15,
            binding,
            Action::SubmitRecord {
                text: "effort-only body".into(),
                restore_route: true,
                state: PromptState {
                    model: None,
                    effort: Some("high".into())
                },
                delivery: PromptDelivery::Asap
            }
        )
        .await,
        None
    );
    settled(client).await;
    assert_eq!(
        act(
            client,
            generation,
            16,
            binding,
            record("effort restored", None)
        )
        .await,
        None
    );
    settled(client).await;
    check_handled_input(client, generation, binding, cwd).await;
    let before = fs::read_to_string(cwd.join("native-controls")).unwrap();
    for (id, text, restore_route) in [
        (19, "/missing", false),
        (20, "/skill:missing args", true),
        (21, "/skill missing args", false),
        (22, "/inspect\nnot an argument", true),
        (23, " /inspect", true),
    ] {
        let error = act(
            client,
            generation,
            id,
            binding,
            Action::SubmitRecord {
                text: text.into(),
                state: PromptState::default(),
                restore_route,
                delivery: PromptDelivery::Asap,
            },
        )
        .await
        .expect("unknown slash input was accepted");
        assert!(error.contains("/reload"), "{error}");
    }
    assert_eq!(
        fs::read_to_string(cwd.join("native-controls")).unwrap(),
        before
    );
    for (id, model) in [(24, "compact-model"), (25, "fixture-model")] {
        assert_eq!(
            act(
                client,
                generation,
                id,
                binding,
                Action::SubmitRecord {
                    text: format!("/choose-fixture-model {model}"),
                    state: PromptState::default(),
                    restore_route: false,
                    delivery: PromptDelivery::Asap,
                }
            )
            .await,
            None
        );
        settled(client).await;
        let wire = fs::read_to_string(cwd.join("native-controls")).unwrap();
        assert!(
            wire.ends_with(&format!("native-model {model}\n")),
            "direct native command was silently undone: {wire}"
        );
    }
    let Action::SubmitRecord {
        text,
        state,
        delivery,
        ..
    } = record("/inspect invalid override", Some("compact-model"))
    else {
        unreachable!()
    };
    assert!(act(
        client,
        generation,
        26,
        binding,
        Action::SubmitRecord {
            text,
            state,
            delivery,
            restore_route: false
        }
    )
    .await
    .unwrap()
    .contains("Only direct native commands"));
    for (id, text) in [(27, "/login test-provider"), (28, "/LOGOUT")] {
        assert!(act(client, generation, id, binding, record(text, None))
            .await
            .unwrap()
            .contains("native agent CLI"));
    }

    fs::write(cwd.join("remove-command"), []).unwrap();
    let reload = control(NativeControl::Reload);
    assert_eq!(act(client, generation, 29, binding, reload).await, None);
    let queued = record("/choose-fixture-model compact-model", None);
    assert_eq!(act(client, generation, 30, binding, queued).await, None);
    fs::write(cwd.join("release-reload"), []).unwrap();
    settled(client).await;
    let submission = failed_record(client, SubmissionPhase::Failed).await;
    assert!(fs::read_to_string(cwd.join("native-controls"))
        .unwrap()
        .ends_with("reload\n"));
    let cancel = Action::CancelQueuedPrompt { submission };
    assert_eq!(act(client, generation, 31, binding, cancel).await, None);
}

async fn failed_record(
    client: &mut Connection,
    phase: e_runtime::prompt_queue::SubmissionPhase,
) -> u64 {
    loop {
        if let ServerMessage::Update {
            update: Update::Submissions(entries),
            ..
        } = next(client).await
        {
            if let Some(head) = entries.first().filter(|head| head.phase == phase) {
                return head.id;
            }
        }
    }
}

pub(super) fn native(session: &Path) {
    let cwd = std::env::current_dir().unwrap();
    let model = |id: &str| json!({"id":id,"name":id,"provider":"fixture","contextWindow":65536,"reasoning":true});
    let mut current = model("fixture-model");
    let mut pending_mcp = None;
    let mut thinking = "off".to_owned();
    let busy = Arc::new(AtomicBool::new(false));
    let skill_streaming = Arc::new(AtomicBool::new(false));
    let mut wire = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("native-controls")
        .unwrap();
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let command = request["type"].as_str().unwrap();
        let reply = |data| {
            emit(
                json!({"id":request["id"],"type":"response","command":command,"success":true,"data":data}),
            )
        };
        match command {
            "get_state" => {
                assert!(
                    !busy.load(Ordering::SeqCst),
                    "state fence overtook compact response"
                );
                if cwd.join("handled-fence").exists() {
                    fs::remove_file(cwd.join("handled-fence")).unwrap();
                    wait_for_file("release-handled-state");
                }
                if cwd.join("compact-fence").exists() && cwd.join("fail-fence").exists() {
                    fs::remove_file(cwd.join("fail-fence")).unwrap();
                    emit(
                        json!({"id":request["id"],"type":"response","command":command,"success":false,"error":"state unavailable"}),
                    );
                    continue;
                }
                reply(
                    json!({"sessionId":"fixture-id","sessionFile":session,"isStreaming":skill_streaming.load(Ordering::SeqCst),"isCompacting":false,"pendingMessageCount":0,"model":current,"thinkingLevel":thinking}),
                );
            }
            "get_commands" => {
                if cwd.join("remove-command").exists() {
                    wait_for_file("release-reload");
                }
                let mut commands = json!([
                    {"name":"__pie_reload_v1","source":"extension"},
                    {"name":"__pie_btw_v1","source":"extension"},
                    {"name":"inspect","source":"extension"},
                    {"name":"skill:review","source":"skill"},
                    {"name":"login","source":"extension"},
                    {"name":"logout","source":"extension"},
                    {"name":"mcp","source":"extension","sourceInfo":{"path":"builtin:mcp"}},
                    {"name":"__pie_mcp_get_v1","source":"extension"},
                    {"name":"__pie_mcp_save_v1","source":"extension"},
                    {"name":"__pie_mcp_open_v1","source":"extension"}
                ]);
                if !cwd.join("remove-command").exists() {
                    commands
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"name":"choose-fixture-model","source":"extension"}));
                }
                reply(json!({"commands":commands}));
            }
            "get_available_models" => reply(
                json!({"models":[model("fixture-model"),model("compact-model"),model("unavailable")]}),
            ),
            "get_messages" => reply(json!({"messages":[]})),
            "get_session_stats" => reply(json!({"sessionId":"fixture-id","cost":0})),
            "abort" => reply(Value::Null),
            "set_model" => {
                assert!(
                    !busy.load(Ordering::SeqCst),
                    "model restoration overtook compact response"
                );
                if request["modelId"] == "unavailable"
                    || (request["modelId"] == "fixture-model" && cwd.join("fail-restore").exists())
                {
                    let _ = fs::remove_file(cwd.join("fail-restore"));
                    emit(
                        json!({"id":request["id"],"type":"response","command":command,"success":false,"error":"model unavailable"}),
                    );
                    continue;
                }
                current = model(request["modelId"].as_str().unwrap());
                writeln!(wire, "model {}", current["id"].as_str().unwrap()).unwrap();
                reply(current.clone());
            }
            "set_thinking_level" if cwd.join("interrupt-selection").exists() => {
                assert_eq!(current["id"], "compact-model");
                assert_eq!(request["level"], "high");
                fs::remove_file("interrupt-selection").unwrap();
                fs::write("setter-applied", []).unwrap();
                wait_for_file("reject-effort");
                emit(
                    json!({"id":request["id"],"type":"response","command":command,"success":false,"error":"effort unavailable"}),
                );
            }
            "set_thinking_level" => {
                thinking = request["level"].as_str().unwrap().into();
                reply(Value::Null);
            }
            "compact" => {
                writeln!(
                    wire,
                    "compact {}",
                    request["customInstructions"].as_str().unwrap()
                )
                .unwrap();
                if cwd.join("fail-fence").exists() {
                    fs::write(cwd.join("compact-fence"), []).unwrap();
                }
                busy.store(true, Ordering::SeqCst);
                let busy = busy.clone();
                std::thread::spawn(move || {
                    emit(json!({"type":"compaction_start","reason":"manual"}));
                    wait_for_file("release-compact");
                    emit(
                        json!({"type":"compaction_end","reason":"manual","aborted":false,"result":{"summary":"decisions"}}),
                    );
                    busy.store(false, Ordering::SeqCst);
                    emit(
                        json!({"id":request["id"],"type":"response","command":"compact","success":true,"data":{"summary":"decisions"}}),
                    );
                });
            }
            "prompt"
                if request["message"]
                    .as_str()
                    .is_some_and(|text| text.starts_with("/__pie_mcp_get_v1 ")) =>
            {
                let args: Value = serde_json::from_str(
                    request["message"]
                        .as_str()
                        .unwrap()
                        .split_once(' ')
                        .unwrap()
                        .1,
                )
                .unwrap();
                let status = json!({"protocol":1,"id":args["id"],"sessionId":"fixture-id","kind":"get","success":true,"snapshot":{"revision":"fixture-revision","trusted":true,"errors":[],"exposures":[],"servers":[{"name":"fixture","enabled":true,"exposure":"direct","source":"user","writable":true,"transport":"stdio","description":"","overrides":0,"toolCount":0,"tools":[]}]}});
                emit(
                    json!({"type":"extension_ui_request","method":"setStatus","statusKey":"pie-mcp-v1","statusText":status.to_string()}),
                );
                reply(json!({"disposition":"handled"}));
            }
            "prompt"
                if request["message"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("/__pie_btw_v1 ")) =>
            {
                let args: Value = serde_json::from_str(
                    request["message"]
                        .as_str()
                        .unwrap()
                        .split_once(' ')
                        .unwrap()
                        .1,
                )
                .unwrap();
                assert_eq!(current["id"], "fixture-model");
                let title = match args["question"].as_str().unwrap() {
                    "initial" => "First topic",
                    other => panic!("unexpected title input: {other}"),
                };
                let status =
                    json!({"id":args["id"],"sessionId":"fixture-id","ok":true,"text":title});
                emit(
                    json!({"type":"extension_ui_request","id":"result-status","method":"setStatus","statusKey":"pie-btw-v1","statusText":status.to_string()}),
                );
                reply(json!({"disposition":"handled"}));
            }
            "prompt" if request["message"] == "/mcp" => reply(json!({"disposition":"handled"})),
            "prompt" if request["message"] == "/mcp login fixture" => {
                pending_mcp = Some(request["id"].clone());
                emit(
                    json!({"type":"extension_ui_request","method":"input","id":"mcp-credential-input","title":"Waiting for sign-in to \"fixture\". If the browser cannot reach this machine, paste the URL it was redirected to."}),
                );
            }
            "extension_ui_response" => {
                assert_eq!(request["id"], "mcp-credential-input");
                assert_eq!(request["cancelled"], true);
                fs::write(cwd.join("mcp-cancelled"), []).unwrap();
                emit(
                    json!({"id":pending_mcp.take().unwrap(),"type":"response","command":"prompt","success":true,"data":{"disposition":"handled"}}),
                );
            }
            "prompt" if request["message"] == "/__pie_reload_v1" => {
                writeln!(wire, "reload").unwrap();
                announce_hooks("fixture-id");
                reply(json!({"disposition":"handled"}));
            }
            "prompt"
                if request["message"]
                    .as_str()
                    .is_some_and(|text| text.starts_with("/choose-fixture-model ")) =>
            {
                let id = request["message"]
                    .as_str()
                    .unwrap()
                    .split_whitespace()
                    .last()
                    .unwrap();
                current = model(id);
                writeln!(wire, "native-model {id}").unwrap();
                reply(json!({"disposition":"handled"}));
            }
            "prompt" if request["message"] == "handled locally" => {
                fs::write(cwd.join("handled-fence"), []).unwrap();
                writeln!(wire, "prompt handled locally").unwrap();
                reply(json!({"disposition":"handled"}));
            }
            "prompt"
                if request["message"]
                    .as_str()
                    .is_some_and(|text| text.starts_with("/inspect ")) =>
            {
                assert_eq!(current["id"], "compact-model");
                writeln!(wire, "command {}", request["message"].as_str().unwrap()).unwrap();
                reply(json!({"disposition":"handled"}));
            }
            "prompt" => {
                assert!(!busy.load(Ordering::SeqCst));
                let text = request["message"].as_str().unwrap();
                if matches!(text, "after takeover" | "explicit selection") {
                    writeln!(
                        wire,
                        "prompt {text} {} {thinking}",
                        current["id"].as_str().unwrap()
                    )
                    .unwrap();
                } else {
                    assert_eq!(
                        current["id"],
                        if text.starts_with("temporary ") {
                            "compact-model"
                        } else {
                            "fixture-model"
                        },
                        "prompt used an unexpected model"
                    );
                    writeln!(wire, "prompt {text}").unwrap();
                }
                if request["message"] == "effort-only body" {
                    assert_eq!(thinking, "high");
                }
                if request["message"] == "effort restored" {
                    assert_eq!(thinking, "off");
                }
                fs::write(
                    session,
                    format!(
                        "{}\n",
                        json!({"type":"session","version":3,"id":"fixture-id","cwd":cwd})
                    ),
                )
                .unwrap();
                reply(json!({"disposition":"started"}));
                emit(json!({"type":"agent_start"}));
                emit(
                    json!({"type":"message_end","message":{"role":"user","content":if request["message"].as_str().is_some_and(|text| text.starts_with("/skill:")) { json!("<skill name=\"review\" location=\"/fixture/SKILL.md\">\nexpanded native skill\n</skill>\n\ninspect together\nsecond line") } else { request["message"].clone() }}}),
                );
                emit(json!({"type":"turn_start"}));
                if request["message"] == "temporary fail restore" {
                    fs::write(cwd.join("fail-restore"), []).unwrap();
                }
                if request["message"]
                    .as_str()
                    .is_some_and(|text| text.starts_with("/skill:"))
                {
                    skill_streaming.store(true, Ordering::SeqCst);
                    let streaming = skill_streaming.clone();
                    std::thread::spawn(move || {
                        wait_for_file("skill-echo-observed");
                        streaming.store(false, Ordering::SeqCst);
                        finish_pi_turn("skill with early state finished");
                    });
                } else if request["message"] == "temporary detach" {
                    std::thread::spawn(|| {
                        wait_for_file("release-record");
                        finish_pi_turn("detached Record finished");
                    });
                } else {
                    finish_pi_turn("control fixture finished");
                }
            }
            _ => panic!("unexpected control request: {request}"),
        }
    }
}
