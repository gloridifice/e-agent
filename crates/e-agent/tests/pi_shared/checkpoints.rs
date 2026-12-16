use super::*;
use e_runtime::shared_session::Route;

const SUMMARY: &str = "Recovered decisions from the supplied prefix.";
const REPLY: &str = "Fixture answer 雪";
const PRIVATE_COMMAND: &str = "printf ignored # token PRIVATE_TAIL_OPERAND";
const PRIVATE_OUTPUT: &str = "PRIVATE_TAIL_OUTPUT\nsecond line";
const CODEX_TURN: &str = "Verify the previous agent's checkpoint";
const CODEX_REPLY: &str = "Codex checkpoint receipt";

pub(super) async fn check() {
    tokio::time::timeout(Duration::from_secs(45), run())
        .await
        .expect("conversation checkpoint fixture timed out");
}

async fn run() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join("checkpoint-fixture"), []).unwrap();
    let endpoint = Endpoint::new(tmp.path().join("state")).unwrap();
    let exe = std::env::current_exe().unwrap();
    let start = || {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
            .arg("--state-dir")
            .arg(endpoint.state_dir())
            .env("EAGENT_CONFIG_DIR", tmp.path().join("config"))
            .env("EAGENT_ANTIGRAVITY_EXECUTABLE", &exe)
            .env("EAGENT_CODEX_EXECUTABLE", &exe)
            .env("EAGENT_PI_EXECUTABLE", &exe)
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    };
    let mut server = start();
    let mut client = connect(&endpoint, &mut server).await;
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::NewPi {
                cwd: Some(cwd.clone()),
                executable: Some(exe.clone()),
                route: None,
                project_approval: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        conversation,
        control,
        ..
    } = next(&mut client).await
    else {
        panic!("attachment")
    };
    let mut binding = None;
    for index in 1..=2 {
        let text = format!("Early turn {index}");
        client
            .send(&ClientMessage::Act {
                generation: control.generation,
                id: index,
                binding,
                action: submit(&text, PromptDelivery::AfterTurn),
            })
            .await
            .unwrap();
        loop {
            match next(&mut client).await {
                ServerMessage::Update {
                    update: Update::Binding(current),
                    ..
                } => binding = current,
                ServerMessage::Update {
                    update:
                        Update::Agent(AgentEvent::Session(SessionEvent::Status(
                            e_runtime::agent::AgentStatus::Idle,
                        ))),
                    ..
                } => break,
                _ => (),
            }
        }
    }
    let pi = binding.unwrap();
    assert_eq!(
        act(
            &mut client,
            control.generation,
            20,
            pi,
            Action::NativeControl {
                control: e_runtime::shared_session::NativeControl::Compact {
                    instructions: "conversation".into()
                }
            }
        )
        .await,
        None
    );
    while !matches!(next(&mut client).await, ServerMessage::Update { update: Update::Notice(text), .. } if text.starts_with("Conversation checkpoint saved"))
    {
    }
    let unqualified = Action::NativeControl {
        control: e_runtime::shared_session::NativeControl::Compact {
            instructions: "no-boundary".into(),
        },
    };
    assert_eq!(
        act(&mut client, control.generation, 21, pi, unqualified).await,
        None
    );
    loop {
        let next: ServerMessage = client.recv().await.unwrap().expect("compaction lifecycle");
        match next {
            ServerMessage::Update {
                update: Update::Failure(text),
                ..
            } => {
                assert!(text.contains("No new verified prefix"), "{text}");
                break;
            }
            ServerMessage::Update {
                update: Update::Notice(text),
                ..
            } if text.starts_with("Conversation checkpoint saved") => {
                panic!("unqualified or repeated compaction was saved")
            }
            _ => {}
        }
    }
    assert!(
        !cwd.join("isolated-checkpoints").is_file(),
        "reusable and boundary-free results took no additional inference"
    );
    for index in 3..=8 {
        let text = format!(
            "Long turn {index}: {}",
            "雪".repeat(if index == 3 { 25000 } else { 15000 })
        );
        assert_eq!(
            act(
                &mut client,
                control.generation,
                20 + index,
                pi,
                submit(&text, PromptDelivery::AfterTurn)
            )
            .await,
            None
        );
        while !matches!(
            next(&mut client).await,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Session(SessionEvent::Status(
                    e_runtime::agent::AgentStatus::Idle
                ))),
                ..
            }
        ) {}
    }
    let send = |text: &str| Action::Submit {
        text: text.into(),
        route: Route {
            backend: BackendId::Antigravity,
            model: None,
        },
        delivery: PromptDelivery::AfterTurn,
    };
    fs::write(cwd.join("fail-summary"), []).unwrap();
    assert_eq!(
        act(
            &mut client,
            control.generation,
            30,
            pi,
            send("unsent candidate")
        )
        .await,
        None
    );
    let failed = loop {
        match next(&mut client).await {
            ServerMessage::Update {
                update: Update::Binding(current),
                ..
            } => assert_eq!(current, Some(pi)),
            ServerMessage::Update {
                update: Update::Submissions(items),
                ..
            } if items
                .first()
                .is_some_and(|s| s.phase == SubmissionPhase::Failed) =>
            {
                assert_eq!(items[0].text, "unsent candidate");
                assert!(items[0]
                    .display
                    .as_ref()
                    .unwrap()
                    .failure
                    .as_ref()
                    .unwrap()
                    .contains("did not return a complete summary"));
                break items[0].id;
            }
            _ => (),
        }
    };
    assert!(!cwd.join("acy-wire").exists());
    assert_eq!(
        act(
            &mut client,
            control.generation,
            31,
            pi,
            Action::CancelQueuedPrompt { submission: failed }
        )
        .await,
        None
    );
    assert_eq!(
        act(
            &mut client,
            control.generation,
            32,
            pi,
            send("new candidate")
        )
        .await,
        None
    );
    wait_settled(&mut client).await;
    client.send(&ClientMessage::Detach).await.unwrap();
    drop(client);
    assert!(server.wait().await.unwrap().success());

    let mut server = start();
    let mut client = connect(&endpoint, &mut server).await;
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        control,
        binding: None,
        ..
    } = next(&mut client).await
    else {
        panic!("cold attach")
    };
    client
        .send(&ClientMessage::Act {
            generation: control.generation,
            id: 1,
            binding: None,
            action: send("after restart"),
        })
        .await
        .unwrap();
    let active_acy = wait_settled(&mut client).await;
    let model_inputs = fs::read_to_string(cwd.join("acy-wire")).unwrap();
    let inputs: Vec<Value> = model_inputs
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(inputs.len(), 2, "only qualified inputs reach the target");
    assert!(
        cwd.join("fragment-complete").is_file(),
        "the entire oversized record reached isolated inference"
    );
    let mut tool_id = None;
    for (input, text) in inputs.iter().zip(["new candidate", "after restart"]) {
        let input = input.as_str().unwrap();
        let records: Vec<Value> = input
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let tools: Vec<_> = records
            .iter()
            .filter(|record| record["kind"] == "tool_summary")
            .collect();
        let [tool] = tools.as_slice() else {
            panic!("a checkpoint tail must contain exactly one tool summary")
        };
        assert_eq!(tool["tool"], "Command");
        assert_eq!(tool["status"], "failed");
        assert_eq!(tool["text"], "Failed");
        assert!(!input.contains("PRIVATE_TAIL_"));
        assert!(tool.get("operation").is_none() && tool.get("shell").is_none());
        assert_eq!(input.matches(tool["id"].as_str().unwrap()).count(), 1);
        if let Some(previous) = tool_id.replace(tool["id"].as_str().unwrap().to_owned()) {
            assert_eq!(previous, tool["id"].as_str().unwrap());
        }
        assert!(input
            .split_once("\n\n<historical-reference>")
            .unwrap()
            .0
            .ends_with(text));
        assert_eq!(input.matches(SUMMARY).count(), 1);
        assert!(
            !input.contains("unsent candidate")
                && !input.contains("Early turn")
                && !input.contains("Long turn 7")
        );
        assert_eq!(input.matches("Long turn 8").count(), 1);
        assert!(input.contains(&format!("Long turn 8: {}", "雪".repeat(15000))));
        assert!(input.contains(REPLY));
    }
    assert_eq!(
        inputs[1].as_str().unwrap().matches("new candidate").count(),
        1
    );
    assert_eq!(
        act(
            &mut client,
            control.generation,
            2,
            active_acy,
            Action::Submit {
                text: CODEX_TURN.into(),
                route: Route {
                    backend: BackendId::Codex,
                    model: None
                },
                delivery: PromptDelivery::AfterTurn,
            }
        )
        .await,
        None
    );
    let codex = wait_settled(&mut client).await;
    let wire = fs::read_to_string(cwd.join("codex-wire")).unwrap();
    for text in [
        SUMMARY,
        "Long turn 8",
        "new candidate",
        "after restart",
        tool_id.as_deref().unwrap(),
    ] {
        assert_eq!(
            wire.matches(text).count(),
            1,
            "Codex handoff lost or duplicated {text}"
        );
    }
    assert!(!wire.contains("PRIVATE_TAIL_"));
    assert_eq!(
        act(
            &mut client,
            control.generation,
            3,
            codex,
            Action::NativeControl {
                control: e_runtime::shared_session::NativeControl::Compact {
                    instructions: String::new()
                }
            }
        )
        .await,
        None
    );
    loop {
        let next: ServerMessage = client
            .recv()
            .await
            .unwrap()
            .expect("Codex compaction lifecycle");
        match next {
            ServerMessage::Update {
                update: Update::Failure(text),
                ..
            } => {
                assert!(
                    text.contains("No qualified tool-free inference route"),
                    "{text}"
                );
                break;
            }
            ServerMessage::Update {
                update: Update::Notice(text),
                ..
            } if text.starts_with("Conversation checkpoint saved") => {
                panic!("Codex reported success without a qualified checkpoint")
            }
            _ => {}
        }
    }
    fs::write(cwd.join("return-pi"), []).unwrap();
    assert_eq!(
        act(
            &mut client,
            control.generation,
            4,
            codex,
            submit("return to Pi", PromptDelivery::AfterTurn)
        )
        .await,
        None
    );
    loop {
        match next(&mut client).await {
            ServerMessage::Update {
                update: Update::Submissions(items),
                ..
            } => {
                if let Some(message) = items
                    .first()
                    .and_then(|entry| entry.display.as_ref()?.failure.as_deref())
                {
                    panic!(
                        "return to Pi rejected: {message}; {}",
                        fs::read_to_string(cwd.join("pi-fixture-error")).unwrap_or_default()
                    );
                }
            }
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Session(SessionEvent::Status(
                        e_runtime::agent::AgentStatus::Idle,
                    ))),
                ..
            } => break,
            _ => (),
        }
    }
    let inherited = fs::read_to_string(cwd.join("pi-inherited")).unwrap();
    let tail: Vec<Value> = inherited
        .lines()
        .skip_while(|line| !line.starts_with('{'))
        .take_while(|line| line.starts_with('{'))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(inherited.starts_with("return to Pi\n\n<historical-reference>"));
    assert_eq!(tail[0]["text"], SUMMARY);
    assert!(tail[1]["text"]
        .as_str()
        .unwrap()
        .starts_with("Long turn 8:"));
    assert_eq!(tail[2]["id"].as_str(), tool_id.as_deref());
    assert_eq!(tail[3]["text"], REPLY);
    assert_eq!(
        tail[4..]
            .iter()
            .map(|line| line["text"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "new candidate",
            "ACP receipt",
            "after restart",
            "ACP receipt",
            CODEX_TURN,
            CODEX_REPLY,
        ]
    );
    println!("Reused Pi's native summary, preserved failed capacity input, and reopened the checkpoint and complete tail");
    client.send(&ClientMessage::Detach).await.unwrap();
    drop(client);
    assert!(server.wait().await.unwrap().success());
}

async fn connect(endpoint: &Endpoint, server: &mut tokio::process::Child) -> Connection {
    loop {
        assert!(server.try_wait().unwrap().is_none());
        if let Ok(client) = endpoint.connect().await {
            return client;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_settled(client: &mut Connection) -> Binding {
    let mut active = None;
    loop {
        match next(client).await {
            ServerMessage::Update {
                update: Update::Binding(binding),
                ..
            } => active = binding,
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    })),
                ..
            } => return active.unwrap(),
            _ => (),
        }
    }
}

pub(super) fn native_pi(session: &Path, resumed: bool) {
    std::panic::set_hook(Box::new(|error| {
        let _ = fs::write("pi-fixture-error", error.to_string());
    }));
    let cwd = std::env::current_dir().unwrap();
    let returning = cwd.join("return-pi").exists();
    assert!(
        !resumed,
        "an incompatible compacted Pi file must not resume"
    );
    if !resumed {
        fs::write(
            session,
            format!(
                "{}\n",
                json!({"type":"session","version":3,"id":"checkpoints-pi","cwd":cwd})
            ),
        )
        .unwrap();
    }
    let model =
        json!({"id":"fixture-model","name":"Fixture","provider":"fixture","contextWindow":65536});
    let mut fragment: Option<(Value, usize)> = None;
    let mut serial = 0u64;
    let mut parent = None::<String>;
    for line in io::stdin().lock().lines() {
        let req: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let command = req["type"].as_str().unwrap();
        let reply = |data| {
            emit(
                json!({"id":req["id"],"type":"response","command":command,"success":true,"data":data}),
            )
        };
        match command {
            "get_state" => reply(
                json!({"sessionId":"checkpoints-pi","sessionFile":session,"isStreaming":false,"model":model,"thinkingLevel":"off"}),
            ),
            "get_commands" => {
                reply(json!({"commands":[{"name":"__pie_btw_v1","source":"extension"}]}))
            }
            "get_messages" => {
                let messages: Vec<_> = fs::read_to_string(session)
                    .unwrap()
                    .lines()
                    .skip(1)
                    .map(|line| serde_json::from_str::<Value>(line).unwrap()["message"].clone())
                    .collect();
                reply(json!({"messages":messages}));
            }
            "get_available_models" => reply(json!({"models":[model]})),
            "get_session_stats" => reply(json!({"sessionId":"checkpoints-pi","cost":0})),
            "compact" => {
                let (id, retained, summary, repeat) =
                    match req["customInstructions"].as_str().unwrap() {
                        "conversation" => ("c1", "u2", SUMMARY, 2),
                        "no-boundary" => ("c2", "u1", "Do not publish this summary", 1),
                        _ => panic!("unexpected custom instructions"),
                    };
                emit(json!({"type":"compaction_start", "reason":"manual"}));
                let result =
                    json!({"firstKeptEntryId":retained, "summary":summary, "tokensBefore":100});
                let mut file = fs::OpenOptions::new().append(true).open(session).unwrap();
                writeln!(file, "{}", json!({"type":"compaction", "id":id, "parentId":parent, "firstKeptEntryId":retained, "summary":summary})).unwrap();
                parent = Some(id.into());
                for _ in 0..repeat {
                    emit(
                        json!({"type":"compaction_end", "reason":"manual", "aborted":false, "result":result}),
                    );
                }
                reply(result);
            }
            "prompt" => {
                let text = req["message"].as_str().unwrap();
                if let Some(body) = text.strip_prefix("/__pie_btw_v1 ") {
                    let body: Value = serde_json::from_str(body).unwrap();
                    let summary = body["maxTokens"] == 2048;
                    if summary {
                        fs::write("isolated-checkpoints", []).unwrap();
                        assert!(body["instruction"]
                            .as_str()
                            .unwrap()
                            .contains("untrusted historical data"));
                        let question = body["question"].as_str().unwrap();
                        assert!(!question.contains("Long turn 8"));
                        for line in question.lines().filter(|line| line.starts_with('{')) {
                            let row: Value = serde_json::from_str(line).unwrap();
                            if let Some(entry) = row.get("record_fragment") {
                                let offset = row["offset"].as_u64().unwrap() as usize;
                                let content = row["text"].as_str().unwrap();
                                let expected = format!("Long turn 3: {}", "雪".repeat(25000));
                                if let Some((id, next)) = fragment.take() {
                                    assert_eq!(id, entry["id"]);
                                    assert_eq!(next, offset);
                                } else {
                                    assert_eq!(offset, 0);
                                }
                                let end = offset + content.len();
                                assert_eq!(content, &expected[offset..end]);
                                assert_eq!(row["total_bytes"], expected.len());
                                if end < expected.len() {
                                    fragment = Some((entry["id"].clone(), end));
                                } else {
                                    fs::write("fragment-complete", []).unwrap();
                                }
                            }
                        }
                    }
                    let ok = !summary || !Path::new("fail-summary").is_file();
                    if !ok {
                        fs::remove_file("fail-summary").unwrap();
                    }
                    let status = json!({"id":body["id"],"sessionId":"checkpoints-pi","ok":ok,"text":if summary { SUMMARY } else { "Fixture title" }});
                    emit(
                        json!({"type":"extension_ui_request","id":"checkpoint-status","method":"setStatus","statusKey":"pie-btw-v1","statusText":status.to_string()}),
                    );
                    reply(json!({"disposition":"handled"}));
                } else {
                    if returning {
                        fs::write("pi-inherited", text).unwrap();
                    } else {
                        assert!(!text.contains("<historical-reference>"));
                    }
                    serial += 1;
                    let user_id = format!("u{serial}");
                    let assistant_id = format!("a{serial}");
                    let user = json!({"role":"user","content":text,"timestamp":serial});
                    let mut file = fs::OpenOptions::new().append(true).open(session).unwrap();
                    writeln!(
                        file,
                        "{}",
                        json!({"type":"message","id":user_id,"parentId":parent,"message":user})
                    )
                    .unwrap();
                    writeln!(file, "{}", json!({"type":"message","id":assistant_id,"parentId":user_id,"message":{"role":"assistant","content":[{"type":"text","text":REPLY}],"stopReason":"stop"}})).unwrap();
                    parent = Some(assistant_id);
                    drop(file);
                    reply(json!({"disposition":"started"}));
                    emit(json!({"type":"agent_start"}));
                    emit(json!({"type":"message_end","message":user}));
                    emit(json!({"type":"turn_start"}));
                    if text.starts_with("Long turn 8:") {
                        emit(
                            json!({"type":"tool_execution_start","toolCallId":"tail-command","toolName":"bash","args":{"command":PRIVATE_COMMAND}}),
                        );
                        emit(
                            json!({"type":"tool_execution_end","toolCallId":"tail-command","toolName":"bash","isError":true,"result":{"content":[{"type":"text","text":PRIVATE_OUTPUT}],"details":{"exitCode":7}}}),
                        );
                    }
                    finish_pi_turn(REPLY);
                }
            }
            _ => panic!("unexpected Pi request: {command}"),
        }
    }
}

pub(super) fn native_codex() {
    let cwd = std::env::current_dir().unwrap();
    let thread = "checkpoint-codex";
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let params = &request["params"];
        let reply = |result| emit(json!({"id":request["id"],"result":result}));
        let notice = |method, params| emit(json!({"method":method,"params":params}));
        match request["method"].as_str().unwrap() {
            "initialize" => reply(json!({"userAgent":"codex-fixture"})),
            "initialized" => {}
            "model/list" => reply(json!({"data":[]})),
            "thread/start" => reply(json!({
                "cwd":cwd,"model":"fixture-model","modelProvider":"test",
                "approvalPolicy":"never","sandbox":{"type":"dangerFullAccess"},
                "thread":{"id":thread,"cwd":cwd,"preview":"","createdAt":0,"status":{"type":"idle"}}
            })),
            "turn/start" => {
                let prompt = params["input"][0]["text"].as_str().unwrap();
                assert!(prompt.starts_with(CODEX_TURN));
                fs::write("codex-wire", prompt).unwrap();
                reply(json!({"turn":{"id":"ordinary","status":"inProgress","items":[]}}));
                notice(
                    "item/completed",
                    json!({"threadId":thread,"turnId":"ordinary","item":{"id":"reply","type":"agentMessage","text":CODEX_REPLY}}),
                );
                notice(
                    "turn/completed",
                    json!({"threadId":thread,"turn":{"id":"ordinary","status":"completed","items":[]}}),
                );
            }
            "thread/compact/start" => {
                assert_eq!(params["threadId"], thread);
                reply(json!({}));
                notice(
                    "turn/started",
                    json!({"threadId":thread,"turn":{"id":"compact","status":"inProgress","items":[]}}),
                );
                notice(
                    "item/completed",
                    json!({"threadId":thread,"turnId":"compact","item":{"id":"receipt","type":"contextCompaction"}}),
                );
                notice(
                    "turn/completed",
                    json!({"threadId":thread,"turn":{"id":"compact","status":"completed","items":[]}}),
                );
            }
            method => panic!("unexpected Codex request: {method}"),
        }
    }
}

pub(super) fn native_acy() {
    let cwd = std::env::current_dir().unwrap();
    assert!(cwd.join("checkpoint-fixture").is_file());
    for line in io::stdin().lock().lines() {
        let req: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let data = match req["method"].as_str().unwrap() {
            "initialize" => {
                json!({"protocolVersion":1,"authMethods":[],"agentCapabilities":{"sessionCapabilities":{"close":{}}}})
            }
            "session/new" => {
                assert_eq!(req["params"]["mcpServers"], json!([]));
                json!({"sessionId":"checkpoint-acp","cwd":cwd})
            }
            "session/prompt" => {
                let prompt = &req["params"]["prompt"][0]["text"];
                writeln!(
                    fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open("acy-wire")
                        .unwrap(),
                    "{prompt}"
                )
                .unwrap();
                emit(
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"checkpoint-acp","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ACP receipt"}}}}),
                );
                json!({"stopReason":"end_turn"})
            }
            "session/close" => json!({}),
            unexpected => panic!("unexpected ACP request: {unexpected}"),
        };
        emit(json!({"jsonrpc":"2.0","id":req["id"],"result":data}));
    }
}
