use super::*;
use e_runtime::shared_session::{BtwState, Route};

const PRIVATE_THINKING: &str = "private";
#[path = "../claude_native/peer.rs"]
#[allow(dead_code)]
mod peer;

pub(super) fn claude(args: &[String]) {
    peer::run(args);
}

pub(super) async fn check() {
    for backend in [
        BackendId::Dsh,
        BackendId::Antigravity,
        BackendId::Cursor,
        BackendId::Claude,
        BackendId::Codex,
    ] {
        eprintln!("checking {backend:?}");
        tokio::time::timeout(Duration::from_secs(30), run(backend))
            .await
            .unwrap();
    }
}

async fn run(backend: BackendId) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(backend.name());
    fs::create_dir(&dir).unwrap();
    let endpoint = Endpoint::new(root.path().join("state")).unwrap();
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .env("EAGENT_CONFIG_DIR", root.path().join("config"))
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut client = loop {
        assert!(server.try_wait().unwrap().is_none());
        if let Ok(c) = endpoint.connect().await {
            break c;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let cwd = Some(dir.clone());
    let executable = Some(std::env::current_exe().unwrap());
    let target = match backend {
        BackendId::Codex => {
            fs::write(dir.join("checkpoint-fixture"), []).unwrap();
            AttachTarget::NewCodex {
                cwd,
                executable,
                route: None,
            }
        }
        BackendId::Claude => AttachTarget::NewClaude {
            cwd,
            executable,
            route: None,
        },
        BackendId::Cursor => AttachTarget::NewCursor {
            cwd,
            executable,
            route: None,
        },
        BackendId::Dsh => AttachTarget::NewDsh { cwd, executable },
        BackendId::Antigravity => AttachTarget::NewAntigravity {
            cwd,
            executable,
            route: None,
        },
        _ => unreachable!(),
    };
    client
        .send(&ClientMessage::Attach { target })
        .await
        .unwrap();
    let ServerMessage::Attached { control, .. } = next(&mut client).await else {
        panic!()
    };
    let generation = control.generation;
    let mut binding = None;
    let send = |text: &str| Action::Submit {
        text: text.into(),
        route: Route {
            backend,
            model: None,
        },
        delivery: PromptDelivery::AfterTurn,
    };
    client
        .send(&ClientMessage::Act {
            generation,
            id: 1,
            binding,
            action: send("first ordinary turn"),
        })
        .await
        .unwrap();
    settle(&mut client, &mut binding).await;
    let parent = binding.unwrap();
    let question = || Action::Btw {
        question: "private question".into(),
    };
    assert_eq!(
        act(&mut client, generation, 2, parent, question()).await,
        None
    );
    let expected = if backend == BackendId::Claude {
        "progress 1 and final"
    } else {
        "side answer"
    };
    assert_eq!(
        answer(&mut client).await,
        BtwState::Answered(expected.into())
    );
    if backend == BackendId::Cursor {
        fs::write(dir.join("deny"), []).unwrap();
        assert_eq!(
            act(&mut client, generation, 3, parent, question()).await,
            None
        );
        let failure = answer(&mut client).await;
        assert!(
            matches!(&failure,BtwState::Failed(s) if s.contains("trust")),
            "{failure:?}"
        );
        fs::remove_file(dir.join("deny")).unwrap();
    }
    server.kill().await.unwrap();
}

async fn settle(client: &mut Connection, binding: &mut Option<Binding>) {
    let mut ended = false;
    loop {
        match next(client).await {
            ServerMessage::Reply { error, .. } => assert_eq!(error, None),
            ServerMessage::Update {
                update: Update::Binding(b),
                ..
            } => *binding = b,
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    })),
                ..
            } => ended = true,
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Session(SessionEvent::Status(
                        e_runtime::agent::AgentStatus::Idle,
                    ))),
                ..
            } if ended => return,
            _ => (),
        }
    }
}

pub(super) async fn answer(client: &mut Connection) -> BtwState {
    loop {
        match next(client).await {
            ServerMessage::Update {
                update: Update::Btw { exchange, .. },
                ..
            } if exchange.state != BtwState::Pending => return exchange.state,
            ServerMessage::WorkspaceTrustRequired { .. } => panic!("side worker requested trust"),
            _ => (),
        }
    }
}

pub(super) fn acp() {
    let cwd = std::env::current_dir().unwrap();
    let cursor = cwd.ends_with(BackendId::Cursor.name());
    let dsh = cwd.ends_with(BackendId::Dsh.name());
    let session = format!("peer-{}", std::process::id());
    let mut managed = false;
    for line in io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let p = &msg["params"];
        let result = match msg["method"].as_str().unwrap() {
            "initialize" => {
                json!({"protocolVersion":1,"agentCapabilities":{"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{}}},"authMethods":if cursor {json!([{"id":"cursor_login","name":"Cursor Login"}])}else{json!([])}})
            }
            "session/new" => {
                if cwd.join("deny").exists() {
                    let path = p["cwd"].as_str().unwrap();
                    emit(
                        json!({"jsonrpc":"2.0","id":msg["id"],"error":{"code":-32600,"message":format!("Invalid request: Workspace Trust Required: {path} is not trusted."),"data":{"workspacePath":path}}}),
                    );
                    continue;
                }
                managed = p["mcpServers"] != json!([]);
                if cursor {
                    json!({"sessionId":session,"configOptions":[{"id":"fixture-option","name":"Model","category":"model","type":"select","currentValue":"fast","options":[{"value":"fast","name":"Fast"}]}]})
                } else {
                    json!({"sessionId":session,"cwd":cwd})
                }
            }
            "session/prompt" => {
                let text = p["prompt"][0]["text"].as_str().unwrap();
                let side = text.contains("private question");
                if side {
                    assert!(
                        !managed
                            && text.contains("Inspect only")
                            && text.contains("first ordinary turn")
                    );
                } else {
                    assert_eq!(managed, dsh);
                }
                let parts = if side {
                    vec!["side ", "answer"]
                } else {
                    vec!["ordinary answer"]
                };
                for part in parts {
                    emit(
                        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":part}}}}),
                    );
                }
                json!({"stopReason":"end_turn"})
            }
            "session/close" => json!({}),
            method => panic!("{method}"),
        };
        emit(json!({"jsonrpc":"2.0","id":msg["id"],"result":result}));
    }
}
