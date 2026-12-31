use super::*;
#[path = "parity/callbacks.rs"]
mod callbacks;
#[path = "parity/mcp.rs"]
mod mcp;
use e_runtime::shared_session::{BtwState, Route};

const PRIVATE_THINKING: &str = "private";
#[path = "../claude_native/peer.rs"]
#[allow(dead_code)]
mod peer;

pub(super) fn claude(args: &[String]) {
    peer::run_with_tools(args, mcp::exercise, None);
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
    let managed = matches!(
        backend,
        BackendId::Dsh | BackendId::Claude | BackendId::Cursor
    );
    if managed {
        fs::create_dir(dir.join("codex")).unwrap();
        fs::write(dir.join("codex/parity-codex"), []).unwrap();
        fs::create_dir(root.path().join("config")).unwrap();
        fs::write(
            root.path().join("config/config.toml"),
            r#"[[runtime_models]]
backend = "codex"
model_marks = [{ letter = "q", provider = "test", model = "fixture-model" }]
"#,
        )
        .unwrap();
    }
    let endpoint = Endpoint::new(root.path().join("state")).unwrap();
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .env("EAGENT_CONFIG_DIR", root.path().join("config"))
        .env("EAGENT_CODEX_EXECUTABLE", std::env::current_exe().unwrap())
        .env(
            "EAGENT_DSH_ACP_EXECUTABLE",
            std::env::current_exe().unwrap(),
        )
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
            fs::write(dir.join("parity-codex"), []).unwrap();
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
    let ServerMessage::Attached {
        control,
        conversation,
        ..
    } = next(&mut client).await
    else {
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
    let compact = |instructions: &str| Action::NativeControl {
        control: e_runtime::shared_session::NativeControl::Compact {
            instructions: instructions.into(),
        },
    };
    assert!(
        act(&mut client, generation, 4, parent, compact("not allowed"))
            .await
            .is_some()
    );
    if backend != BackendId::Codex {
        let early = act(&mut client, generation, 5, parent, compact(""))
            .await
            .unwrap();
        assert!(early.contains("older complete turn"), "{early}");
        assert_eq!(
            act(&mut client, generation, 6, parent, send("retained 雪")).await,
            None
        );
        settle(&mut client, &mut binding).await;
        assert_eq!(
            act(&mut client, generation, 7, parent, compact("")).await,
            None
        );
        assert!(act(&mut client, generation, 8, parent, compact(""))
            .await
            .unwrap()
            .contains("older complete turn"));
        assert_eq!(
            act(&mut client, generation, 9, parent, send("after compact")).await,
            None
        );
        settle(&mut client, &mut binding).await;
        assert_ne!(Some(parent), binding);
        if managed {
            settle(&mut client, &mut binding).await;
            settle(&mut client, &mut binding).await;
            assert!(dir.join("cancelled").is_file());
            assert_eq!(
                fs::read_to_string(dir.join("callback")).unwrap(),
                "received"
            );
        }
        let wire = fs::read_to_string(dir.join("prompts")).unwrap();
        let prompts: Vec<Value> = wire
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(prompts.len(), 4, "no hidden inference or replay");
        assert_eq!(prompts[0][0], prompts[2][0]);
        assert_ne!(prompts[0][0], prompts[3][0]);
        let last = prompts[3][1].as_str().unwrap();
        assert!(
            last.contains("after compact")
                && last.contains("retained 雪")
                && last.contains("history_omitted"),
            "{last}"
        );
        assert!(
            !last.contains("first ordinary turn")
                && !last.contains("private question")
                && !last.contains("side answer")
        );
    }
    if backend == BackendId::Cursor {
        for (id, scenario) in [(10, "wrong-model"), (11, "review")] {
            fs::write(dir.join(scenario), []).unwrap();
            assert_eq!(
                act(&mut client, generation, id, binding.unwrap(), question()).await,
                None
            );
            let outcome = answer(&mut client).await;
            assert!(matches!(&outcome, BtwState::Failed(_)), "{outcome:?}");
            if scenario == "wrong-model" {
                assert!(!dir.join("mismatch-sent").exists());
            } else {
                assert!(
                    matches!(&outcome,BtwState::Failed(reason) if reason.contains("permission")),
                    "{outcome:?}"
                );
            }
            fs::remove_file(dir.join(scenario)).unwrap();
        }
    }
    if matches!(backend, BackendId::Claude | BackendId::Cursor) {
        assert_eq!(
            act(
                &mut client,
                generation,
                12,
                binding.unwrap(),
                send("interrupt me")
            )
            .await,
            None
        );
        callbacks::check(
            &mut client,
            generation,
            binding.unwrap(),
            &dir,
            &endpoint,
            &conversation,
        )
        .await;
    }
    server.kill().await.unwrap();
    if backend != BackendId::Codex {
        let store = Store::open(Some(endpoint.state_dir().to_owned()))
            .await
            .unwrap();
        let chat = store
            .acquire(ConversationId::parse(&conversation).unwrap())
            .await
            .unwrap();
        let omitted = chat.omission().await.unwrap();
        assert!(omitted.sequence() > 0 && chat.context_checkpoint().await.unwrap().is_none());
        let history = chat
            .context_records(Default::default(), omitted)
            .await
            .unwrap();
        assert!(history.iter().any(|r| r.body == "first ordinary turn"));
        let tail = chat
            .context_records(omitted, chat.watermark().await.unwrap())
            .await
            .unwrap();
        assert!(tail.iter().any(|r| r.body == "retained 雪"));
        assert!(!tail.iter().any(|r| r.body.contains("private question")));
    }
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
    let dsh = std::env::args().nth(1).as_deref() == Some("--profile");
    let cursor = !dsh && cwd.ends_with(BackendId::Cursor.name());
    let replacement = dsh && !cwd.ends_with(BackendId::Dsh.name());
    let session = format!("peer-{}", std::process::id());
    let mut descriptor = Value::Null;
    let mut wire = io::stdin().lock().lines();
    while let Some(line) = wire.next() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let p = &msg["params"];
        let result = match msg["method"].as_str().unwrap() {
            "initialize" => {
                json!({"protocolVersion":1,"agentCapabilities":{"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{}}},"authMethods":if cursor {json!([{"id":"cursor_login","name":"Cursor Login"}])}else{json!([])}})
            }
            "cursor/list_available_models" if cursor => {
                emit(
                    json!({"jsonrpc":"2.0","id":msg["id"],"error":{"code":-32601,"message":"Method not found"}}),
                );
                continue;
            }
            "session/new" => {
                if cwd.join("deny").exists() {
                    let canonical = cwd.canonicalize().unwrap();
                    let path = canonical.to_str().unwrap();
                    #[cfg(windows)]
                    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
                    emit(
                        json!({"jsonrpc":"2.0","id":msg["id"],"error":{"code":-32600,"message":format!("Invalid request: Workspace Trust Required: {path} is not trusted."),"data":{"workspacePath":path}}}),
                    );
                    continue;
                }
                descriptor = p["mcpServers"][0].clone();
                if cursor {
                    if !descriptor.is_null() {
                        let rpc = mcp::http(&descriptor);
                        assert_eq!(
                            rpc(0, "initialize", json!({"protocolVersion":"2025-06-18"}))
                                ["serverInfo"]["name"],
                            "e-agent"
                        );
                        assert!(rpc(1, "tools/list", json!({}))["tools"].is_array());
                    }
                    let model = if cwd.join("wrong-model").exists() {
                        "other"
                    } else {
                        "fast"
                    };
                    json!({"sessionId":session,"configOptions":[{"id":"fixture-option","name":"Model","category":"model","type":"select","currentValue":model,"options":[{"value":model,"name":"Test model"}]}]})
                } else {
                    json!({"sessionId":session,"cwd":cwd})
                }
            }
            "session/prompt" => {
                let text = p["prompt"][0]["text"].as_str().unwrap();
                let managed = !descriptor.is_null();
                if cwd.join("wrong-model").exists() {
                    fs::write("mismatch-sent", []).unwrap();
                }
                if cwd.join("review").exists() {
                    assert!(!managed && text.contains("private question"));
                    emit(
                        json!({"jsonrpc":"2.0","id":"review","method":"session/request_permission","params":{"sessionId":session,"toolCall":{"toolCallId":"test","title":"`echo synthetic`","kind":"execute","status":"pending"},"options":[{"optionId":"once","kind":"allow_once","name":"Allow once"},{"optionId":"reject","kind":"reject_once","name":"Deny"}]}}),
                    );
                    continue;
                }
                let child = text.contains("child check");
                let callback = text.contains("<e_task_result>\n{");
                if child && !callback {
                    assert!(!managed);
                }
                if callback {
                    if replacement {
                        fs::OpenOptions::new()
                            .create_new(true)
                            .write(true)
                            .open("replacement-callback")
                            .unwrap()
                            .write_all(text.as_bytes())
                            .unwrap();
                    }
                    assert!(managed);
                    if text.contains("delegated answer") {
                        fs::write("callback", "received").unwrap();
                    } else {
                        assert!(text.to_ascii_lowercase().contains("cancelled"));
                        fs::write("cancelled", []).unwrap();
                    }
                }
                if !child && !callback {
                    writeln!(
                        fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open("prompts")
                            .unwrap(),
                        "{}",
                        json!([session, text])
                    )
                    .unwrap();
                    let side = text.contains("private question");
                    if side {
                        assert!(
                            !managed
                                && text.contains("Inspect only")
                                && text.contains("first ordinary turn")
                        );
                    } else {
                        assert_eq!(managed, dsh || cursor);
                    }
                }
                if !managed {
                    for label in ["Resume", "Retire"] {
                        if text.contains(&format!("child check {label}")) {
                            wait_for_file(label);
                        }
                    }
                }
                let parts = if child && !callback {
                    vec!["delegated answer"]
                } else if text.contains("private question") {
                    vec!["side ", "answer"]
                } else {
                    vec!["ordinary answer"]
                };
                for part in parts {
                    emit(
                        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":part}}}}),
                    );
                }
                let interrupt = cursor && text == "interrupt me";
                if managed && !replacement && text.contains("after compact") && !callback {
                    assert!(text.contains("e_history_search") && text.contains("e_spawn_session"));
                    mcp::exercise(text, &mcp::http(&descriptor));
                } else if interrupt {
                    mcp::exercise(text, &mcp::http(&descriptor));
                }
                if (child && text.contains("child check cancel")) || interrupt {
                    if child {
                        fs::write("child-started", []).unwrap();
                    }
                    let input = wire.next().unwrap().unwrap();
                    let cancel: Value = serde_json::from_str(&input).unwrap();
                    assert_eq!(cancel["method"], "session/cancel");
                    assert_eq!(cancel["params"]["sessionId"], session);
                    json!({"stopReason":"cancelled"})
                } else {
                    json!({"stopReason":"end_turn"})
                }
            }
            "session/close" => json!({}),
            method => panic!("{method}"),
        };
        emit(json!({"jsonrpc":"2.0","id":msg["id"],"result":result}));
    }
}
