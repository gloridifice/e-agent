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
    AgentEvent, BackendId, Binding,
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

pub(super) async fn sharing() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("shared-acp");
    fs::create_dir(&cwd).unwrap();
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .env_remove("EAGENT_EXPERIMENTAL_AGY_DELEGATION")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut a = loop {
        assert!(server.try_wait().unwrap().is_none());
        if let Ok(client) = endpoint.connect().await {
            break client;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    a.send(&ClientMessage::Attach {
        target: AttachTarget::NewAntigravity {
            route: None,
            cwd: Some(cwd.clone()),
            executable: Some(std::env::current_exe().unwrap()),
        },
    })
    .await
    .unwrap();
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
    act(&mut a, control.generation, 1, None, submission(INPUT)).await;
    let mut admitted = None;
    let mut attached = None;
    let mut binding = None;
    let mut replied = false;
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
            ServerMessage::Reply { id: 1, error } => {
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
                if let TimelineFact::AssistantChunk { text, .. } = record.fact {
                    assert_eq!(text, START, "a foreign native session's chunk was accepted");
                    break;
                }
            }
            _ => {}
        }
    }
    assert!(replied);
    assert_eq!(attached.as_deref(), Some(NATIVE));
    let binding = binding.unwrap();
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
        if entries.iter().any(|entry| matches!(&entry.fact, HistoryFact::User(text) if text == INPUT)))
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
        2,
        Some(binding),
        Action::Branch {
            point: e_runtime::shared_session::BranchPoint::BeforeLatestUser,
        },
    )
    .await;
    let ServerMessage::Branched {
        id: 2,
        conversation: branch,
        editor: Some(text),
        continuation: e_runtime::shared_session::BranchContinuation::HistoryHandoff,
    } = next(&mut a).await
    else {
        panic!("missing private branch result");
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
        if entries.iter().filter(|entry| matches!(&entry.fact, HistoryFact::Assistant(text) if text == &format!("{START}{PROGRESS}"))).count() == 1)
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
        (4, Action::Interrupt),
    ] {
        act(&mut c, control.generation, id, Some(binding), action).await;
        let mut detached = false;
        let mut idle = false;
        loop {
            match next(&mut c).await {
                ServerMessage::Update {
                    update: Update::Binding(None),
                    ..
                } => detached = true,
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
        assert_eq!((detached, idle), (id == 4, id == 4));
    }
    assert_eq!(
        fs::read_to_string(cwd.join("wire")).unwrap(),
        "initialize\nsession/new\nsession/prompt\n"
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
    assert!(
        bindings[0].native.is_none(),
        "ACP advertisement is not a verified continuation"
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

pub(super) fn fixture(cwd: &str) {
    assert_eq!(
        std::env::args().skip(1).collect::<Vec<_>>(),
        ["acp", "--dangerously-skip-permissions"]
    );
    let mut wire = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("wire")
        .unwrap();
    let mut mcp = None;
    for line in io::stdin().lock().lines() {
        let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let method = message["method"].as_str().unwrap();
        let id = &message["id"];
        let params = &message["params"];
        writeln!(wire, "{method}").unwrap();
        match method {
            "initialize" => super::reply(
                id,
                json!({"protocolVersion":1,"agentCapabilities":{
                    "loadSession":true,"sessionCapabilities":{"list":{}},"_meta":{"antigravity":{"systemPrompt":{"append":true}}}
                }}),
            ),
            "session/new" => {
                assert_eq!(
                    fs::canonicalize(params["cwd"].as_str().unwrap()).unwrap(),
                    fs::canonicalize(cwd).unwrap()
                );
                let [descriptor] = params["mcpServers"].as_array().unwrap().as_slice() else {
                    panic!("expected the history-only stdio MCP server");
                };
                let mut history = super::managed::Mcp::connect(descriptor);
                let list = history.rpc(2, "tools/list", json!({}));
                let tools: Vec<_> = list["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|tool| tool["name"].as_str().unwrap())
                    .collect();
                assert_eq!(tools, ["e_history_search", "e_history_read"]);
                mcp = Some(history);
                super::reply(id, json!({"sessionId":NATIVE,"cwd":cwd}));
            }
            "session/prompt" => {
                assert_eq!(params["sessionId"], NATIVE);
                assert_eq!(params["prompt"], json!([{"type":"text","text":INPUT}]));
                let chunk = |text| json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}});
                super::notify(
                    "session/update",
                    json!({"sessionId":"foreign","update":chunk("foreign text")}),
                );
                let history = mcp.as_mut().unwrap();
                let search =
                    json!({"name":"e_history_search","arguments":{"kind":"user","keyword":INPUT}});
                let denied = history.rpc(3, "tools/call", search.clone());
                assert_eq!(denied["isError"], true);
                super::update(chunk(START));
                wait_for("joined");
                let response = history.rpc(4, "tools/call", search);
                assert_eq!(response["isError"], false, "{response}");
                let payload: Value =
                    serde_json::from_str(response["content"][0]["text"].as_str().unwrap()).unwrap();
                let [record] = payload["records"].as_array().unwrap().as_slice() else {
                    panic!("expected admitted input ID");
                };
                let response = history.rpc(
                    5,
                    "tools/call",
                    json!({"name":"e_history_read","arguments":{"id":record["id"]}}),
                );
                assert_eq!(response["isError"], false, "{response}");
                let payload: Value =
                    serde_json::from_str(response["content"][0]["text"].as_str().unwrap()).unwrap();
                assert_eq!(payload["message"]["text"], INPUT);
                super::update(chunk(PROGRESS));
                wait_for("release");
                super::update(
                    json!({"sessionUpdate":"tool_call","toolCallId":"open","title":"Fixture background work","kind":"other","status":"in_progress"}),
                );
                super::reply(id, json!({"stopReason":"end_turn"}));
                wait_for("tool-closed");
                super::update(
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"open","status":"completed"}),
                );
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
