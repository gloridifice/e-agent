use e_runtime::{
    agent::{
        AgentStatus, InteractionEvent, ModelSelection, SessionEvent, TimelineEvent, TimelineFact,
    },
    local_ipc::{Connection, Endpoint},
    prompt::{Frontend, Section},
    prompt_queue::PromptDelivery,
    shared_session::{
        Action, AttachMode, AttachTarget, BtwState, ClientMessage, Control, Cursor, HistoryFact,
        Route, ServerMessage, Update,
    },
    AgentEvent, ApprovalDecision, BackendId, PermissionLevel,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

#[tokio::test]
#[ignore = "run through tests/support/omp-loopback.mjs with an isolated OMP CLI"]
async fn omp_parent() {
    timeout(Duration::from_secs(160), scenario()).await.unwrap()
}

#[tokio::test]
#[ignore = "run through tests/support/omp-loopback.mjs with an isolated OMP CLI"]
async fn omp_native_continuation() {
    timeout(Duration::from_secs(100), continuation_scenario())
        .await
        .unwrap()
}

async fn continuation_scenario() {
    let root = PathBuf::from(std::env::var_os("E_TEST_OMP_ROOT").unwrap());
    let cwd = root.join("project");
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let executable = root.join(if cfg!(windows) {
        "e-server.exe"
    } else {
        "e-server"
    });
    std::fs::copy(env!("CARGO_BIN_EXE_e-server"), &executable).unwrap();
    let route = Some(ModelSelection {
        provider: "probe".into(),
        model: "localtest".into(),
        reasoning_effort: Some("off".into()),
    });
    let case = std::env::var("E_TEST_OMP_CONTINUATION").unwrap();
    let fallback = matches!(case.as_str(), "missing" | "clone");
    let mut previous = None;
    for turn in 1..=if case == "continuation" { 3 } else { 2 } {
        let held = turn == 2 && matches!(case.as_str(), "busy" | "unclean");
        let _lease_lock = if held {
            let journals = managed_journals(&root);
            let [journal] = journals.as_slice() else {
                panic!("expected one qualified journal")
            };
            let profile = journal.ancestors().nth(4).unwrap();
            if case == "busy" {
                let lock = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(profile.join("binding.lock"))
                    .unwrap();
                lock.try_lock().unwrap();
                Some(lock)
            } else {
                std::fs::remove_file(profile.join("closed-proof")).unwrap();
                None
            }
        } else {
            None
        };
        let (mut server, mut connection) = start(&executable, &endpoint).await;
        let target = previous.as_ref().map_or_else(
            || AttachTarget::NewOmp {
                cwd: Some(cwd.clone()),
                executable: None,
                route: route.clone(),
            },
            |(conversation, _): &(String, String)| AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: Some(Cursor {
                    stream: "unretained".into(),
                    sequence: 0,
                    before: None,
                }),
            },
        );
        let (conversation, control, mode) = attach(&mut connection, target).await;
        if let AttachMode::Snapshot { state_events, .. } = mode {
            let page = connection.recv::<ServerMessage>().await.unwrap().unwrap();
            let ServerMessage::History {
                before: None,
                entries,
            } = page
            else {
                panic!("expected complete small durable history")
            };
            let mut dialogue: Vec<_> = entries
                .into_iter()
                .filter_map(|e| match e.fact {
                    HistoryFact::User(text) | HistoryFact::Assistant { text, .. } => {
                        Some((e.sequence, text))
                    }
                    _ => None,
                })
                .collect();
            dialogue.sort_by_key(|(sequence, _)| *sequence);
            assert_eq!(
                dialogue
                    .into_iter()
                    .map(|(_, text)| text)
                    .collect::<Vec<_>>(),
                (1..turn)
                    .flat_map(|i| [format!("omp-native-{i}"), format!("native-answer-{i}")])
                    .collect::<Vec<_>>()
            );
            for _ in 0..state_events {
                let frame = connection.recv::<ServerMessage>().await.unwrap().unwrap();
                assert!(!matches!(
                    frame,
                    ServerMessage::SnapshotEvent {
                        event: AgentEvent::Session(SessionEvent::Attached(_))
                    }
                ));
            }
        }
        connection
            .send(&ClientMessage::Act {
                id: 1,
                generation: control.generation,
                binding: None,
                action: Action::Submit {
                    text: format!("omp-native-{turn}"),
                    route: Route {
                        backend: BackendId::Omp,
                        model: route.clone(),
                    },
                    delivery: PromptDelivery::Asap,
                },
            })
            .await
            .unwrap();
        let (mut binding, mut native, mut dispatched) = (None, None, None);
        let mut settled = false;
        let mut answer = String::new();
        let mut streamed = String::new();
        loop {
            let frame = connection.recv::<ServerMessage>().await.unwrap().unwrap();
            if held {
                match &frame {
                    ServerMessage::Reply {
                        error: Some(error), ..
                    }
                    | ServerMessage::Error { message: error }
                    | ServerMessage::Update {
                        update: Update::Failure(error),
                        ..
                    } => {
                        assert!(
                            error.contains("could not verify the native continuation"),
                            "wrong hold reason: {error}"
                        );
                        // A held service intentionally does not retire as idle.
                        drop(connection);
                        server.kill().await.unwrap();
                        assert!(endpoint.try_lock_service().is_ok());
                        return;
                    }
                    ServerMessage::Update {
                        update:
                            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptDispatched {
                                ..
                            })),
                        ..
                    } => panic!("sent input to an unverified continuation"),
                    _ => {}
                }
            }
            match frame {
                ServerMessage::Reply {
                    error: Some(error), ..
                }
                | ServerMessage::Error { message: error }
                | ServerMessage::Update {
                    update: Update::Failure(error),
                    ..
                } => panic!("{error}"),
                ServerMessage::Update {
                    update: Update::Binding(value),
                    ..
                } => binding = value,
                ServerMessage::Update {
                    update: Update::Agent(event),
                    ..
                } => match event {
                    AgentEvent::Session(SessionEvent::Attached(attached)) => {
                        assert!(native.replace(attached.id).is_none());
                    }
                    AgentEvent::Interaction(InteractionEvent::PromptDispatched {
                        request_id,
                        session_id,
                        ..
                    }) => {
                        assert_eq!(native.as_ref(), Some(&session_id));
                        assert!(dispatched.replace((request_id, session_id)).is_none());
                    }
                    AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        request_id,
                        session_id,
                        confirmed,
                    }) => {
                        assert!(confirmed && !settled);
                        assert_eq!(dispatched.as_ref(), Some(&(request_id, session_id)));
                        settled = true;
                    }
                    AgentEvent::Timeline(TimelineEvent::Append(record)) => match record.fact {
                        TimelineFact::UserMessage { text, .. } => {
                            assert_eq!(text, format!("omp-native-{turn}"))
                        }
                        TimelineFact::AssistantMessage { text, .. } => answer.push_str(&text),
                        TimelineFact::AssistantChunk { text, .. } => streamed.push_str(&text),
                        _ => {}
                    },
                    AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)) if settled => {
                        break
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        assert_eq!(answer, format!("native-answer-{turn}"));
        assert_eq!(
            streamed, answer,
            "historical ACP replay reached the live transcript"
        );
        let native = native.unwrap();
        assert!(binding.is_some());
        if let Some((old_conversation, old_id)) = previous {
            assert_eq!(conversation, old_conversation);
            if fallback {
                assert_ne!(
                    native, old_id,
                    "stale native session did not get a fresh binding"
                );
            } else {
                assert_eq!(
                    native, old_id,
                    "OMP substituted a new session at cold turn {turn}"
                );
            }
        }
        println!("cold OMP turn {turn}: native={native}, dispatched=omp-native-{turn}");
        stop(server, connection, &endpoint).await;
        let store = e_server::storage::Store::open(Some(endpoint.state_dir().to_owned()))
            .await
            .unwrap();
        let lease = store
            .acquire(e_server::storage::ConversationId::parse(&conversation).unwrap())
            .await
            .unwrap();
        let durable = lease.info().await.unwrap().active_binding.unwrap();
        assert!(
            lease.native_context_seal(durable).await.unwrap().is_some(),
            "OMP settlement did not persist a continuation seal for turn {turn}"
        );
        let journals = managed_journals(&root);
        assert_eq!(
            journals.len(),
            if case == "clone" && turn == 2 { 2 } else { 1 }
        );
        let journal = journals
            .iter()
            .find(|path| {
                path.file_stem()
                    .unwrap()
                    .to_string_lossy()
                    .ends_with(&native)
            })
            .expect("journal for the exact attached OMP session");
        let activations = std::fs::read_to_string(journal)
            .unwrap()
            .lines()
            .filter(|line| {
                let row: serde_json::Value = serde_json::from_str(line).unwrap();
                row["type"] == "custom" && row["customType"] == "session_activation"
            })
            .count();
        assert_eq!(
            activations,
            if fallback { 0 } else { turn - 1 },
            "incorrect number of native ACP load activations"
        );
        if turn == 1 && fallback {
            if case == "clone" {
                let original = journal.with_extension("original");
                std::fs::rename(journal, &original).unwrap();
                std::fs::copy(original, journal).unwrap();
            } else {
                std::fs::remove_file(journal).unwrap();
            }
        }
        previous = Some((conversation, native));
    }
}

fn managed_journals(root: &Path) -> Vec<PathBuf> {
    fn visit(dir: &Path, journals: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                visit(&entry.path(), journals);
            } else if entry.path().extension().is_some_and(|s| s == "jsonl") {
                journals.push(entry.path());
            }
        }
    }
    let mut journals = Vec::new();
    visit(&root.join("managed-omp"), &mut journals);
    journals
}

async fn scenario() {
    let root = PathBuf::from(std::env::var_os("E_TEST_OMP_ROOT").unwrap());
    let cwd = root.join("project");
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let executable = root.join(if cfg!(windows) {
        "e-server.exe"
    } else {
        "e-server"
    });
    std::fs::copy(env!("CARGO_BIN_EXE_e-server"), &executable).unwrap();
    let (mut server, mut connection) = start(&executable, &endpoint).await;
    let model = Some(ModelSelection {
        provider: "probe".into(),
        model: "localtest".into(),
        reasoning_effort: Some("off".into()),
    });
    let (conversation, mut control, _) = attach(
        &mut connection,
        AttachTarget::NewOmp {
            cwd: Some(cwd.clone()),
            executable: None,
            route: model.clone(),
        },
    )
    .await;
    let mut binding = None;
    let mut native_session = None;
    let mut id = 0;
    for stage in [
        "hello",
        "deny",
        "allow",
        "side",
        "compact",
        "upgrade",
        "history",
        "eval",
        "stop",
        "after",
        "manual",
        "empty",
        "revieweval",
        "held",
        "continued",
        "cold",
    ] {
        println!("stage {stage}");
        id += 1;
        let previous = binding;
        let previous_native = native_session.clone();
        if stage == "cold" {
            stop(server, connection, &endpoint).await;
            (server, connection) = start(&executable, &endpoint).await;
            control = reopen(&mut connection, &conversation, false).await;
            binding = None;
        }
        let action = if stage == "manual" {
            Action::SetSessionPermission {
                level: Some(PermissionLevel::Manual),
            }
        } else if stage == "compact" {
            Action::NativeControl {
                control: e_runtime::shared_session::NativeControl::Compact {
                    instructions: String::new(),
                },
            }
        } else if stage == "side" {
            Action::Btw {
                question: "omp-probe-side".into(),
            }
        } else {
            Action::Submit {
                text: format!("omp-probe-{stage}"),
                route: Route {
                    backend: BackendId::Omp,
                    model: model.clone(),
                },
                delivery: PromptDelivery::Asap,
            }
        };
        connection
            .send(&ClientMessage::Act {
                id,
                generation: control.generation,
                binding,
                action,
            })
            .await
            .unwrap();
        let mut answer = String::new();
        let mut streamed = String::new();
        let mut reviewed = false;
        let mut ended = false;
        let mut dispatched = None;
        let mut settled = false;
        loop {
            let msg = connection.recv::<ServerMessage>().await.unwrap().unwrap();
            match msg {
                ServerMessage::Reply {
                    error: Some(error), ..
                }
                | ServerMessage::Error { message: error }
                | ServerMessage::Update {
                    update: Update::Failure(error),
                    ..
                } => panic!("{error}"),
                ServerMessage::Reply {
                    id: reply,
                    error: None,
                    ..
                } if matches!(stage, "compact" | "manual") && reply == id => break,
                ServerMessage::Update {
                    update: Update::Binding(value),
                    ..
                } => {
                    binding = value;
                }
                ServerMessage::Update {
                    update: Update::Btw { exchange, .. },
                    ..
                } if exchange.state != BtwState::Pending => {
                    assert_eq!(exchange.state, BtwState::Answered("answer- side".into()));
                    break;
                }
                ServerMessage::Update {
                    update: Update::Agent(event),
                    ..
                } => match event {
                    AgentEvent::Session(SessionEvent::Attached(attached)) => {
                        native_session = Some(attached.id);
                    }
                    AgentEvent::Interaction(InteractionEvent::PromptDispatched {
                        request_id,
                        session_id,
                        ..
                    }) => {
                        assert_eq!(Some(&session_id), native_session.as_ref());
                        assert!(
                            dispatched.replace((request_id, session_id)).is_none(),
                            "duplicate native dispatch in {stage}"
                        );
                    }
                    AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        request_id,
                        session_id,
                        confirmed,
                    }) => {
                        assert!(confirmed && !settled);
                        assert_eq!(dispatched.as_ref(), Some(&(request_id, session_id)));
                        settled = true;
                    }
                    AgentEvent::Interaction(InteractionEvent::Approval {
                        review: Some(review),
                        ..
                    }) => {
                        assert_eq!(Some(review.key.binding), binding);
                        assert!(
                            !reviewed
                                && matches!(
                                    stage,
                                    "allow" | "deny" | "upgrade" | "empty" | "revieweval" | "held"
                                ),
                            "unexpected approval in {stage}: {:?} {:?}",
                            review.policy_reason,
                            review.fields.iter().map(|f| &f.label).collect::<Vec<_>>()
                        );
                        if stage == "empty" {
                            assert!(review.fields.iter().any(|field| field.value == "{}"));
                        }
                        reviewed = true;
                        id += 1;
                        connection
                            .send(&ClientMessage::Act {
                                id,
                                generation: control.generation,
                                binding,
                                action: if stage == "held" {
                                    Action::StopMain
                                } else if stage == "upgrade" {
                                    Action::SetSessionPermission {
                                        level: Some(PermissionLevel::Full),
                                    }
                                } else {
                                    Action::DecideApproval {
                                        key: review.key,
                                        decision: if matches!(stage, "deny" | "revieweval") {
                                            ApprovalDecision::Deny
                                        } else {
                                            ApprovalDecision::Approve
                                        },
                                    }
                                },
                            })
                            .await
                            .unwrap();
                    }
                    AgentEvent::Timeline(TimelineEvent::Append(record)) => {
                        check_visible_tool(&record.fact);
                        match record.fact {
                            TimelineFact::AssistantMessage { text, .. } => {
                                answer.push_str(&text);
                            }
                            TimelineFact::AssistantChunk { text, .. } => {
                                streamed.push_str(&text);
                                if stage == "stop" && streamed == "waiting" {
                                    id += 1;
                                    connection
                                        .send(&ClientMessage::Act {
                                            id,
                                            generation: control.generation,
                                            binding,
                                            action: Action::Interrupt,
                                        })
                                        .await
                                        .unwrap();
                                }
                            }
                            TimelineFact::TurnEnd { reason, .. } => {
                                assert_eq!(
                                    reason.as_deref(),
                                    Some(if matches!(stage, "stop" | "held") {
                                        "cancelled"
                                    } else {
                                        "end_turn"
                                    })
                                );
                                ended = true;
                            }
                            _ => {}
                        }
                    }
                    AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)) if ended => break,
                    _ => {}
                },
                _ => {}
            }
        }
        if matches!(stage, "side" | "compact" | "manual") {
            continue;
        }
        assert!(settled, "no matching native settlement in {stage}");
        if matches!(
            stage,
            "stop" | "after" | "empty" | "revieweval" | "held" | "continued"
        ) {
            assert!(previous.is_some() && previous_native.is_some());
            assert_eq!(binding, previous, "lost OMP binding during {stage}");
            assert_eq!(
                native_session, previous_native,
                "changed native session during {stage}"
            );
        } else if stage == "cold" {
            assert!(binding.is_some() && native_session.is_some());
            assert_ne!(binding, previous, "cold launch retained the old binding");
            assert_ne!(
                native_session, previous_native,
                "cold launch reused an unverified native session"
            );
        }
        if matches!(stage, "upgrade" | "empty" | "revieweval") {
            assert!(reviewed, "missing Manual review in {stage}");
        }
        if !matches!(stage, "stop" | "held") {
            assert_eq!(streamed, answer);
            assert!(answer.contains(&format!("answer-{stage}")), "{answer}");
        }
        if stage == "deny" {
            assert!(reviewed && !cwd.join("deny.txt").exists());
        }
        if stage == "held" {
            assert!(reviewed && !cwd.join("held.txt").exists());
        }
        if matches!(stage, "allow" | "after") {
            assert_eq!(reviewed, stage == "allow");
            assert_eq!(
                std::fs::read_to_string(cwd.join(format!("{stage}.txt"))).unwrap(),
                format!("verified-{stage}")
            );
        }
    }
    stop(server, connection, &endpoint).await;
    let (server, mut connection) = start(&executable, &endpoint).await;
    reopen(&mut connection, &conversation, true).await;
    stop(server, connection, &endpoint).await;
}

async fn start(executable: &Path, endpoint: &Endpoint) -> (Child, Connection) {
    let mut server = Command::new(executable)
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .env(
            "EAGENT_CONFIG_DIR",
            executable.parent().unwrap().join("config"),
        )
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let connection = loop {
        assert!(server.try_wait().unwrap().is_none());
        if let Ok(connection) = endpoint.connect().await {
            break connection;
        }
        sleep(Duration::from_millis(30)).await;
    };
    (server, connection)
}

async fn stop(mut server: Child, mut connection: Connection, endpoint: &Endpoint) {
    connection.send(&ClientMessage::Detach).await.unwrap();
    drop(connection);
    assert!(timeout(Duration::from_secs(15), server.wait())
        .await
        .expect("settled OMP service did not exit after detach")
        .unwrap()
        .success());
    assert!(
        endpoint.try_lock_service().is_ok(),
        "service retained its endpoint lock"
    );
}

async fn attach(
    connection: &mut Connection,
    target: AttachTarget,
) -> (String, Control, AttachMode) {
    let desktop = std::env::var_os("E_TEST_OMP_DESKTOP").is_some();
    connection
        .send(&ClientMessage::AttachWithPrompts {
            frontend: if desktop {
                Frontend::Desktop
            } else {
                Frontend::Tui
            },
            target,
            continuity: None,
        })
        .await
        .unwrap();
    let settings = connection
        .recv::<e_runtime::prompt::Settings>()
        .await
        .unwrap()
        .unwrap();
    let mut sections = Vec::new();
    if desktop {
        sections.push(Section {
            id: "desktop.image".into(),
            text: "Image guidance".into(),
        });
        if settings.chart {
            sections.push(Section {
                id: "desktop.chart".into(),
                text: "Chart guidance".into(),
            });
        }
    }
    connection.send(&sections).await.unwrap();
    let reply = connection.recv::<ServerMessage>().await.unwrap().unwrap();
    let ServerMessage::Attached {
        conversation,
        control,
        mode,
        binding: None,
        backend: BackendId::Omp,
        ..
    } = reply
    else {
        panic!(
            "expected a lazy OMP attachment: {}",
            serde_json::to_string(&reply).unwrap()
        );
    };
    assert!(control.controller);
    (conversation, control, mode)
}

async fn reopen(connection: &mut Connection, conversation: &str, cold: bool) -> Control {
    let (id, control, mode) = attach(
        connection,
        AttachTarget::Existing {
            conversation: conversation.into(),
            cursor: Some(Cursor {
                stream: "unretained".into(),
                sequence: 0,
                before: None,
            }),
        },
    )
    .await;
    assert_eq!(id, conversation);
    let AttachMode::Snapshot { state_events, .. } = mode else {
        panic!("expected a durable history snapshot");
    };
    let mut history = connection.recv::<ServerMessage>().await.unwrap().unwrap();
    for _ in 0..state_events {
        let frame = connection.recv::<ServerMessage>().await.unwrap().unwrap();
        assert!(
            !matches!(
                frame,
                ServerMessage::SnapshotEvent {
                    event: AgentEvent::Session(SessionEvent::Attached(_))
                }
            ),
            "passive reopen attached a native session"
        );
    }
    let expected = [
        "omp-probe-stop",
        "omp-probe-after",
        "answer-after",
        "omp-probe-held",
        "omp-probe-continued",
        "answer-continued",
        "omp-probe-cold",
        "answer-cold",
    ];
    let mut observed = Vec::new();
    loop {
        let ServerMessage::History { before, entries } = history else {
            panic!(
                "expected durable history page: {}",
                serde_json::to_string(&history).unwrap()
            );
        };
        for entry in entries {
            if let HistoryFact::User(text) | HistoryFact::Assistant { text, .. } = entry.fact {
                if expected.iter().any(|marker| text.contains(marker)) {
                    observed.push((entry.sequence, text));
                }
            }
        }
        let Some(before) = before else { break };
        connection
            .send(&ClientMessage::Older { before })
            .await
            .unwrap();
        history = connection.recv::<ServerMessage>().await.unwrap().unwrap();
    }
    observed.sort_by_key(|entry| entry.0);
    assert_eq!(
        observed
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>(),
        &expected[..if cold { 8 } else { 6 }],
        "cold handoff changed the durable dialogue"
    );
    control
}

fn check_visible_tool(fact: &TimelineFact) {
    let id = match fact {
        TimelineFact::ToolSnapshot { fact, .. } => return check_visible_tool(fact),
        TimelineFact::ToolPreparation { id, .. } => id,
        TimelineFact::ToolCall(call) => &call.id,
        TimelineFact::ToolResult { activity_id, .. } => activity_id,
        _ => return,
    };
    assert!(
        !id.starts_with("lookup_"),
        "history tool leaked into the timeline: {id}"
    );
}
