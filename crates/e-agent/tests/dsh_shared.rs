use std::{fs, path::Path, time::Duration};

use e_runtime::{
    agent::{AgentStatus, SessionEvent, TimelineEvent, TimelineFact},
    local_ipc::{Connection, Endpoint},
    shared_session::{
        Action, AttachMode, AttachTarget, ClientMessage, Cursor, FrontendPresence, HistoryFact,
        PresenceSnapshot, ServerMessage, Update,
    },
    AgentEvent, BackendId, Binding,
};
use e_server::{
    composition::dsh::{protocol::WIRE_PROTOCOL_VERSION, setup},
    storage::{ConversationId, DeliveryKind, DeliveryState, RecordContent, Store},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::{net::TcpListener, sync::oneshot, time::timeout};
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};

const INPUT: &str = "One ordinary shared DSH prompt";
const START: &str = "DSH fixture";
const CHUNK: &str = " shared progress";
const ANSWER: &str = "DSH fixture shared progress";
const TOKEN: &str = "fixture-token";

fn fixture_home(home: &Path) {
    let profile = home.join("profiles/e");
    fs::create_dir_all(profile.join("packages/dsh-tui-bridge")).unwrap();
    fs::create_dir_all(profile.join("node_modules/dsh-tui-bridge")).unwrap();
    for file in setup::embedded_files() {
        let target = profile.join("packages/dsh-tui-bridge").join(file.path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, file.bytes).unwrap();
    }
    fs::write(home.join("dsh-tui.token"), TOKEN).unwrap();
    fs::write(
        profile.join("package.json"),
        r#"{"dependencies":{"dsh-tui-bridge":"workspace:*"}}"#,
    )
    .unwrap();
    fs::write(
        profile.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\n",
    )
    .unwrap();
    fs::write(
        profile.join("cordis.patch.yml"),
        "- insert:\n    - id: tui-bridge\n",
    )
    .unwrap();
    fs::write(
        profile.join(".dshe-setup.json"),
        json!({
            "schemaVersion": 1, "profile": "e", "bridgeDigest": setup::bridge_digest(),
            "wireProtocol": WIRE_PROTOCOL_VERSION,
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(setup::check_setup_status(home), setup::SetupStatus::Ready);
}

async fn next(client: &mut Connection) -> ServerMessage {
    let message = client.recv().await.unwrap().unwrap();
    match &message {
        ServerMessage::Error { message }
        | ServerMessage::Update {
            update: Update::Failure(message),
            ..
        } => panic!("{message}"),
        _ => message,
    }
}

async fn prompt(
    client: &mut Connection,
    generation: u64,
    id: u64,
    binding: Option<Binding>,
    text: &str,
) {
    client
        .send(&ClientMessage::Act {
            generation,
            id,
            binding,
            action: Action::Submit {
                text: text.into(),
                route: e_runtime::shared_session::Route {
                    backend: BackendId::Dsh,
                    model: None,
                },
                delivery: e_runtime::prompt_queue::PromptDelivery::Asap,
            },
        })
        .await
        .unwrap();
}

async fn reply(client: &mut Connection, expected_id: u64) -> Option<String> {
    loop {
        if let ServerMessage::Reply { id, error } = next(client).await {
            assert_eq!(id, expected_id);
            return error;
        }
    }
}

async fn join(endpoint: &Endpoint, conversation: &str) -> Connection {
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
    client
}

async fn chunk(client: &mut Connection, expected: &str) -> u64 {
    loop {
        if let ServerMessage::Update {
            sequence,
            update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
        } = next(client).await
        {
            if matches!(record.fact, TimelineFact::AssistantChunk { text, .. } if text == expected)
            {
                return sequence;
            }
        }
    }
}

async fn send(ws: &mut WebSocketStream<tokio::net::TcpStream>, value: Value) {
    ws.send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}

async fn event(ws: &mut WebSocketStream<tokio::net::TcpStream>, seq: u64, kind: &str, data: Value) {
    send(
        ws,
        json!({"type":"event", "event":{"seq":seq,"type":kind,"data":data}}),
    )
    .await;
}

async fn recv(ws: &mut WebSocketStream<tokio::net::TcpStream>) -> Value {
    serde_json::from_str(
        ws.next()
            .await
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap()
            .as_str(),
    )
    .unwrap()
}

async fn evidence(
    ws: &mut WebSocketStream<tokio::net::TcpStream>,
    kind: &str,
    session: &str,
    request: u64,
    message: &str,
) {
    send(
        ws,
        json!({"type":kind, "sessionId":session, "requestId":request, "messageId":message}),
    )
    .await;
}

#[tokio::test]
async fn dsh_shares_one_native_dispatch_without_claiming_settlement() {
    evidence_limited(Some(false)).await;
    evidence_limited(Some(true)).await;
}

#[tokio::test]
async fn incompatible_dsh_bridge_never_receives_a_prompt() {
    evidence_limited(None).await;
}

async fn evidence_limited(admission: Option<bool>) {
    timeout(Duration::from_secs(30), async {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("dsh-home");
        fixture_home(&home);
        let cwd = temp.path().to_owned();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/dsh-tui", listener.local_addr().unwrap());
        let (more_tx, more_rx) = oneshot::channel();
        let (finish_tx, finish_rx) = oneshot::channel();
        let (check_tx, check_rx) = oneshot::channel();
        let peer = tokio::spawn(async move {
            let mut ws = loop {
                let (stream, _) = listener.accept().await.unwrap();
                // The launcher first makes a plain TCP readiness probe.
                if let Ok(ws) = tokio_tungstenite::accept_async(stream).await { break ws; }
            };
            let hello = recv(&mut ws).await;
            assert_eq!(hello["type"], "hello");
            assert_eq!(hello["token"], TOKEN);
            assert_eq!(hello["mode"], "standard");
            assert_eq!(hello["cwd"], cwd.to_string_lossy().as_ref());
            assert!(hello.get("resumeSessionId").is_none());
            let version = if admission.is_some() { WIRE_PROTOCOL_VERSION } else { WIRE_PROTOCOL_VERSION - 1 };
            send(&mut ws, json!({"type":"welcome","protocolVersion":version,
                "sessionId":"one-dsh-session","status":"idle","cwd":hello["cwd"],"inputAdmission":admission.unwrap_or_default(),"inputSettlement":false})).await;
            let Some(admission) = admission else {
                assert!(!matches!(ws.next().await, Some(Ok(Message::Text(frame))) if !frame.is_empty()));
                return;
            };
            for frame in [
                json!({"type":"snapshot","events":[]}),
                json!({"type":"commands","commands":[]}),
                json!({"type":"skills","skills":[]}),
                json!({"type":"presets","presets":[]}),
                json!({"type":"asap-queue","sessionId":"one-dsh-session","prompts":[]}),
                json!({"type":"model","providers":[],"current":{"provider":"fixture","model":"small"}}),
            ] { send(&mut ws, frame).await; }
            let input = recv(&mut ws).await;
            assert_eq!(input, json!({"type":"shared-input", "sessionId":"one-dsh-session", "requestId":1, "text":INPUT}));
            if admission {
                evidence(&mut ws, "input-admitted", "one-dsh-session", 1, "native-1").await;
            }
            let title=recv(&mut ws).await;
            assert_eq!(title["type"],"generate-text");
            assert_eq!(title["text"],INPUT);
            send(&mut ws,json!({"type":"generated-text","id":title["id"],"text":"Shared conversation"})).await;
            send(&mut ws, json!({"type":"status","status":"running"})).await;
            event(&mut ws, 1, "turn/start", json!({})).await;
            event(&mut ws, 2, "user/message", json!({"source":{"kind":"user"}, "content":[{"type":"text", "text": INPUT}]})).await;
            event(&mut ws, 3, "assistant/chunk", json!({"turn":1,"step":1,"chunk":{"type":"text-delta","text":START}})).await;
            more_rx.await.unwrap();
            if admission {
                event(&mut ws, 4, "tool/call", json!({"callId":"task1","name":"bash","arguments":"{\"command\":\"echo approved\"}"})).await;
                send(&mut ws, json!({"type":"approval","id":"unowned","callId":"stale","toolName":"bash","reason":"Missing call"})).await;
                assert_eq!(recv(&mut ws).await, json!({"type":"approval-answer","id":"unowned","allow":false}));
                for id in ["approval-1", "approval-2"] {
                    send(&mut ws, json!({"type":"approval","id":id,"callId":"task1","toolName":"bash","reason":"One-time test"})).await;
                }
                send(&mut ws,json!({"type":"approval-withdrawn","id":"approval-1"})).await;
                assert_eq!(recv(&mut ws).await, json!({"type":"approval-answer","id":"approval-2","allow":false}));
                event(&mut ws, 5, "tool/call", json!({"callId":"root","name":"run_code","arguments":"{}"})).await;
                event(&mut ws, 6, "tool/code-dispatch-start", json!({"rootCallId":"root","parentCallId":"root","subCallId":"root:code:1","name":"bash","arguments":{"command":"echo approved nested"}})).await;
                send(&mut ws,json!({"type":"approval","id":"approval-3","callId":"root:code:1","toolName":"bash","reason":"Nested tool"})).await;
                assert_eq!(recv(&mut ws).await, json!({"type":"approval-answer","id":"approval-3","allow":true}));
                event(&mut ws, 7, "tool/code-dispatch", json!({"rootCallId":"root","parentCallId":"root","subCallId":"root:code:1","name":"bash","content":[]})).await;
                send(&mut ws, json!({"type":"approval","id":"expired","callId":"root:code:1","toolName":"bash","reason":"Already finished"})).await;
                assert_eq!(recv(&mut ws).await, json!({"type":"approval-answer","id":"expired","allow":false}));
            }
            event(&mut ws, 8, "assistant/chunk", json!({"turn":1,"step":1,"chunk":{"type":"text-delta","text":CHUNK}})).await;
            finish_rx.await.unwrap();
            event(&mut ws, 9, "assistant/message", json!({"turn":1,"step":1,"message":{"content":[{"type":"text","text":ANSWER}]}})).await;
            event(&mut ws, 10, "turn/end", json!({"reason":{"kind":"completed"}})).await;
            if admission {
                event(&mut ws, 11, "tool/call", json!({"callId":"late","name":"bash","arguments":"{}"})).await;
                send(&mut ws, json!({"type":"approval","id":"post-turn","callId":"late","toolName":"bash","reason":"Not an active turn"})).await;
                assert_eq!(recv(&mut ws).await, json!({"type":"approval-answer","id":"post-turn","allow":false}));
            }
            // The unadvertised settlement claim must not release either lane.
            evidence(&mut ws, "input-settled", "one-dsh-session", 1, "native-1").await;
            send(&mut ws, json!({"type":"status","status":"idle"})).await;
            tokio::select! {
                biased;
                message = ws.next() => panic!("Unexpected native message or disconnect: {message:?}"),
                connection = listener.accept() => panic!("Unexpected second DSH connection: {connection:?}"),
                _ = check_rx => (),
            }
        });

        let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
        let config = temp.path().join("config");
        fs::create_dir(&config).unwrap();
        fs::write(config.join("config.toml"), "permissions.auto_approve = false").unwrap();
        let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
            .arg("--state-dir").arg(endpoint.state_dir()).env("DSH_HOME", &home)
            .env("EAGENT_CONFIG_DIR", &config)
            .kill_on_drop(true).spawn().unwrap();
        let mut a = loop {
            assert!(server.try_wait().unwrap().is_none());
            if let Ok(client) = endpoint.connect().await { break client; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        a.send(&ClientMessage::Attach { target: AttachTarget::NewDsh {
            cwd: Some(temp.path().to_owned()), url, mode: "standard".into(),
        }}).await.unwrap();
        let ServerMessage::Attached { conversation, control, backend: BackendId::Dsh, binding: None, .. } = next(&mut a).await else { panic!("expected a detached DSH conversation") };
        assert!(control.controller);
        assert!(matches!(next(&mut a).await, ServerMessage::History { entries, .. } if entries.is_empty()));
        prompt(&mut a, control.generation, 1, None, INPUT).await;
        let result = reply(&mut a, 1).await;
        let Some(admission) = admission else {
            assert!(result.unwrap().contains("Incompatible shared DSH bridge"));
            peer.await.unwrap();
            server.kill().await.unwrap();
            return;
        };
        if admission {
            assert!(result.is_none(), "native admission should clear the frontend draft: {result:?}");
        } else {
            assert!(result.unwrap().contains("cannot be confirmed"));
        }
        chunk(&mut a, START).await;

        let mut b = join(&endpoint, &conversation).await;
        let ServerMessage::Attached { title, control, binding: Some(binding), mode: AttachMode::Snapshot { state_events, .. }, .. } = next(&mut b).await else { panic!("no shared DSH binding") };
        assert_eq!(title,"Shared conversation");
        assert!(!control.controller);
        assert!(matches!(next(&mut b).await, ServerMessage::History { entries, .. } if entries.iter().any(|entry| matches!(&entry.fact, HistoryFact::User(text) if text == INPUT))));
        let mut mid_turn = false;
        for _ in 0..state_events {
            mid_turn |= matches!(next(&mut b).await, ServerMessage::SnapshotEvent { event: AgentEvent::Timeline(TimelineEvent::Append(record)) } if matches!(&record.fact, TimelineFact::AssistantChunk { text, .. } if text == START));
        }
        assert!(mid_turn);
        more_tx.send(()).unwrap();
        if admission {
            use e_runtime::{ApprovalDecision, agent::InteractionEvent};
            let mut withdrawn = false;
            for (id, expected, decision) in [(2, "approval-2", ApprovalDecision::Deny), (3, "approval-3", ApprovalDecision::Approve)] {
                let key = loop {
                    if let ServerMessage::Update { update: Update::Agent(AgentEvent::Interaction(event)), .. } = next(&mut a).await {
                        match event {
                            InteractionEvent::ApprovalWithdrawn { key } if key.request_id == "approval-1" => withdrawn = true,
                            InteractionEvent::Approval { review: Some(review), .. } if review.key.request_id != "approval-1" => {
                                assert!(withdrawn);
                                assert_eq!(review.key.request_id, expected);
                                let command = if id == 3 { "echo approved nested" } else { "echo approved" };
                                assert!(review.fields.iter().any(|f| f.value.contains(command)));
                                break review.key;
                            }
                            _ => {}
                        }
                    }
                };
                a.send(&ClientMessage::Act { generation: control.generation, id, binding: Some(binding), action: Action::DecideApproval { key, decision } }).await.unwrap();
                assert_eq!(reply(&mut a, id).await, None);
            }
        }
        assert_eq!(chunk(&mut a, CHUNK).await, chunk(&mut b, CHUNK).await);
        a.send(&ClientMessage::Detach).await.unwrap();
        b.send(&ClientMessage::Detach).await.unwrap();
        let mut presence = endpoint.connect().await.unwrap();
        presence.send(&ClientMessage::WatchPresence { conversations: vec![conversation.clone()] }).await.unwrap();
        loop {
            let message: PresenceSnapshot = presence.recv().await.unwrap().unwrap();
            if message.rows == [(conversation.clone(), FrontendPresence::Unattached)] { break; }
        }
        finish_tx.send(()).unwrap();

        let mut c = join(&endpoint, &conversation).await;
        let ServerMessage::Attached { control, binding: Some(current), mode: AttachMode::Snapshot { state_events, .. }, .. } = next(&mut c).await else { panic!("last detach lost DSH binding") };
        assert_eq!(current, binding);
        assert!(control.controller);
        let ServerMessage::History { entries, .. } = next(&mut c).await else { panic!("missing durable history") };
        let mut answer_seen = entries.iter().any(|entry| matches!(&entry.fact, HistoryFact::Assistant(text) if text == ANSWER));
        let mut idle = false;
        let mut uncertain = false;
        for _ in 0..state_events {
            match next(&mut c).await {
                ServerMessage::SnapshotEvent { event: AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)) } => idle = true,
                ServerMessage::SnapshotEvent { event: AgentEvent::Session(SessionEvent::ExtensionStatus { text: Some(text), .. }) } => uncertain |= text.contains("cannot be confirmed"),
                _ => (),
            }
        }
        assert!(uncertain);
        while !idle {
            match next(&mut c).await {
                ServerMessage::Update { update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))), .. } => {
                    answer_seen |= matches!(record.fact, TimelineFact::AssistantMessage { text, .. } if text == ANSWER);
                }
                ServerMessage::Update { update: Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))), .. } => idle = true,
                _ => (),
            }
        }
        assert!(answer_seen);
        prompt(&mut c, control.generation, 2, Some(binding), "do not dispatch a second prompt").await;
        assert!(reply(&mut c, 2).await.unwrap().contains(if admission { "no further prompts" } else { "Only one prompt" }));
        check_tx.send(()).unwrap();
        peer.await.unwrap();
        server.kill().await.unwrap();

        let store = Store::open(Some(endpoint.state_dir().to_owned())).await.unwrap();
        let lease = store.acquire(ConversationId::parse(&conversation).unwrap()).await.unwrap();
        let records = lease.records(lease.watermark().await.unwrap(), Default::default()).await.unwrap().records;
        assert_eq!(records.iter().filter(|(_, record)| matches!(&record.content, RecordContent::Assistant { text } if text == ANSWER)).count(), 1);
        assert!(records.iter().all(|(_, record)| !matches!(record.content, RecordContent::RunOutcome { .. })));
        let unsettled = lease.unsettled(None).await.unwrap();
        let state = if admission { DeliveryState::Accepted } else { DeliveryState::Uncertain };
        assert!(matches!(unsettled.as_slice(), [delivery] if delivery.state == state && matches!(delivery.kind, DeliveryKind::Input { .. })));
        assert!(lease.bindings().await.unwrap().iter().all(|binding| binding.native.is_none()));
    }).await.expect("timed out testing shared DSH");
}

// This is a consumer wire test. No available DSH host produces input-settled.
#[tokio::test]
async fn shared_dsh_scopes_evidence_and_dispatches_two_distinct_operations() {
    timeout(Duration::from_secs(30), async {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("dsh-home");
        fixture_home(&home);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/dsh-tui", listener.local_addr().unwrap());
        let (settle_tx, settle_rx) = oneshot::channel();
        let peer = tokio::spawn(async move {
            let mut ws = loop {
                let (stream, _) = listener.accept().await.unwrap();
                if let Ok(ws) = tokio_tungstenite::accept_async(stream).await { break ws; }
            };
            let hello = recv(&mut ws).await;
            assert_eq!(hello["protocolVersion"], WIRE_PROTOCOL_VERSION);
            let session = "correlated-session";
            for frame in [
                json!({"type":"welcome","protocolVersion":WIRE_PROTOCOL_VERSION,"sessionId":session,"status":"idle","cwd":hello["cwd"],"inputAdmission":true,"inputSettlement":true}),
                json!({"type":"snapshot","events":[]}),
                json!({"type":"commands","commands":[]}),
                json!({"type":"model","providers":[]}),
            ] { send(&mut ws, frame).await; }
            assert_eq!(recv(&mut ws).await, json!({"type":"shared-input","sessionId":session,"requestId":1,"text":INPUT}));
            evidence(&mut ws, "input-settled", session, 1, "premature").await;
            evidence(&mut ws, "input-admitted", "other-session", 1, "wrong-session").await;
            evidence(&mut ws, "input-admitted", session, 1, "native-one").await;
            evidence(&mut ws, "input-admitted", session, 1, "duplicate").await;
            evidence(&mut ws, "input-settled", session, 1, "duplicate").await;
            evidence(&mut ws, "input-settled", "other-session", 1, "native-one").await;
            send(&mut ws, json!({"type":"status","status":"idle"})).await;
            tokio::select! {
                biased;
                message = ws.next() => panic!("dispatched before valid settlement: {message:?}"),
                _ = settle_rx => (),
            }
            evidence(&mut ws, "input-settled", session, 1, "native-one").await;
            let mut branch = loop {
                let (stream, _) = listener.accept().await.unwrap();
                if let Ok(ws) = tokio_tungstenite::accept_async(stream).await { break ws; }
            };
            let hello = recv(&mut branch).await;
            let target = "branch-session";
            for frame in [
                json!({"type":"welcome","protocolVersion":WIRE_PROTOCOL_VERSION,"sessionId":target,"status":"idle","cwd":hello["cwd"],"inputAdmission":true,"inputSettlement":true}),
                json!({"type":"snapshot","events":[]}),
                json!({"type":"commands","commands":[]}),
                json!({"type":"model","providers":[]}),
            ] { send(&mut branch, frame).await; }
            assert_eq!(recv(&mut branch).await, json!({"type":"shared-input","sessionId":target,"requestId":1,"text":"branch input"}));
            evidence(&mut branch, "input-admitted", target, 1, "branch-one").await;
            evidence(&mut branch, "input-settled", target, 1, "branch-one").await;
            let second = recv(&mut ws).await;
            assert_eq!(second, json!({"type":"shared-input","sessionId":session,"requestId":2,"text":"follow-up"}));
            evidence(&mut ws, "input-settled", session, 1, "native-one").await;
            evidence(&mut ws, "input-admitted", session, 2, "native-two").await;
            ws.close(None).await.unwrap();
            // A native disconnect must not cause the server to redial and replay.
            assert!(timeout(Duration::from_millis(300), listener.accept()).await.is_err());
        });
        let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
        let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
            .arg("--state-dir").arg(endpoint.state_dir()).env("DSH_HOME", &home)
            .kill_on_drop(true).spawn().unwrap();
        let mut client = loop {
            assert!(server.try_wait().unwrap().is_none());
            if let Ok(client) = endpoint.connect().await { break client; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        client.send(&ClientMessage::Attach { target: AttachTarget::NewDsh {
            cwd: Some(temp.path().to_owned()), url, mode: "standard".into(),
        }}).await.unwrap();
        let ServerMessage::Attached { conversation, control, .. } = next(&mut client).await else { panic!("missing attachment") };
        prompt(&mut client, control.generation, 1, None, INPUT).await;
        let binding = loop {
            if let ServerMessage::Update { update: Update::Binding(Some(binding)), .. } = next(&mut client).await { break binding; }
        };
        assert!(reply(&mut client, 1).await.is_none());
        loop {
            if let ServerMessage::Update { update: Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))), .. } = next(&mut client).await { break; }
        }
        prompt(&mut client, control.generation, 2, Some(binding), "too early").await;
        assert!(reply(&mut client, 2).await.unwrap().contains("settlement"));
        settle_tx.send(()).unwrap();
        loop {
            if let ServerMessage::Update { update: Update::Agent(AgentEvent::Session(SessionEvent::ExtensionStatus { key, text: None })), .. } = next(&mut client).await {
                if key == "dsh-shared-delivery" { break; }
            }
        }
        client.send(&ClientMessage::Act {
            generation: control.generation, id: 3, binding: Some(binding),
            action: Action::Branch { point: e_runtime::shared_session::BranchPoint::SettledHead },
        }).await.unwrap();
        let branch_id = loop {
            match next(&mut client).await {
                ServerMessage::Branched { id: 3, conversation, continuation: e_runtime::shared_session::BranchContinuation::FreshWithoutHistory, .. } => break conversation,
                ServerMessage::Reply { id: 3, error } => panic!("branch failed: {error:?}"),
                _ => {},
            }
        };
        assert_ne!(branch_id, conversation);
        let mut branch = join(&endpoint, &branch_id).await;
        let ServerMessage::Attached { control: target, binding: None, .. } = next(&mut branch).await else { panic!("branch must start detached") };
        assert!(matches!(next(&mut branch).await, ServerMessage::History { entries, .. }
            if entries.iter().any(|entry| matches!(&entry.fact, HistoryFact::User(text) if text == INPUT))));
        prompt(&mut branch, target.generation, 1, None, "branch input").await;
        assert!(reply(&mut branch, 1).await.is_none());
        prompt(&mut client, control.generation, 4, Some(binding), "follow-up").await;
        assert!(reply(&mut client, 4).await.is_none());
        loop {
            if let Some(ServerMessage::Update { update: Update::Binding(None), .. }) = client.recv().await.unwrap() { break; }
        }
        prompt(&mut client, control.generation, 5, None, "do not redial").await;
        assert!(reply(&mut client, 5).await.unwrap().contains("read-only"));
        peer.await.unwrap();
        server.kill().await.unwrap();
        let store = Store::open(Some(endpoint.state_dir().to_owned())).await.unwrap();
        let lease = store.acquire(ConversationId::parse(&conversation).unwrap()).await.unwrap();
        assert!(matches!(lease.unsettled(None).await.unwrap().as_slice(), [delivery] if delivery.state == DeliveryState::Accepted));
        let records = lease.records(lease.watermark().await.unwrap(), Default::default()).await.unwrap().records;
        let prompts: Vec<_> = records.iter().filter_map(|(_, record)| match &record.content {
            RecordContent::User { text } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert_eq!(prompts, [INPUT, "follow-up"]);
    }).await.expect("timed out testing correlated DSH wire evidence");
}
