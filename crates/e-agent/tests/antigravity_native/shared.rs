use std::{
    fs,
    io::{self, BufRead, Write},
    path::Path,
    time::{Duration, Instant},
};

use e_runtime::{
    agent::{AgentStatus, InteractionEvent, SessionEvent, TimelineEvent, TimelineFact},
    local_ipc::{Connection, Endpoint},
    shared_session::{
        Action, AttachMode, AttachTarget, ClientMessage, Cursor, FrontendPresence, HistoryFact,
        PresenceSnapshot, ServerMessage, Update,
    },
    AgentEvent, BackendId, Binding, QuestionAnswer,
};
use e_server::storage::{ConversationId, DeliveryKind, DeliveryState, RecordContent, Store};
use serde_json::{json, Value};

const INPUT: &str = "Ordinary shared ACP input";
const START: &str = "ACP fixture";
const PROGRESS: &str = " live progress";
const NATIVE: &str = "fixture-session";

pub(super) async fn next(client: &mut Connection) -> ServerMessage {
    let message = client
        .recv()
        .await
        .unwrap()
        .expect("shared ACP disconnected");
    match &message {
        ServerMessage::Error { message }
        | ServerMessage::Update {
            update: Update::Failure(message),
            ..
        } => panic!("{message}"),
        _ => message,
    }
}

pub(super) fn submission(text: &str) -> Action {
    Action::Submit {
        text: text.into(),
        route: e_runtime::shared_session::Route {
            backend: BackendId::Antigravity,
            model: None,
        },
        delivery: e_runtime::prompt_queue::PromptDelivery::Asap,
    }
}

pub(super) async fn act(
    client: &mut Connection,
    generation: u64,
    id: u64,
    binding: Option<Binding>,
    action: Action,
) {
    client
        .send(&ClientMessage::Act {
            generation,
            id,
            binding,
            action,
        })
        .await
        .unwrap();
}

pub(super) async fn join(
    endpoint: &Endpoint,
    conversation: &str,
    cursor: Option<Cursor>,
) -> Connection {
    let mut client = endpoint.connect().await.unwrap();
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.into(),
                cursor,
            },
        })
        .await
        .unwrap();
    client
}

pub(super) fn snapshot_cursor() -> Option<Cursor> {
    Some(Cursor {
        stream: "expired".into(),
        sequence: 0,
        before: None,
    })
}

async fn progress(client: &mut Connection) -> u64 {
    loop {
        if let ServerMessage::Update {
            sequence,
            update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
            ..
        } = next(client).await
        {
            if matches!(&record.fact, TimelineFact::AssistantChunk { text, .. } if text == PROGRESS)
            {
                return sequence;
            }
        }
    }
}

pub(super) async fn start_service(root: &Path) -> (Endpoint, tokio::process::Child, Connection) {
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let executable = std::env::current_exe().unwrap();
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .env("EAGENT_CONFIG_DIR", root.join("config"))
        .env("EAGENT_ANTIGRAVITY_EXECUTABLE", &executable)
        .env("EAGENT_CODEX_EXECUTABLE", &executable)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let client = loop {
        assert!(server.try_wait().unwrap().is_none());
        if let Ok(client) = endpoint.connect().await {
            break client;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    (endpoint, server, client)
}

pub(super) async fn open_shared(
    root: &Path,
    workspace: &str,
) -> (Endpoint, tokio::process::Child, Connection) {
    let cwd = root.join(workspace);
    fs::create_dir(&cwd).unwrap();
    let (endpoint, server, mut a) = start_service(root).await;
    a.send(&ClientMessage::Attach {
        target: AttachTarget::NewAntigravity {
            route: None,
            cwd: Some(cwd),
            executable: Some(std::env::current_exe().unwrap()),
        },
    })
    .await
    .unwrap();
    (endpoint, server, a)
}

pub(super) async fn sharing() {
    let temp = tempfile::tempdir().unwrap();
    let (endpoint, mut server, mut a) = open_shared(temp.path(), "shared-acp").await;
    let cwd = temp.path().join("shared-acp");
    let ServerMessage::Attached {
        conversation,
        backend: BackendId::Antigravity,
        control,
        binding: None,
        ..
    } = next(&mut a).await
    else {
        panic!("new shared ACP must attach without launching a worker");
    };
    assert!(control.controller);
    assert!(
        matches!(next(&mut a).await, ServerMessage::History { entries, .. } if entries.is_empty())
    );
    assert!(!cwd.join("wire").exists());
    act(
        &mut a,
        control.generation,
        1,
        None,
        Action::SetSessionPermission {
            level: Some(e_runtime::PermissionLevel::Automatic),
        },
    )
    .await;
    act(&mut a, control.generation, 2, None, submission(INPUT)).await;
    let mut admitted = None;
    let mut attached = None;
    let mut binding = None;
    let mut replied = false;
    let mut echoes = 0;
    let mut reviewed_read = false;
    loop {
        match next(&mut a).await {
            ServerMessage::Update {
                update: Update::Binding(Some(current)),
                ..
            } => binding = Some(current),
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Session(SessionEvent::Attached(session))),
                ..
            } => attached = Some(session.id),
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                        session_id,
                        request_id,
                        ..
                    })),
                ..
            } => {
                assert_eq!(session_id, NATIVE);
                assert!(!cwd.join("joined").exists());
                admitted = Some(request_id);
            }
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                        review: Some(review),
                        ..
                    })),
                ..
            } => {
                assert!(review.fields.iter().any(|f| f.value == "sample.txt"));
                reviewed_read = true;
                act(
                    &mut a,
                    control.generation,
                    3,
                    binding,
                    Action::DecideApproval {
                        key: review.key,
                        decision: e_runtime::ApprovalDecision::Approve,
                    },
                )
                .await;
            }
            ServerMessage::Reply { id: 1 | 3, error } => assert_eq!(error, None),
            ServerMessage::Reply { id: 2, error } => {
                assert!(
                    error.is_none() && admitted.is_none(),
                    "Queue acceptance must be separate from native admission: {error:?}"
                );
                replied = true;
            }
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                ..
            } => {
                assert!(
                    !matches!(record.fact, TimelineFact::UserMessage { .. }),
                    "uncorrelated duplicate bubble"
                );
                if let TimelineFact::AssistantChunk { text, .. } = record.fact {
                    assert_eq!(text, START, "a foreign native session's chunk was accepted");
                    break;
                }
            }
            ServerMessage::Update {
                update: Update::SubmissionEcho { record, .. },
                ..
            } => {
                assert!(
                    matches!(record.fact, TimelineFact::UserMessage { text, .. } if text == INPUT)
                );
                echoes += 1;
            }
            _ => {}
        }
    }
    assert_eq!(echoes, 1);
    assert!(reviewed_read);
    assert!(replied);
    assert_eq!(attached.as_deref(), Some(NATIVE));
    let binding = binding.unwrap();
    loop {
        if let ServerMessage::Update {
            update:
                Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                    review: Some(review),
                    ..
                })),
            ..
        } = next(&mut a).await
        {
            assert_eq!(review.fields[0].value, "Get-ChildItem -Path .");
            assert!(review.fields[1].value.contains("absolute cwd missing"));
            break;
        }
    }
    act(
        &mut a,
        control.generation,
        4,
        Some(binding),
        Action::SetSessionPermission { level: None },
    )
    .await;
    loop {
        if let ServerMessage::Update {
            update:
                Update::Agent(AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { .. })),
            ..
        } = next(&mut a).await
        {
            break;
        }
    }
    let mut b = join(&endpoint, &conversation, snapshot_cursor()).await;
    let ServerMessage::Attached {
        conversation: same,
        backend: BackendId::Antigravity,
        binding: Some(current),
        control,
        stream,
        mode: AttachMode::Snapshot { state_events, .. },
        ..
    } = next(&mut b).await
    else {
        panic!("late client did not get the active ACP binding");
    };
    assert_eq!(
        (same, current, control.controller),
        (conversation.clone(), binding, false)
    );
    assert!(
        matches!(next(&mut b).await, ServerMessage::History { entries, .. }
        if entries.iter().filter(|entry| matches!(&entry.fact, HistoryFact::User(text) if text == INPUT)).count() == 1)
    );
    let mut mid_turn = false;
    for _ in 0..state_events {
        mid_turn |= matches!(next(&mut b).await, ServerMessage::SnapshotEvent { event: AgentEvent::Timeline(TimelineEvent::Append(record)) }
            if matches!(&record.fact, TimelineFact::AssistantChunk { text, .. } if text == START));
    }
    assert!(mid_turn);
    act(
        &mut a,
        control.generation,
        5,
        Some(binding),
        Action::Branch {
            point: e_runtime::shared_session::BranchPoint::BeforeLatestUser,
        },
    )
    .await;
    let (branch, text) = loop {
        if let ServerMessage::Branched {
            id: 5,
            conversation: branch,
            editor: Some(text),
            continuation: e_runtime::shared_session::BranchContinuation::HistoryHandoff,
        } = next(&mut a).await
        {
            break (branch, text);
        }
    };
    assert_eq!(text, INPUT);
    assert_ne!(branch, conversation);
    let mut side = join(&endpoint, &branch, None).await;
    assert!(matches!(
        next(&mut side).await,
        ServerMessage::Attached {
            binding: None,
            backend: BackendId::Antigravity,
            ..
        }
    ));
    assert!(
        matches!(next(&mut side).await, ServerMessage::History { entries, .. }
        if !entries.iter().any(|entry| matches!(&entry.fact, HistoryFact::User(_))))
    );
    side.send(&ClientMessage::Detach).await.unwrap();
    fs::write(cwd.join("joined"), []).unwrap();
    let sequence = progress(&mut b).await;
    assert_eq!(progress(&mut a).await, sequence);
    a.send(&ClientMessage::Detach).await.unwrap();
    b.send(&ClientMessage::Detach).await.unwrap();
    let mut presence = endpoint.connect().await.unwrap();
    presence
        .send(&ClientMessage::WatchPresence {
            conversations: vec![conversation.clone()],
        })
        .await
        .unwrap();
    loop {
        let response: PresenceSnapshot = presence.recv().await.unwrap().unwrap();
        if response.rows == [(conversation.clone(), FrontendPresence::Unattached)] {
            break;
        }
    }
    fs::write(cwd.join("release"), []).unwrap();
    let mut c = join(
        &endpoint,
        &conversation,
        Some(Cursor {
            stream,
            sequence,
            before: None,
        }),
    )
    .await;
    let ServerMessage::Attached {
        conversation: same,
        backend: BackendId::Antigravity,
        control,
        mode: AttachMode::Resume,
        ..
    } = next(&mut c).await
    else {
        panic!("last detach lost the native worker or its stream");
    };
    assert_eq!(same, conversation);
    assert!(control.controller);
    loop {
        if let ServerMessage::Update {
            update:
                Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                    request_id,
                    session_id,
                    confirmed,
                })),
            ..
        } = next(&mut c).await
        {
            assert_eq!(session_id, NATIVE);
            assert_eq!(Some(request_id), admitted);
            assert!(!confirmed, "ACP prompt reply must not settle an open tool");
            break;
        }
    }
    let mut d = join(&endpoint, &conversation, snapshot_cursor()).await;
    let ServerMessage::Attached {
        binding: Some(current),
        mode: AttachMode::Snapshot { state_events, .. },
        ..
    } = next(&mut d).await
    else {
        panic!("missing ACP replacement snapshot");
    };
    assert_eq!(current, binding);
    assert!(
        matches!(next(&mut d).await, ServerMessage::History { entries, .. }
        if entries.iter().filter(|entry| matches!(&entry.fact, HistoryFact::Assistant { text, .. } if text == &format!("{START}{PROGRESS}"))).count() == 1)
    );
    let mut open_tool = false;
    let mut uncertain = false;
    for _ in 0..state_events {
        match next(&mut d).await {
            ServerMessage::SnapshotEvent {
                event: AgentEvent::Timeline(TimelineEvent::Append(record)),
            } => {
                open_tool |= matches!(&record.fact, TimelineFact::ToolSnapshot { fact, .. } if matches!(fact.as_ref(), TimelineFact::ToolCall(call) if call.id == "open"));
            }
            ServerMessage::SnapshotEvent {
                event: AgentEvent::Session(SessionEvent::ExtensionStatus { key, text: Some(_) }),
            } => {
                uncertain |= key == "antigravity-settlement";
            }
            _ => {}
        }
    }
    assert!(open_tool && uncertain, "snapshot hid unresolved ACP work");
    act(
        &mut c,
        control.generation,
        1,
        Some(binding),
        Action::Submit {
            text: "do not send".into(),
            route: e_runtime::shared_session::Route {
                backend: BackendId::Codex,
                model: None,
            },
            delivery: e_runtime::prompt_queue::PromptDelivery::Asap,
        },
    )
    .await;
    act(
        &mut c,
        control.generation,
        2,
        Some(binding),
        Action::DelegateCodex {
            brief: "unsupported".into(),
        },
    )
    .await;
    let mut waiting = None;
    loop {
        match next(&mut c).await {
            ServerMessage::Update {
                update: Update::Submissions(entries),
                ..
            } => {
                waiting = entries.iter().find_map(|entry| {
                    (entry.text == "do not send"
                        && entry.phase == e_runtime::shared_session::SubmissionPhase::Waiting)
                        .then_some(entry.id)
                });
            }
            ServerMessage::Reply { id: 1, error } => assert_eq!(error, None),
            ServerMessage::Reply { id: 2, error } => {
                assert!(error.is_some_and(|error| error.contains("unsupported")));
                break;
            }
            _ => {}
        }
    }
    let queued = waiting.expect("unsettled ACP work must block an automatic handoff");
    fs::write(cwd.join("tool-closed"), []).unwrap();
    loop {
        if let ServerMessage::Update {
            update: Update::Agent(AgentEvent::Session(SessionEvent::Status(status))),
            ..
        } = next(&mut c).await
        {
            assert_ne!(status, AgentStatus::Idle);
            if status == AgentStatus::Waiting {
                break;
            }
        }
    }
    for (id, action) in [
        (3, Action::CancelQueuedPrompt { submission: queued }),
        (4, submission("queued one")),
        (5, submission("queued two")),
        (6, Action::StopAll),
    ] {
        act(&mut c, control.generation, id, Some(binding), action).await;
        let mut queued_count = None;
        let mut detached = false;
        let mut idle = false;
        loop {
            match next(&mut c).await {
                ServerMessage::Update {
                    update: Update::Binding(None),
                    ..
                } => detached = true,
                ServerMessage::Update {
                    update: Update::Submissions(rows),
                    ..
                } => queued_count = Some(rows.len()),
                ServerMessage::Update {
                    update:
                        Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))),
                    ..
                } => idle = true,
                ServerMessage::Update {
                    update:
                        Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                            confirmed: true,
                            ..
                        })),
                    ..
                } => panic!("Stopping the worker cannot confirm native prompt settlement"),
                ServerMessage::Reply { id: reply, error } => {
                    assert_eq!(reply, id);
                    assert_eq!(error, None);
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(
            queued_count,
            Some(match id {
                4 => 1,
                5 => 2,
                _ => 0,
            })
        );
        assert_eq!((detached, idle), (id == 6, id == 6));
    }
    assert_eq!(
        fs::read_to_string(cwd.join("wire")).unwrap(),
        "initialize\nsession/new\nsession/set_mode\nsession/prompt\n"
    );
    c.send(&ClientMessage::Detach).await.unwrap();
    d.send(&ClientMessage::Detach).await.unwrap();
    let status = tokio::time::timeout(Duration::from_secs(8), server.wait())
        .await
        .expect("retired ACP work kept the detached service alive")
        .unwrap();
    assert!(status.success());
    let store = Store::open(Some(endpoint.state_dir().to_owned()))
        .await
        .unwrap();
    let lease = store
        .acquire(ConversationId::parse(&conversation).unwrap())
        .await
        .unwrap();
    let bindings = lease.bindings().await.unwrap();
    assert_eq!(bindings.len(), 1);
    let native = bindings[0]
        .native
        .as_ref()
        .expect("advertised ACP identity");
    assert_eq!(native.source_id, NATIVE);
    assert_eq!(native.resume_ref, NATIVE);
    assert!(
        lease
            .native_context_seal(bindings[0].id.clone())
            .await
            .unwrap()
            .is_none(),
        "an advertised identity must not authorize continuation"
    );
    let pending = lease.unsettled(None).await.unwrap();
    assert!(
        matches!(pending.as_slice(), [delivery] if matches!(delivery.kind, DeliveryKind::Input { .. }) && delivery.state == DeliveryState::Accepted)
    );
    let records = lease
        .records(lease.watermark().await.unwrap(), Default::default())
        .await
        .unwrap()
        .records;
    assert!(!records
        .iter()
        .any(|(_, row)| matches!(row.content, RecordContent::RunOutcome { .. })));
}

pub(super) async fn daemon_follow_up() {
    let temp = tempfile::tempdir().unwrap();
    let (_, mut server, mut client) = open_shared(temp.path(), "shared-acp").await;
    let ServerMessage::Attached {
        conversation,
        mut control,
        ..
    } = next(&mut client).await
    else {
        panic!("missing attachment")
    };
    let mut binding = None;
    let wire = temp.path().join("shared-acp/wire");
    let live_wire = "initialize\nsession/new\nsession/prompt\nsession/prompt\n";
    for (id, input, expected) in [
        (1, "start daemons", true),
        (2, "continue with daemon", true),
        (3, "unverified daemon", false),
    ] {
        if id == 3 {
            assert_eq!(fs::read_to_string(&wire).unwrap(), live_wire);
            client.send(&ClientMessage::Detach).await.unwrap();
            drop(client);
            assert!(server.wait().await.unwrap().success());
            let (_, restarted, mut reopened) = start_service(temp.path()).await;
            server = restarted;
            reopened
                .send(&ClientMessage::Attach {
                    target: AttachTarget::Existing {
                        conversation: conversation.clone(),
                        cursor: None,
                    },
                })
                .await
                .unwrap();
            let ServerMessage::Attached {
                binding: None,
                control: reopened_control,
                ..
            } = next(&mut reopened).await
            else {
                panic!("opening saved ACP history must not attach a native session");
            };
            let ServerMessage::History { entries, .. } = next(&mut reopened).await else {
                panic!("missing saved ACP history");
            };
            assert_eq!(entries.iter().filter(|entry| matches!(&entry.fact, HistoryFact::Assistant { text, .. } if text == "Still here")).count(), 1);
            assert_eq!(fs::read_to_string(&wire).unwrap(), live_wire);
            control = reopened_control;
            assert!(control.controller);
            binding = None;
            client = reopened;
        }
        act(
            &mut client,
            control.generation,
            id,
            binding,
            submission(input),
        )
        .await;
        loop {
            match next(&mut client).await {
                ServerMessage::Update {
                    update: Update::Binding(current),
                    ..
                } => {
                    assert!(current.is_some() && binding.is_none_or(|b| Some(b) == current));
                    binding = current;
                }
                ServerMessage::Update {
                    update: Update::Agent(event),
                    ..
                } => match event {
                    AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed,
                        ..
                    }) => {
                        assert_eq!(confirmed, expected, "{input}");
                        assert!(binding.is_some());
                        break;
                    }
                    AgentEvent::Session(SessionEvent::ExtensionStatus { key, text: Some(_) })
                        if expected && key == "antigravity-settlement" =>
                    {
                        panic!("unexpected hold: {input}")
                    }
                    AgentEvent::Timeline(TimelineEvent::Append(record)) if id == 2 => {
                        assert!(
                            !matches!(
                                record.fact,
                                TimelineFact::ToolSnapshot { .. }
                                    | TimelineFact::ToolCall(_)
                                    | TimelineFact::ToolResult { .. }
                            ),
                            "old daemon leaked into the follow-up"
                        );
                    }
                    _ => (),
                },
                ServerMessage::Reply { error, .. } => assert_eq!(error, None),
                _ => (),
            }
        }
    }
    assert_eq!(
        fs::read_to_string(wire).unwrap(),
        format!("{live_wire}initialize\nsession/new\nsession/prompt\n")
    );
    client.send(&ClientMessage::Detach).await.unwrap();
    server.kill().await.unwrap();
}

const STOP_OPEN: &str = "stop with open tool";
const STOP_TIMEOUT: &str = "stop without a prompt reply";
const TOOL_CLOSE: &str = "complete open tool";
const INTERIM: &str = "Interim answer";
const FINAL: &str = "Later answer";
const THOUGHT: &str = "Fixture thought";

pub(super) async fn streamed_text(case: &str) {
    let temp = tempfile::tempdir().unwrap();
    let (endpoint, mut server, mut client) = open_shared(temp.path(), "shared-acp").await;
    let ServerMessage::Attached {
        conversation,
        control,
        ..
    } = next(&mut client).await
    else {
        panic!("expected shared attachment");
    };
    let stopping = case != TOOL_CLOSE;
    act(&mut client, control.generation, 1, None, submission(case)).await;
    let mut binding = None;
    let mut admitted = false;
    let mut failure = false;
    let mut timeline = Vec::new();
    loop {
        let update = match client.recv().await.unwrap().unwrap() {
            ServerMessage::Update { update, .. } => update,
            ServerMessage::Reply { error, .. } => {
                assert_eq!(error, None);
                continue;
            }
            ServerMessage::Error { message } => panic!("{message}"),
            _ => continue,
        };
        match update {
            Update::Binding(Some(current)) => binding = Some(current),
            Update::Binding(None) => {
                assert!(stopping && failure, "expected uncertain retirement");
                break;
            }
            Update::Failure(message) => {
                assert!(
                    stopping
                        && (message.contains("unconfirmed") || message.contains("reconciliation")),
                    "{message}"
                );
                failure = true;
            }
            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                ..
            })) => {
                admitted = true;
            }
            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                confirmed,
                ..
            })) => {
                assert!(!stopping && confirmed, "unexpected native settlement");
                break;
            }
            Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)))
                if admitted && stopping =>
            {
                panic!("active prompt became idle without confirmed settlement")
            }
            Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => {
                let fact = match record.fact {
                    TimelineFact::ToolSnapshot { fact, .. } => *fact,
                    fact => fact,
                };
                match fact {
                    TimelineFact::AssistantChunk { text, .. } if text == PROGRESS => {
                        assert!(admitted);
                        if stopping {
                            act(
                                &mut client,
                                control.generation,
                                2,
                                binding,
                                Action::StopMain,
                            )
                            .await;
                        }
                    }
                    TimelineFact::AssistantChunk { text, .. } if text == FINAL => {
                        timeline.push("later chunk".into())
                    }
                    TimelineFact::AssistantMessage {
                        text,
                        reasoning,
                        saved_sequence,
                        ..
                    } => {
                        assert!(admitted && !failure);
                        assert!(
                            saved_sequence.is_some(),
                            "unsaved assistant message: {text}"
                        );
                        assert_eq!(reasoning, if text == FINAL { "" } else { THOUGHT });
                        timeline.push(text);
                    }
                    TimelineFact::ToolResult { .. } => timeline.push("tool closed".into()),
                    TimelineFact::RunFinished if stopping => {
                        panic!("unsettled prompt reported RunFinished")
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let interim = format!("{INTERIM}{PROGRESS}");
    if stopping {
        assert_eq!(timeline, [interim.clone()]);
        assert!(fs::read_to_string(temp.path().join("shared-acp/wire"))
            .unwrap()
            .ends_with("session/cancel\n"));
    } else {
        assert_eq!(
            timeline,
            [
                interim.clone(),
                "tool closed".into(),
                "later chunk".into(),
                FINAL.into()
            ]
        );
    }

    client.send(&ClientMessage::Detach).await.unwrap();
    assert!(server.wait().await.unwrap().success());
    let store = Store::open(Some(endpoint.state_dir().to_owned()))
        .await
        .unwrap();
    let lease = store
        .acquire(ConversationId::parse(&conversation).unwrap())
        .await
        .unwrap();
    let page = lease
        .records(lease.watermark().await.unwrap(), Default::default())
        .await
        .unwrap();
    let saved: Vec<_> = page
        .records
        .iter()
        .filter_map(|(_, record)| match &record.content {
            RecordContent::Assistant { text, .. } => Some(text.as_str()),
            RecordContent::RunOutcome { .. } if stopping => {
                panic!("unsettled prompt recorded a run outcome")
            }
            _ => None,
        })
        .collect();
    let expected = if stopping {
        vec![interim.as_str()]
    } else {
        vec![interim.as_str(), FINAL]
    };
    assert_eq!(saved, expected);
    if stopping {
        let pending = lease.unsettled(None).await.unwrap();
        assert!(
            matches!(pending.as_slice(), [delivery] if matches!(delivery.kind, DeliveryKind::Input { .. }) && delivery.state == DeliveryState::Accepted)
        );
    }
}

pub(super) const STREAM_CASES: [&str; 3] = [STOP_OPEN, STOP_TIMEOUT, TOOL_CLOSE];

pub(super) fn ask_question(id: &str, question: &str, options: Value) {
    super::update(json!({
        "sessionUpdate":"tool_call", "toolCallId":id, "name":"ask_question",
        "status":"in_progress", "_meta":{"fixture":true},
        "rawInput":{"questions":[{"question":question,"options":options,"is_multi_select":true,"displayHint":"future"}],"extra":true}
    }));
    super::update(json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"pending"}));
}

async fn expect_question(client: &mut Connection, id: &str) {
    let mut saw_question = false;
    loop {
        match next(client).await {
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::Question {
                        request_id,
                        session_id,
                        questions,
                        follow_up,
                    })),
                ..
            } => {
                assert_eq!(
                    (request_id.as_str(), session_id.as_str(), follow_up),
                    (id, NATIVE, true)
                );
                let question = &questions[0];
                assert!(question.multi_select && question.allow_other);
                if id == "fixture-question-answer" {
                    assert_eq!(questions.len(), 2);
                    assert_eq!(questions[1].question, "Theme?");
                    assert!(!questions[1].multi_select);
                }
                let options = question.options.as_ref().unwrap();
                assert_eq!(options[0].label, "Compact");
                assert!(options[0].recommended);
                saw_question = true;
            }
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed,
                        ..
                    })),
                ..
            } => {
                assert!(
                    saw_question && confirmed,
                    "question must be published before clean settlement"
                );
                return;
            }
            _ => (),
        }
    }
}

async fn expect_resolution(client: &mut Connection, id: &str, expected: &str) {
    loop {
        if let ServerMessage::Update {
            update:
                Update::Agent(AgentEvent::Interaction(InteractionEvent::QuestionResolved {
                    request_id,
                    outcome,
                })),
            ..
        } = next(client).await
        {
            assert_eq!((request_id.as_str(), outcome.as_str()), (id, expected));
            return;
        }
    }
}

pub(super) async fn follow_up_questions() {
    let temp = tempfile::tempdir().unwrap();
    let (endpoint, mut server, mut client) = open_shared(temp.path(), "shared-acp").await;
    let ServerMessage::Attached {
        conversation,
        control,
        ..
    } = next(&mut client).await
    else {
        panic!("missing attachment")
    };
    act(
        &mut client,
        control.generation,
        1,
        None,
        Action::SetSessionPermission {
            level: Some(e_runtime::PermissionLevel::Full),
        },
    )
    .await;
    act(
        &mut client,
        control.generation,
        2,
        None,
        submission("fixture-question-answer"),
    )
    .await;
    let binding = loop {
        if let ServerMessage::Update {
            update: Update::Binding(Some(binding)),
            ..
        } = next(&mut client).await
        {
            break Some(binding);
        }
    };
    act(
        &mut client,
        control.generation,
        3,
        binding,
        submission("fixture-already-queued"),
    )
    .await;
    fs::write(temp.path().join("shared-acp/question-queued"), []).unwrap();
    expect_question(&mut client, "fixture-question-answer").await;

    let mut observer = join(&endpoint, &conversation, snapshot_cursor()).await;
    let ServerMessage::Attached {
        mode: e_runtime::shared_session::AttachMode::Snapshot { state_events, .. },
        ..
    } = next(&mut observer).await
    else {
        panic!("expected snapshot")
    };
    let mut replayed = false;
    for _ in 0..state_events + 1 {
        replayed |= matches!(next(&mut observer).await,
            ServerMessage::SnapshotEvent { event: AgentEvent::Interaction(InteractionEvent::Question { request_id, follow_up: true, .. }) } if request_id == "fixture-question-answer");
    }
    assert!(
        replayed,
        "settled question missing from reattachment snapshot"
    );
    observer.send(&ClientMessage::Detach).await.unwrap();
    drop(observer);

    let answer = |label: &str| Action::AnswerQuestions {
        session_id: NATIVE.into(),
        request_id: "fixture-question-answer".into(),
        answers: vec![
            QuestionAnswer {
                id: "q1".into(),
                selected: vec![label.into(), "Preview".into()],
                custom: Some("Keep shortcuts".into()),
            },
            QuestionAnswer {
                id: "q2".into(),
                selected: vec!["Dark".into()],
                custom: None,
            },
        ],
    };
    act(
        &mut client,
        control.generation,
        4,
        binding,
        answer("Invented choice"),
    )
    .await;
    loop {
        if let ServerMessage::Reply { id: 4, error } = next(&mut client).await {
            assert!(error.unwrap().contains("listed choices"));
            break;
        }
    }
    act(
        &mut client,
        control.generation,
        5,
        binding,
        answer("Compact"),
    )
    .await;
    expect_resolution(&mut client, "fixture-question-answer", "answered").await;
    loop {
        if matches!(next(&mut client).await, ServerMessage::Update {
            update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))), ..
        } if matches!(&record.fact, TimelineFact::AssistantMessage { text, .. } if text == "Queued input followed the answer"))
        {
            break;
        }
    }
    while !matches!(
        next(&mut client).await,
        ServerMessage::Update {
            update: Update::Agent(AgentEvent::Interaction(
                InteractionEvent::PromptSettlement {
                    confirmed: true,
                    ..
                }
            )),
            ..
        }
    ) {}
    act(
        &mut client,
        control.generation,
        6,
        binding,
        submission("fixture-question-cancel"),
    )
    .await;
    expect_question(&mut client, "fixture-question-cancel").await;
    act(
        &mut client,
        control.generation,
        7,
        binding,
        Action::CancelQuestions {
            request_id: "fixture-question-cancel".into(),
            session_id: NATIVE.into(),
        },
    )
    .await;
    expect_resolution(&mut client, "fixture-question-cancel", "cancelled").await;
    act(
        &mut client,
        control.generation,
        8,
        binding,
        submission("fixture-question-supersede"),
    )
    .await;
    expect_question(&mut client, "fixture-question-supersede").await;
    act(
        &mut client,
        control.generation,
        9,
        binding,
        submission("fixture-ordinary-replacement"),
    )
    .await;
    expect_resolution(&mut client, "fixture-question-supersede", "superseded").await;
    let mut text = String::new();
    loop {
        let ServerMessage::Update {
            update: Update::Agent(event),
            ..
        } = next(&mut client).await
        else {
            continue;
        };
        match event {
            AgentEvent::Interaction(InteractionEvent::Question { .. }) => {
                panic!("a different answer list cannot corroborate a pending-only tool")
            }
            AgentEvent::Timeline(TimelineEvent::Append(record)) => {
                if let TimelineFact::AssistantChunk { text: chunk, .. } = record.fact {
                    text.push_str(&chunk);
                }
            }
            AgentEvent::Interaction(InteractionEvent::PromptSettlement { confirmed, .. }) => {
                assert!(!confirmed);
                assert_eq!(text, "\nLayout?\n- [1] A different option\n");
                break;
            }
            _ => (),
        }
    }
    client.send(&ClientMessage::Detach).await.unwrap();
    server.kill().await.unwrap();
}

pub(super) fn fixture(cwd: &str) {
    assert_eq!(std::env::args().skip(1).collect::<Vec<_>>(), ["acp"]);
    let mut wire = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("wire")
        .unwrap();
    let mut lines = io::stdin().lock().lines();
    let mut cancel = None;
    while let Some(line) = lines.next() {
        let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let method = message["method"].as_str().unwrap();
        let id = &message["id"];
        let params = &message["params"];
        writeln!(wire, "{method}").unwrap();
        match method {
            "initialize" => super::reply(
                id,
                json!({"protocolVersion":1,"authMethods":[{"id":"other"}],"agentCapabilities":{
                    "loadSession":true,"sessionCapabilities":{"list":{}},"_meta":{"antigravity":{"systemPrompt":{"append":true}}}
                }}),
            ),
            "session/new" => {
                assert_eq!(
                    fs::canonicalize(params["cwd"].as_str().unwrap()).unwrap(),
                    fs::canonicalize(cwd).unwrap()
                );
                assert_eq!(params["mcpServers"], json!([]));
                let guidance = params["_meta"]["antigravity"]["systemPrompt"]["append"]
                    .as_str()
                    .unwrap();
                assert!(guidance.contains("Markdown") && !guidance.contains("e_delegate"));
                assert!(!guidance.contains("![") && !guidance.contains("echart"));
                super::reply(
                    id,
                    json!({"sessionId":NATIVE,"cwd":cwd,"modes":{"currentModeId":"default","availableModes":[{"id":"default","name":"Default"},{"id":"auto","name":"Auto"}]}}),
                );
            }
            "session/set_mode" => {
                assert_eq!(params, &json!({"sessionId":NATIVE,"modeId":"auto"}));
                super::reply(id, json!({}));
            }
            "session/prompt" => {
                assert_eq!(params["sessionId"], NATIVE);
                let chunk = |text| json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}});
                let input = params["prompt"][0]["text"].as_str().unwrap();
                if let Some(scenario @ ("start daemons" | "unverified daemon")) =
                    input.lines().next()
                {
                    if scenario == "unverified daemon" {
                        for marker in [
                            "<historical-reference>",
                            "start daemons",
                            "continue with daemon",
                            "Still here",
                        ] {
                            assert_eq!(
                                input.matches(marker).count(),
                                1,
                                "missing or duplicated handoff marker: {marker}"
                            );
                        }
                    }
                    for tool in ["timer", "server"] {
                        let mut call = json!({"sessionUpdate":"tool_call", "toolCallId":format!("{scenario}-{tool}"),
                            "kind":"execute", "name":"run_command", "status":"in_progress",
                            "rawInput":{"CommandLine":"Start-Sleep -Seconds 12", "IsDaemon":true, "WaitMsBeforeAsync":500}});
                        if scenario == "unverified daemon" && tool == "server" {
                            call["_meta"] = json!({"is_mcp_tool_call":true});
                        }
                        super::update(call.clone());
                        call["sessionUpdate"] = json!("tool_call_update");
                        call["status"] = json!("pending");
                        super::update(call.clone());
                        call["status"] = json!("in_progress");
                        super::update(call);
                    }
                    super::update(chunk("Launched"));
                    super::reply(id, json!({"stopReason":"end_turn"}));
                    if scenario == "start daemons" {
                        super::update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"start daemons-timer","status":"completed"}),
                        );
                    }
                    continue;
                }
                if input == "continue with daemon" {
                    super::update(chunk("Still "));
                    super::update(
                        json!({"sessionUpdate":"tool_call_update","toolCallId":"start daemons-server","status":"failed"}),
                    );
                    super::update(chunk("here"));
                    super::reply(id, json!({"stopReason":"end_turn"}));
                    continue;
                }
                if input.starts_with("fixture-question-") || input == "fixture-ordinary-replacement"
                {
                    if input == "fixture-question-answer" {
                        wait_for("question-queued");
                    }
                    if input != "fixture-ordinary-replacement" {
                        super::update(chunk("Please choose the layout details."));
                    }
                    if matches!(
                        input,
                        "fixture-question-answer" | "fixture-ordinary-replacement"
                    ) {
                        super::update(json!({
                            "sessionUpdate":"tool_call", "toolCallId":input, "name":"ask_question",
                            "status":"pending", "kind":"other", "rawInput":{"questions":[
                                {"question":"Layout?","options":["(Recommended) Compact","Preview"],"is_multi_select":true},
                                {"question":"Theme?","options":["Light","Dark"],"is_multi_select":false}
                            ]}
                        }));
                        super::update(chunk("\nLayout?\n- [1] "));
                        super::update(chunk(if input == "fixture-question-answer" {
                            "(Recommended) Compact\n- [2] Preview\n\nTheme?\n- [1] Light\n- [2] Dark\n"
                        } else {
                            "A different option\n"
                        }));
                    } else {
                        ask_question(
                            input,
                            "What layout should we use?",
                            json!(["(Recommended) Compact", "Preview"]),
                        );
                    }
                    super::reply(id, json!({"stopReason":"end_turn"}));
                    continue;
                } else if input.starts_with("Answers to your questions:") {
                    assert_eq!(input, "Answers to your questions:\n1. Layout?: Compact; Preview; Keep shortcuts\n2. Theme?: Dark\n");
                    fs::write("question-answered", []).unwrap();
                    super::reply(id, json!({"stopReason":"end_turn"}));
                    continue;
                } else if input == "fixture-already-queued" {
                    assert!(
                        Path::new("question-answered").exists(),
                        "queued input overtook the answer"
                    );
                    super::update(chunk("Queued input followed the answer"));
                    super::reply(id, json!({"stopReason":"end_turn"}));
                    continue;
                }
                if STREAM_CASES.contains(&input) {
                    if input != STOP_TIMEOUT {
                        super::update(
                            json!({"sessionUpdate":"tool_call","toolCallId":"open","title":"Fixture background work","kind":"other","status":"pending"}),
                        );
                    }
                    super::update(
                        json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":THOUGHT}}),
                    );
                    super::update(chunk(INTERIM));
                    if input == TOOL_CLOSE {
                        super::update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"open","status":"in_progress"}),
                        );
                    }
                    super::update(chunk(PROGRESS));
                    if input == TOOL_CLOSE {
                        super::update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"open","status":"completed"}),
                        );
                        super::update(chunk(FINAL));
                        super::reply(id, json!({"stopReason":"end_turn"}));
                    } else {
                        cancel = Some((id.clone(), input == STOP_OPEN));
                    }
                    continue;
                }
                assert_eq!(params["prompt"], json!([{"type":"text","text":INPUT}]));
                super::notify(
                    "session/update",
                    json!({"sessionId":"foreign","update":chunk("foreign text")}),
                );
                let changed_operands = |lines: &mut dyn Iterator<Item = io::Result<String>>,
                                        phase: &str,
                                        expected: &str| {
                    for (kind, before, after) in [
                        (
                            "execute",
                            json!({"rawInput":{"CommandLine":"pwd"}}),
                            json!({"rawInput":{"CommandLine":"whoami","cwd":cwd}}),
                        ),
                        (
                            "read",
                            json!({"locations":[{"path":"sample.txt","line":5},{"path":"b"}]}),
                            json!({"locations":[{"path":"sample.txt"},{"path":"c"}]}),
                        ),
                        (
                            if phase == "full" {
                                "future_tool_kind"
                            } else {
                                "search"
                            },
                            json!({"rawInput":{"Query":"first"}}),
                            json!({"rawInput":{"Query":"second"}}),
                        ),
                    ] {
                        let id = format!("{phase}-{kind}");
                        let mut tool = json!({"toolCallId":id,"kind":kind,"title":"Native operation","status":"pending"});
                        let mut announced = tool.clone();
                        announced["sessionUpdate"] = json!("tool_call");
                        announced
                            .as_object_mut()
                            .unwrap()
                            .extend(before.as_object().unwrap().clone());
                        super::update(announced);
                        if phase == "automatic" && kind == "read" {
                            tool["locations"] = json!([{"path":"sample.txt"},{"path":"b"}]);
                            super::emit(
                                json!({"jsonrpc":"2.0","id":"sparse","method":"session/request_permission","params":{"sessionId":NATIVE,"toolCall":tool,"options":[{"optionId":"one","kind":"allow_once","name":"Allow once"}]}}),
                            );
                            let answer: Value =
                                serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
                            assert_eq!(answer["result"]["outcome"]["optionId"], "one", "{answer}");
                        }
                        tool.as_object_mut()
                            .unwrap()
                            .extend(after.as_object().unwrap().clone());
                        super::emit(
                            json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{"sessionId":NATIVE,"toolCall":tool,"options":[{"optionId":"persist","kind":"allow_always","name":"Always"},{"optionId":"one","kind":"allow_once","name":"Allow once"}]}}),
                        );
                        let answer: Value =
                            serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
                        assert_eq!(answer["id"], id);
                        assert_eq!(answer["result"]["outcome"]["outcome"], expected);
                        if expected == "selected" {
                            assert_eq!(answer["result"]["outcome"]["optionId"], "one");
                        }
                        super::update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"cancelled"}),
                        );
                    }
                };
                changed_operands(&mut lines, "automatic", "cancelled");
                super::update(chunk(START));
                super::emit(
                    json!({"jsonrpc":"2.0","id":"ordinary","method":"session/request_permission","params":{"sessionId":NATIVE,"toolCall":{"toolCallId":"ordinary","title":"Run command","kind":"execute","rawInput":{"CommandLine":"Get-ChildItem -Path ."}},"options":[{"optionId":"persist","kind":"allow_always","name":"Always"},{"optionId":"one","kind":"allow_once","name":"Run once"}]}}),
                );
                let decision: Value =
                    serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
                assert_eq!(decision["id"], "ordinary");
                assert_eq!(decision["result"]["outcome"]["optionId"], "one");
                wait_for("joined");
                super::update(chunk(PROGRESS));
                wait_for("release");
                changed_operands(&mut lines, "full", "selected");
                for (tool, expected) in [
                    (
                        json!({"toolCallId":"trust","kind":"execute","title":"Trust workspace?","rawInput":{"consent":"trust workspace"}}),
                        "cancelled",
                    ),
                    (
                        json!({"toolCallId":"read","kind":"read","title":"Read file","locations":[{"path":"a.txt"}]}),
                        "selected",
                    ),
                    (
                        json!({"toolCallId":"edit","kind":"edit","title":"Edit file","content":[{"type":"diff","path":"a.txt","oldText":"a","newText":"b"}]}),
                        "selected",
                    ),
                    (
                        json!({"toolCallId":"write-file","kind":"edit","title":"write_file","rawInput":{"Path":r"D:\src\blocks.js","Content":"body","Overwrite":true},"locations":[{"path":"D:/src/blocks.js"}],"content":[{"type":"diff","path":"/D:/src/blocks.js","newText":"body"}]}),
                        "selected",
                    ),
                    (
                        json!({"toolCallId":"large-edit","kind":"edit","title":"write_file","rawInput":{"Path":"new.js","Content":"x".repeat(70_000)}}),
                        "selected",
                    ),
                ] {
                    super::emit(
                        json!({"jsonrpc":"2.0","id":tool["toolCallId"],"method":"session/request_permission","params":{"sessionId":NATIVE,"toolCall":tool,"options":[{"optionId":"one","kind":"allow_once","name":"Allow once"}]}}),
                    );
                    let answer: Value =
                        serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
                    assert_eq!(answer["id"], tool["toolCallId"]);
                    assert_eq!(answer["result"]["outcome"]["outcome"], expected);
                }
                super::update(
                    json!({"sessionUpdate":"tool_call","toolCallId":"open","title":"Fixture background work","kind":"other","status":"in_progress"}),
                );
                super::reply(id, json!({"stopReason":"end_turn"}));
                wait_for("tool-closed");
                super::update(
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"open","status":"completed",
                        "content":[{"type":"content","content":{"type":"text","text":"ACP_TOOL_CLOSED"}}]}),
                );
            }
            "session/cancel" => {
                assert!(id.is_null());
                assert_eq!(params["sessionId"], NATIVE);
                let (prompt, replies) = cancel.take().expect("unexpected cancel");
                if replies {
                    super::reply(&prompt, json!({"stopReason":"cancelled"}));
                }
            }
            _ => panic!("unexpected fixture request: {message}"),
        }
    }
}

pub(super) fn wait_for(path: &str) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !Path::new(path).exists() {
        assert!(Instant::now() < deadline, "timed out waiting for {path}");
        std::thread::sleep(Duration::from_millis(10));
    }
}
