use super::*;
use e_runtime::shared_session::{ContextRecovery, Route};

const SUMMARY: &str = "Recovered decisions from the supplied prefix.";
const REPLY: &str = "Fixture answer 雪";
const PRIVATE_COMMAND: &str = "printf ignored # token=PRIVATE_TAIL_OPERAND";
const PRIVATE_OUTPUT: &str = "PRIVATE_TAIL_OUTPUT\nsecond line";
const CODEX_TURN: &str = "Verify the previous agent's checkpoint";
const CODEX_REPLY: &str = "Codex checkpoint receipt";

pub(super) async fn check() {
    let tmp = tempfile::tempdir().unwrap();
    if tokio::time::timeout(Duration::from_secs(45), run(&tmp))
        .await
        .is_err()
    {
        let cwd = tmp.path().join("workspace");
        panic!(
            "checkpoint timeout; files: {:?}; Pi: {}",
            fs::read_dir(&cwd)
                .unwrap()
                .map(|file| file.unwrap().file_name())
                .collect::<Vec<_>>(),
            fs::read_to_string(cwd.join("pi-fixture-error")).unwrap_or_default()
        );
    }
}

pub(super) async fn compact_return() {
    tokio::time::timeout(Duration::from_secs(45), compact_and_return())
        .await
        .expect("Pi compact and return timed out");
}

async fn compact_and_return() {
    use e_runtime::shared_session::NativeControl;
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().join("cut-workspace");
    fs::create_dir(&cwd).unwrap();
    for marker in ["checkpoint-fixture", "compact-return-fixture"] {
        fs::write(cwd.join(marker), []).unwrap();
    }
    fs::create_dir(tmp.path().join("config")).unwrap();
    fs::write(
        tmp.path().join("config/config.toml"),
        "[context]\nfallback_turns = 2\n",
    )
    .unwrap();
    let endpoint = Endpoint::new(tmp.path().join("state")).unwrap();
    let mut target = AttachTarget::NewPi {
        cwd: Some(cwd.clone()),
        executable: None,
        route: None,
        project_approval: None,
    };
    let compact = || Action::NativeControl {
        control: NativeControl::Compact {
            instructions: String::new(),
        },
    };
    let first = format!("Discarded prefix {} OLD-END", "x".repeat(16384));
    for phase in 0..4 {
        let mut server = start_server(&endpoint, &tmp);
        let mut client = connect(&endpoint, &mut server).await;
        let launches = || fs::read_to_string(cwd.join("resume-wire")).unwrap_or_default();
        let before = launches();
        client
            .send(&ClientMessage::Attach { target })
            .await
            .unwrap();
        let ServerMessage::Attached {
            conversation,
            control,
            binding: None,
            ..
        } = next(&mut client).await
        else {
            panic!("opening saved history must not attach a native worker");
        };
        target = AttachTarget::Existing {
            conversation: conversation.clone(),
            cursor: None,
        };
        assert_eq!(launches(), before);
        let generation = control.generation;
        let mut binding = None;
        let prompts: &[(BackendId, &str)] = match phase {
            0 => &[(BackendId::Pi, &first), (BackendId::Pi, "Retained seed")],
            1 => &[
                (BackendId::Pi, "Cold after native compaction"),
                (BackendId::Antigravity, "First other exchange"),
                (BackendId::Pi, "Return with missing exchange"),
            ],
            2 => &[
                (BackendId::Pi, "Cold after return"),
                (BackendId::Antigravity, "Retained other exchange"),
            ],
            _ => &[(BackendId::Pi, "Cold return after local cut")],
        };
        for (n, (backend, text)) in prompts.iter().enumerate() {
            client
                .send(&ClientMessage::Act {
                    generation,
                    id: n as u64 + 1,
                    binding,
                    action: Action::Submit {
                        text: (*text).into(),
                        route: Route {
                            backend: *backend,
                            model: None,
                        },
                        delivery: PromptDelivery::AfterTurn,
                    },
                })
                .await
                .unwrap();
            loop {
                match next(&mut client).await {
                    ServerMessage::Reply { error, .. } => assert_eq!(error, None),
                    ServerMessage::Update {
                        update: Update::Binding(active),
                        ..
                    } => binding = active,
                    ServerMessage::Update {
                        update: Update::Submissions(items),
                        ..
                    } => {
                        if let Some(error) = items
                            .first()
                            .and_then(|item| item.display.as_ref()?.failure.as_ref())
                        {
                            panic!(
                                "{text}: {error}; {}",
                                fs::read_to_string(cwd.join("pi-fixture-error"))
                                    .unwrap_or_default()
                            );
                        }
                    }
                    ServerMessage::Update {
                        update:
                            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                                confirmed: true,
                                ..
                            })),
                        ..
                    } => break,
                    _ => (),
                }
            }
        }
        if matches!(phase, 0 | 2) {
            assert_eq!(
                act(&mut client, generation, 8, binding.unwrap(), compact()).await,
                None
            );
            controls::settled(&mut client).await;
        }
        server.kill().await.unwrap();
        if matches!(phase, 0 | 3) {
            let store = Store::open(Some(endpoint.state_dir().to_owned()))
                .await
                .unwrap();
            let chat = store
                .acquire(ConversationId::parse(&conversation).unwrap())
                .await
                .unwrap();
            let saved = chat
                .context_checkpoint()
                .await
                .unwrap()
                .expect("native checkpoint must be durable when control settles");
            assert_eq!(saved.summary, SUMMARY);
            if phase == 3 {
                let history = chat
                    .context_records(Default::default(), chat.watermark().await.unwrap())
                    .await
                    .unwrap();
                assert_eq!(
                    history
                        .iter()
                        .filter(|row| row.entry.kind == "user")
                        .map(|row| row.body.as_str())
                        .collect::<Vec<_>>(),
                    [
                        first.as_str(),
                        "Retained seed",
                        "Cold after native compaction",
                        "First other exchange",
                        "Return with missing exchange",
                        "Cold after return",
                        "Retained other exchange",
                        "Cold return after local cut",
                    ]
                );
            }
        }
    }

    let calls: Vec<Value> = fs::read_to_string(cwd.join("pi-model-inputs"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let [first_call, seed, cold, returned, cold_return, cut] = calls.as_slice() else {
        panic!("expected six ordinary Pi calls, with no verification inference");
    };
    assert_eq!(first_call[0], seed[0]);
    assert_eq!(seed[0], cold[0]);
    assert_ne!(cold[0], returned[0]);
    assert_eq!(returned[2], json!([]));
    assert_eq!(returned[0], cold_return[0]);
    assert_ne!(cold_return[0], cut[0]);
    assert!(Path::new(cold_return[0].as_str().unwrap()).is_file());
    assert_eq!(
        fs::read_to_string(cwd.join("resume-wire")).unwrap(),
        "fresh\nresume\nfresh\nresume\nfresh\n"
    );
    assert_eq!(cold[1], "Cold after native compaction");
    let resident = cold[2].to_string();
    for marker in [SUMMARY, "Retained seed", REPLY] {
        assert_eq!(
            resident.matches(marker).count(),
            1,
            "cold resident input: {marker}"
        );
    }
    assert!(!resident.contains("OLD-END"));
    let missing = returned[1].as_str().unwrap();
    assert_eq!(missing.matches("First other exchange").count(), 1);
    assert_eq!(missing.matches("ACP receipt").count(), 1);
    for marker in [
        "Retained seed",
        SUMMARY,
        "Cold after native compaction",
        "<historical-reference>",
    ] {
        assert_eq!(
            missing.matches(marker).count(),
            1,
            "fresh history: {marker}"
        );
    }
    assert!(!missing.contains("OLD-END"));
    assert_eq!(cold_return[1], "Cold after return");
    assert_eq!(
        cold_return[2]
            .to_string()
            .matches("First other exchange")
            .count(),
        1
    );
    let fresh = cut[1].as_str().unwrap();
    assert_eq!(cut[2], json!([]));
    assert_eq!(fresh.matches(SUMMARY).count(), 1);
    assert_eq!(fresh.matches("history_omitted").count(), 1);
    let retained: Vec<_> = fresh
        .lines()
        .filter(|line| line.starts_with('{'))
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["kind"] == "user")
        .map(|row| row["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(retained, ["Cold after return", "Retained other exchange"]);
    assert!(!fresh.contains("OLD-END"));
    let other_calls: Vec<String> = fs::read_to_string(cwd.join("acy-wire"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let [first_other, retained_other] = other_calls.as_slice() else {
        panic!("expected exactly two ordinary Antigravity inputs");
    };
    assert_eq!(
        first_other
            .matches("First other exchange\n\n<historical-reference>")
            .count(),
        1
    );
    assert_eq!(
        retained_other
            .matches("Retained other exchange\n\n<historical-reference>")
            .count(),
        1
    );
    println!("Pi manual compaction persisted before settlement; cold return honored the local cut");
}

pub(super) async fn resume() {
    tokio::time::timeout(Duration::from_secs(35), resume_old_history())
        .await
        .expect("Pi resume timed out");
}

async fn resume_old_history() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().join("old workspace");
    fs::create_dir(&cwd).unwrap();
    for marker in ["checkpoint-fixture", "resume-fixture"] {
        fs::write(cwd.join(marker), []).unwrap();
    }
    let endpoint = Endpoint::new(tmp.path().join("state")).unwrap();
    let mut target = AttachTarget::NewPi {
        cwd: Some(cwd.clone()),
        executable: None,
        route: None,
        project_approval: None,
    };
    for phase in 0..10 {
        let mut server = start_server(&endpoint, &tmp);
        let mut client = connect(&endpoint, &mut server).await;
        client
            .send(&ClientMessage::Attach { target })
            .await
            .unwrap();
        let ServerMessage::Attached {
            conversation,
            control,
            ..
        } = next(&mut client).await
        else {
            panic!()
        };
        target = AttachTarget::Existing {
            conversation,
            cursor: None,
        };
        if phase == 2 {
            fs::write(cwd.join("wrong-native-summary"), []).unwrap();
        } else if phase == 3 {
            fs::write(cwd.join("empty-native-history"), []).unwrap();
        } else if phase == 4 {
            fs::write(cwd.join("reject-startup"), []).unwrap();
        } else if phase == 6 {
            fs::write(cwd.join("wrong-native-reply"), []).unwrap();
        } else if phase == 7 {
            fs::write(cwd.join("untrusted-project"), []).unwrap();
        }
        let mut binding = None;
        let inputs = match phase {
            0 => (1..=3)
                .map(|n| format!("seed-{n}\n{}", "x".repeat(48 * 1024)))
                .collect(),
            1 => vec!["resume once".to_owned()],
            2 => vec!["after stale resume".to_owned()],
            3 => vec!["after empty resume".to_owned()],
            4 => vec!["never delivered".to_owned(), "manual recovery".to_owned()],
            5 => vec!["after corruption".to_owned()],
            6 => vec!["after substituted reply".to_owned()],
            7 => vec!["after trust change".to_owned()],
            8 => vec!["same trust again".to_owned()],
            _ => vec!["resume after steering".to_owned()],
        };
        for (n, text) in inputs.iter().enumerate() {
            client
                .send(&ClientMessage::Act {
                    generation: control.generation,
                    id: n as u64 + 1,
                    binding,
                    action: submit(text, PromptDelivery::AfterTurn),
                })
                .await
                .unwrap();
            loop {
                match client.recv::<ServerMessage>().await.unwrap().unwrap() {
                    ServerMessage::Update {
                        update: Update::Binding(b),
                        ..
                    } => binding = b,
                    ServerMessage::Update {
                        update: Update::ContextRecovery(notice),
                        ..
                    } => panic!("native resume or full history in phase {phase}: {notice:?}"),
                    ServerMessage::Update {
                        update: Update::SubmissionEcho { record, .. },
                        ..
                    } if phase == 8 => {
                        use e_runtime::reply_citations::{encode, Citation, Reference};
                        let TimelineFact::UserMessage { text: echo, .. } = record.fact else {
                            panic!()
                        };
                        let quote = Citation::snapshot(
                            "private-chat".into(),
                            "private-reply".into(),
                            REPLY,
                            0..7,
                            false,
                        )
                        .unwrap();
                        let steering =
                            encode("see [quote]", &[Reference { at: 4, quote }]).unwrap();
                        if echo == *text {
                            client
                                .send(&ClientMessage::Act {
                                    generation: control.generation,
                                    id: 2,
                                    binding,
                                    action: submit(&steering, PromptDelivery::Asap),
                                })
                                .await
                                .unwrap();
                        } else {
                            assert_eq!(echo, steering, "display must keep the authored citation");
                        }
                    }
                    ServerMessage::Update {
                        update: Update::Failure(error),
                        ..
                    } if text == "never delivered" => {
                        assert!(
                            error.contains("get_state") && !error.contains("private-error"),
                            "{error}"
                        );
                        break;
                    }
                    ServerMessage::Error { message: error }
                    | ServerMessage::Reply {
                        error: Some(error), ..
                    }
                    | ServerMessage::Update {
                        update: Update::Failure(error),
                        ..
                    } => panic!("phase {phase}: {error}"),
                    ServerMessage::Update {
                        update:
                            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                                confirmed: true,
                                ..
                            })),
                        ..
                    } => break,
                    _ => (),
                }
            }
        }
        server.kill().await.unwrap();
        if phase == 4 {
            fs::write(
                fs::read_to_string(cwd.join("native-path")).unwrap(),
                "corrupt\n",
            )
            .unwrap();
        }
    }
    let wire = fs::read_to_string(cwd.join("resume-wire")).unwrap();
    assert_eq!(
        wire.lines().collect::<Vec<_>>(),
        [
            "fresh",
            "seed-1",
            "seed-2",
            "seed-3",
            "resume",
            "resume once",
            "resume",
            "fresh",
            "after stale resume",
            "resume",
            "fresh",
            "after empty resume",
            "resume",
            "fresh",
            "manual recovery",
            "fresh",
            "after corruption",
            "resume",
            "fresh",
            "after substituted reply",
            "resume",
            "fresh",
            "after trust change",
            "resume",
            "same trust again",
            "steered with citation",
            "resume",
            "resume after steering"
        ]
    );
}

async fn run(tmp: &tempfile::TempDir) {
    let cwd = tmp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join("checkpoint-fixture"), []).unwrap();
    fs::create_dir(tmp.path().join("config")).unwrap();
    fs::write(
        tmp.path().join("config/config.toml"),
        "[context]\nfallback_turns = 4\n",
    )
    .unwrap();
    let endpoint = Endpoint::new(tmp.path().join("state")).unwrap();
    let exe = std::env::current_exe().unwrap();
    let start = || start_server(&endpoint, tmp);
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
            Action::Btw {
                question: "PRIVATE_TAIL_QUESTION".into(),
            },
        )
        .await,
        None
    );
    loop {
        if let ServerMessage::Update {
            update: Update::Btw { exchange, .. },
            ..
        } = next(&mut client).await
        {
            assert_eq!(
                exchange.state,
                e_runtime::shared_session::BtwState::Answered("PRIVATE_TAIL_ANSWER".into())
            );
            break;
        }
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
    controls::settled(&mut client).await;
    assert!(
        !cwd.join("isolated-checkpoints").is_file(),
        "reusable and boundary-free results took no additional inference"
    );
    for index in 3..=8 {
        let text = format!(
            "Long turn {index}: {}",
            "雪".repeat(if index == 8 { 43680 } else { 15000 })
        );
        client
            .send(&ClientMessage::Act {
                generation: control.generation,
                id: 20 + index,
                binding: Some(pi),
                action: submit(&text, PromptDelivery::AfterTurn),
            })
            .await
            .unwrap();
        loop {
            match next(&mut client).await {
                ServerMessage::Reply { error, .. } => assert_eq!(error, None),
                ServerMessage::Update {
                    update: Update::ContextRecovery(_) | Update::Notice(_),
                    ..
                } => panic!("unexpected notice while continuing in the same Pi session"),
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
    let send = |text: &str| Action::Submit {
        text: text.into(),
        route: Route {
            backend: BackendId::Antigravity,
            model: None,
        },
        delivery: PromptDelivery::AfterTurn,
    };
    let too_large = "x".repeat(131000);
    assert_eq!(
        act(&mut client, control.generation, 30, pi, send(&too_large)).await,
        None
    );
    let failed = loop {
        match next(&mut client).await {
            ServerMessage::Update {
                update: Update::Binding(current),
                ..
            } => assert_eq!(current, Some(pi)),
            ServerMessage::Update {
                update: Update::ContextRecovery(notice),
                ..
            } => panic!("rejected handoff reported recovery: {notice:?}"),
            ServerMessage::Update {
                update: Update::Submissions(items),
                ..
            } if items
                .first()
                .is_some_and(|s| s.phase == SubmissionPhase::Failed) =>
            {
                assert_eq!(items[0].text, too_large);
                assert!(items[0]
                    .display
                    .as_ref()
                    .unwrap()
                    .failure
                    .as_ref()
                    .unwrap()
                    .contains("transport capacity"));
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
    wait_settled(
        &mut client,
        ContextRecovery::Partial {
            turns: std::num::NonZeroU32::new(3),
        },
    )
    .await;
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
    let active_acy = wait_settled(
        &mut client,
        ContextRecovery::Partial {
            turns: std::num::NonZeroU32::new(4),
        },
    )
    .await;
    let model_inputs = fs::read_to_string(cwd.join("acy-wire")).unwrap();
    let inputs: Vec<Value> = model_inputs
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(inputs.len(), 2, "only qualified inputs reach the target");
    assert!(!cwd.join("isolated-checkpoints").exists());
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
        assert!(!input.contains(&too_large) && !input.contains("Early turn"));
        assert_eq!(records[1]["kind"], "history_omitted");
        assert!(records[1].get("search").is_none());
        assert!(input.contains("Long turn 7") && !input.contains("Long turn 5"));
        assert_eq!(input.matches("Long turn 8").count(), 1);
        assert!(input.contains(&format!("Long turn 8: {}", "雪".repeat(43680))));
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
    let codex = wait_settled(&mut client, ContextRecovery::Summary).await;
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
    controls::settled(&mut client).await;
    fs::write(cwd.join("return-pi"), []).unwrap();
    let mut recovery = None;
    let mut echoed = false;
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
                update: Update::SubmissionEcho { .. },
                ..
            } => echoed = true,
            ServerMessage::Update {
                update: Update::ContextRecovery(notice),
                ..
            } => {
                assert!(echoed && recovery.replace(notice).is_none());
            }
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
    assert_eq!(
        recovery,
        Some(ContextRecovery::Partial {
            turns: std::num::NonZeroU32::new(4)
        })
    );
    let inherited = fs::read_to_string(cwd.join("pi-inherited")).unwrap();
    let tail: Vec<Value> = inherited
        .lines()
        .skip_while(|line| !line.starts_with('{'))
        .take_while(|line| line.starts_with('{'))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(inherited.starts_with("return to Pi\n\n<historical-reference>"));
    assert_eq!(tail[0]["text"], SUMMARY);
    assert_eq!(tail[1]["kind"], "history_omitted");
    assert_eq!(tail[1]["search"]["tool"], "e_history_search");
    assert_eq!(tail[1]["after"], tail[0]["covered_through"]);
    assert!(!inherited.contains("Long turn 7"));
    let tail = &tail[1..];
    assert!(tail[1]["text"]
        .as_str()
        .unwrap()
        .starts_with("Long turn 8:"));
    assert_eq!(tail[2]["id"].as_str(), tool_id.as_deref());
    assert_eq!(tail[3]["text"], REPLY);
    assert_eq!(tail[9]["kind"], "tool_summary");
    assert_eq!(tail[9]["text"], "Failed");
    let codex_tool = tail[9]["id"].as_str().unwrap();
    assert_ne!(Some(codex_tool), tool_id.as_deref());
    assert!(!inherited.contains("PRIVATE_TAIL_"));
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
            "Failed",
            CODEX_REPLY,
        ]
    );
    client.send(&ClientMessage::Detach).await.unwrap();
    drop(client);
    assert!(server.wait().await.unwrap().success());

    // Force a fresh binding after restart rather than relying on a sealed Pi file.
    fs::remove_file(fs::read_to_string(cwd.join("return-session")).unwrap()).unwrap();
    fs::write(cwd.join("small-window"), []).unwrap();
    fs::write(
        tmp.path().join("config/config.toml"),
        format!(
            "[context]\nfallback_turns = 4\n[permissions.sessions]\n{conversation} = \"manual\"\n"
        ),
    )
    .unwrap();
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
        panic!("second cold attach")
    };
    client
        .send(&ClientMessage::Act {
            generation: control.generation,
            id: 1,
            binding: None,
            action: submit("inspect omitted tools", PromptDelivery::AfterTurn),
        })
        .await
        .unwrap();
    let mut reviewed = None;
    let mut withdrawn = false;
    loop {
        let message = next(&mut client).await;
        let public = serde_json::to_string(&message).unwrap();
        assert!(!public.contains("PRIVATE_TAIL_"));
        assert!(
            !public.contains("sparse-history-result"),
            "history lookup was recursively published"
        );
        match message {
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                        review: Some(review),
                        ..
                    })),
                ..
            } => {
                assert!(reviewed.is_none() && review.key.request_id.starts_with("e-history-once-"));
                assert!(review
                    .fields
                    .iter()
                    .any(|f| f.label == "Field" && f.value == "arguments"));
                reviewed = Some(review.key.clone());
                client
                    .send(&ClientMessage::Act {
                        generation: control.generation,
                        id: 2,
                        binding: Some(review.key.binding),
                        action: Action::SetSessionPermission { level: None },
                    })
                    .await
                    .unwrap();
            }
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key })),
                ..
            } => {
                assert_eq!(reviewed.as_ref(), Some(&key));
                assert!(!withdrawn);
                withdrawn = true;
            }
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Session(SessionEvent::Status(
                        e_runtime::agent::AgentStatus::Idle,
                    ))),
                ..
            } if reviewed.is_some() => break,
            _ => (),
        }
    }
    assert!(
        withdrawn,
        "restoring Full must retire the pending history review"
    );
    let cold = fs::read_to_string(cwd.join("pi-inherited")).unwrap();
    assert!(cold.starts_with("inspect omitted tools\n\n<historical-reference>"));
    assert!(cold.contains(SUMMARY) && cold.contains("history_omitted"));
    assert!(cold.contains("return to Pi") && cold.contains(CODEX_REPLY));
    assert_eq!(cold.matches(codex_tool).count(), 1);
    assert_eq!(
        fs::read_to_string(cwd.join("retrieved-codex")).unwrap(),
        codex_tool
    );
    assert!(!cold.contains("Long turn 8") && !cold.contains("PRIVATE_TAIL_"));
    assert_eq!(
        fs::read_to_string(cwd.join("retrieved-command")).unwrap(),
        tool_id.unwrap()
    );
    client.send(&ClientMessage::Detach).await.unwrap();
    drop(client);
    assert!(server.wait().await.unwrap().success());
    let store = Store::open(Some(endpoint.state_dir().to_owned()))
        .await
        .unwrap();
    let chat = store
        .acquire(ConversationId::parse(&conversation).unwrap())
        .await
        .unwrap();
    let mut before = None;
    let mut shells = vec![];
    loop {
        let page = chat.recent_records(before).await.unwrap();
        for (_, entry) in page.entries.into_iter().rev() {
            if let e_server::storage::LocalRecord::Captured(record) = entry {
                if let RecordContent::ToolSummary { facts, .. } = record.content {
                    shells.extend(facts.shell);
                }
            }
        }
        before = page.next_after;
        if before.is_none() {
            break;
        }
    }
    shells.reverse();
    assert_eq!(
        shells,
        ["pwsh", "powershell", "bash", "bash", "unknown"],
        "reused native ID must settle once without inheriting Bash"
    );
    println!("Verified automatic Pi summary, Codex cutoff, budgeted cold handoff and approved historical edit");
}

fn start_server(endpoint: &Endpoint, tmp: &tempfile::TempDir) -> tokio::process::Child {
    let exe = std::env::current_exe().unwrap();
    tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .env("EAGENT_CONFIG_DIR", tmp.path().join("config"))
        .env("EAGENT_ANTIGRAVITY_EXECUTABLE", &exe)
        .env("EAGENT_CODEX_EXECUTABLE", &exe)
        .env("EAGENT_PI_EXECUTABLE", &exe)
        .env("PI_CODING_AGENT_DIR", tmp.path().join("pi-home"))
        .kill_on_drop(true)
        .spawn()
        .unwrap()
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

async fn wait_settled(client: &mut Connection, expected: ContextRecovery) -> Binding {
    let mut active = None;
    let mut recovery = None;
    loop {
        match next(client).await {
            ServerMessage::Update {
                update: Update::Binding(binding),
                ..
            } => active = binding,
            ServerMessage::Update {
                update: Update::ContextRecovery(notice),
                ..
            } => {
                assert!(recovery.replace(notice).is_none(), "duplicate recovery");
            }
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    })),
                ..
            } => {
                assert_eq!(recovery, Some(expected));
                return active.unwrap();
            }
            _ => (),
        }
    }
}

pub(super) fn side_question(text: &str) {
    assert!(text.contains("PRIVATE_TAIL_QUESTION"));
    assert!(text.contains(SUMMARY) && text.contains("Early turn 2"));
    assert!(!text.contains("Early turn 1"));
    emit(json!({"type":"agent_start"}));
    emit(json!({"type":"message_end","message":{"role":"user","content":text}}));
    emit(json!({"type":"turn_start"}));
    finish_pi_turn("PRIVATE_TAIL_ANSWER");
}

pub(super) fn native_pi(session: &Path, resumed: bool) {
    std::panic::set_hook(Box::new(|error| {
        let _ = fs::write("pi-fixture-error", error.to_string());
    }));
    let cwd = std::env::current_dir().unwrap();
    let returning = cwd.join("return-pi").exists();
    let resume_test = cwd.join("resume-fixture").exists();
    let compact_return = cwd.join("compact-return-fixture").exists();
    let trace = |line: &str| {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("resume-wire")
            .unwrap();
        writeln!(file, "{line}").unwrap();
    };
    if resume_test || compact_return {
        trace(if resumed { "resume" } else { "fresh" });
        fs::write("native-path", session.to_str().unwrap()).unwrap();
    }
    assert!(
        resume_test || compact_return || !resumed,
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
    let small = cwd.join("small-window").is_file();
    let window = if small { 8192 } else { 262144 };
    let model =
        json!({"id":"fixture-model","name":"Fixture","provider":"fixture","contextWindow":window});
    let entries = read_pi_entries(session);
    let mut serial = entries
        .iter()
        .filter(|e| e["message"]["role"] == "user")
        .count() as u64;
    let mut parent = entries.last().map(|e| e["id"].as_str().unwrap().to_owned());
    let mut lines = io::stdin().lock().lines();
    while let Some(line) = lines.next() {
        let req: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let command = req["type"].as_str().unwrap();
        let reply = |data| {
            emit(
                json!({"id":req["id"],"type":"response","command":command,"success":true,"data":data}),
            )
        };
        match command {
            "get_state" if resume_test && fs::remove_file("reject-startup").is_ok() => {
                emit(
                    json!({"type":"response","id":req["id"],"command":command,"success":false,"error":"private-error"}),
                );
            }
            "get_state" => reply(
                json!({"sessionId":"checkpoints-pi","sessionFile":session,"isStreaming":false,"isCompacting":false,"pendingMessageCount":0,"model":model,"thinkingLevel":"off"}),
            ),
            "get_commands" => reply(
                json!({"commands":[{"name":"__pie_btw_v1","source":"extension"},{"name":"__pie_shared_steer_v4","source":"extension"}]}),
            ),
            "get_messages" if resumed && fs::remove_file("empty-native-history").is_ok() => {
                reply(json!({"messages":[]}))
            }
            "get_messages" => {
                let mut messages = resident_pi_messages(&entries);
                if messages
                    .first()
                    .is_some_and(|m| m["role"] == "compactionSummary")
                    && fs::remove_file("wrong-native-summary").is_ok()
                {
                    messages[0]["summary"] = json!("wrong");
                }
                if resumed && fs::remove_file("wrong-native-reply").is_ok() {
                    assert_eq!(messages.len(), 2);
                    messages[1]["content"][0]["text"] = json!("x".repeat(REPLY.len()));
                }
                reply(json!({"messages":messages}));
            }
            "get_available_models" => reply(
                json!({"models":[{"provider":"another","id":"fixture-model","name":"Other","contextWindow":256}, model]}),
            ),
            "get_session_stats" => reply(json!({"sessionId":"checkpoints-pi","cost":0})),
            "compact" => {
                let (id, retained, summary) = if compact_return {
                    assert!(req["customInstructions"].is_null());
                    ("c1", "u2", SUMMARY)
                } else {
                    assert_eq!(req["customInstructions"], "no-boundary");
                    let saved = fs::read_to_string(session).unwrap();
                    assert!(!saved.contains("PRIVATE_TAIL_QUESTION"));
                    assert!(!saved.contains("PRIVATE_TAIL_ANSWER"));
                    ("c2", "u1", "Do not publish this summary")
                };
                emit(json!({"type":"compaction_start", "reason":"manual"}));
                let result =
                    json!({"firstKeptEntryId":retained, "summary":summary, "tokensBefore":100});
                let mut file = fs::OpenOptions::new().append(true).open(session).unwrap();
                writeln!(file, "{}", json!({"type":"compaction", "id":id, "parentId":parent, "firstKeptEntryId":retained, "summary":summary})).unwrap();
                parent = Some(id.into());
                emit(
                    json!({"type":"compaction_end", "reason":"manual", "aborted":false, "result":result}),
                );
                reply(result);
            }
            "prompt" => {
                let text = req["message"].as_str().unwrap();
                if let Some(body) = text.strip_prefix("/__pie_shared_steer_v4 ") {
                    let payload: Value = serde_json::from_str(body).unwrap();
                    let id = payload["id"].as_str().unwrap();
                    let wire = payload["text"].as_str().unwrap();
                    assert!(
                        wire.starts_with("see [ref-1]")
                            && wire.contains("Fixture")
                            && !wire.contains("private-reply")
                    );
                    trace("steered with citation");
                    let mut file = fs::OpenOptions::new().append(true).open(session).unwrap();
                    writeln!(file, "{}", json!({"type":"custom_message","id":"s1","parentId":parent,"display":false,"customType":"pie-shared-steer","details":{"id":id},"content":wire})).unwrap();
                    writeln!(file, "{}", json!({"type":"message","id":"a-steered","parentId":"s1","message":{"role":"assistant","content":REPLY,"stopReason":"stop"}})).unwrap();
                    parent = Some("a-steered".into());
                    emit(
                        json!({"type":"extension_ui_request","method":"setStatus","statusKey":"__pie_shared_steer_v4","statusText":format!("{id} sending")}),
                    );
                    reply(json!({"disposition":"handled"}));
                    emit(
                        json!({"type":"message_end","message":{"role":"custom","customType":"pie-shared-steer","details":{"id":id},"content":wire}}),
                    );
                    finish_pi_turn(REPLY);
                } else if let Some(body) = text.strip_prefix("/__pie_btw_v1 ") {
                    let body: Value = serde_json::from_str(body).unwrap();
                    if body["maxTokens"] != 48 {
                        fs::write("isolated-checkpoints", []).unwrap();
                        panic!("unexpected fallback inference");
                    }
                    let status = json!({"id":body["id"],"sessionId":"checkpoints-pi","ok":true,"text":"Fixture title"});
                    emit(
                        json!({"type":"extension_ui_request","id":"checkpoint-status","method":"setStatus","statusKey":"pie-btw-v1","statusText":status.to_string()}),
                    );
                    reply(json!({"disposition":"handled"}));
                } else {
                    if resume_test {
                        trace(text.lines().next().unwrap());
                        if text.starts_with("manual recovery")
                            || text.starts_with("after stale resume")
                            || text.starts_with("after empty resume")
                            || text.starts_with("after corruption")
                            || text.starts_with("after substituted reply")
                            || text.starts_with("after trust change")
                        {
                            assert!(
                                text.contains("seed-1")
                                    && text.contains("resume once")
                                    && !text.contains("never delivered")
                            );
                        } else {
                            assert!(!text.contains("<historical-reference>"));
                        }
                    } else if compact_return {
                        writeln!(
                            fs::OpenOptions::new()
                                .create(true)
                                .append(true)
                                .open("pi-model-inputs")
                                .unwrap(),
                            "{}",
                            json!([
                                session,
                                text,
                                resident_pi_messages(&read_pi_entries(session))
                            ])
                        )
                        .unwrap();
                    } else if returning {
                        fs::write("pi-inherited", text).unwrap();
                        fs::write("return-session", session.to_str().unwrap()).unwrap();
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
                    if text == "same trust again" {
                        continue;
                    }
                    if text == "Early turn 2" {
                        for shell in ["pwsh", "powershell"] {
                            emit(
                                json!({"type":"tool_execution_start","toolCallId":shell,"toolName":"command","args":{"shell":shell,"command":"echo diagnostic"}}),
                            );
                            emit(
                                json!({"type":"tool_execution_end","toolCallId":shell,"toolName":"command","isError":true,"result":{"content":[]}}),
                            );
                        }
                        emit(
                            json!({"type":"tool_execution_start","toolCallId":"early-edit","toolName":"edit","args":{"path":"PRIVATE_TAIL_PATH/.env","oldText":"old","newText":"PRIVATE_TAIL_PATCH"}}),
                        );
                        emit(
                            json!({"type":"tool_execution_end","toolCallId":"early-edit","toolName":"edit","isError":false,"result":{"content":[{"type":"text","text":PRIVATE_OUTPUT}],"details":{"diff":"+PRIVATE_TAIL_PATCH"}}}),
                        );
                    }
                    if small {
                        lookup_omitted(session, text, &mut lines);
                        emit(json!({"type":"message_update","assistantMessageEvent":{
                            "type":"toolcall_start","contentIndex":0,"id":"sparse-history-result","toolName":"e_history_read"
                        }}));
                        emit(
                            json!({"type":"tool_execution_start","toolCallId":"sparse-history-result","toolName":"e_history_read","args":{}}),
                        );
                        emit(
                            json!({"type":"tool_execution_end","toolCallId":"sparse-history-result","toolName":"e_history_read","result":{}}),
                        );
                        emit(
                            json!({"type":"message_end","message":{"role":"toolResult","toolCallId":"sparse-history-result","toolName":"e_history_read","isError":false,"content":[{"type":"text","text":"PRIVATE_TAIL_PATCH"}]}}),
                        );
                        emit(
                            json!({"type":"tool_execution_start","toolCallId":"tail-command","toolName":"command","args":{}}),
                        );
                        emit(
                            json!({"type":"tool_execution_end","toolCallId":"tail-command","toolName":"command","isError":true,"result":{"content":[]}}),
                        );
                    }
                    if text.starts_with("Long turn 8:") {
                        emit(
                            json!({"type":"tool_execution_start","toolCallId":"tail-command","toolName":"bash","args":{"command":PRIVATE_COMMAND}}),
                        );
                        emit(
                            json!({"type":"tool_execution_end","toolCallId":"tail-command","toolName":"bash","isError":true,"result":{"content":[{"type":"text","text":PRIVATE_OUTPUT}],"details":{"exitCode":7}}}),
                        );
                    }
                    end_pi_turn(REPLY);
                    if text == "Early turn 2" || text.starts_with("seed-3\n") {
                        emit(json!({"type":"compaction_start","reason":"threshold"}));
                        let mut file = fs::OpenOptions::new().append(true).open(session).unwrap();
                        writeln!(file, "{}", json!({"type":"compaction","id":"c1","parentId":parent,"firstKeptEntryId":"u2","summary":SUMMARY,"fromHook":resume_test})).unwrap();
                        parent = Some("c1".into());
                        for _ in 0..2 {
                            emit(
                                json!({"type":"compaction_end","reason":"threshold","aborted":false,"result":{"firstKeptEntryId":"u2","summary":SUMMARY,"tokensBefore":100}}),
                            );
                        }
                    }
                    emit(json!({"type":"agent_settled"}));
                }
            }
            _ => panic!("unexpected Pi request: {command}"),
        }
    }
}

fn read_pi_entries(session: &Path) -> Vec<Value> {
    fs::read_to_string(session)
        .unwrap()
        .lines()
        .skip(1)
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn resident_pi_messages(entries: &[Value]) -> Vec<Value> {
    let mut messages = Vec::new();
    let mut kept = entries;
    if let Some(cut) = entries.iter().rfind(|e| e["type"] == "compaction") {
        messages.push(json!({"role":"compactionSummary", "summary":cut["summary"]}));
        let start = entries
            .iter()
            .position(|e| e["id"] == cut["firstKeptEntryId"])
            .unwrap();
        kept = &entries[start..];
    }
    messages.extend(kept.iter().filter_map(|e| {
        if e["type"] == "custom_message" {
            Some(json!({"role":"custom","customType":e["customType"],"details":e["details"],"content":e["content"],"display":e["display"]}))
        } else {
            e.get("message").cloned()
        }
    }));
    messages
}

fn lookup_omitted(session: &Path, prompt: &str, lines: &mut io::Lines<impl BufRead>) {
    let bridge = TaskBridge::from_env(session);
    let gap: Value = serde_json::from_str(
        prompt
            .lines()
            .find(|line| line.contains("history_omitted"))
            .unwrap(),
    )
    .unwrap();
    let mut search = gap["search"]["arguments"].clone();
    search["action"] = json!("history_search");
    search["kind"] = json!("tool_summary");
    search["operation"] = json!("command");
    search["shell"] = json!("bash");
    search["status"] = json!("failed");
    search["limit"] = json!(1);
    search["order"] = json!("asc");
    let deadline = Instant::now() + Duration::from_secs(3);
    let commands = loop {
        let (code, result) = bridge.post(search.clone());
        if code == 200 {
            break result;
        }
        assert!(
            result["code"] == "parent_run_pending" && Instant::now() < deadline,
            "{result}"
        );
        std::thread::yield_now();
    };
    assert!(!commands.to_string().contains("PRIVATE_TAIL_"));
    let id = commands["records"][0]["id"].as_str().unwrap();
    fs::write("retrieved-command", id).unwrap();
    search["shell"] = json!("unknown");
    assert_eq!(bridge.ok(search)["records"], json!([]));
    let codex = bridge.ok(json!({"action":"history_search", "agent":"codex", "kind":"tool_summary", "operation":"command", "shell":"bash", "status":"failed", "limit":1}));
    assert!(!codex.to_string().contains("PRIVATE_TAIL_"));
    fs::write(
        "retrieved-codex",
        codex["records"][0]["id"].as_str().unwrap(),
    )
    .unwrap();
    let edits =
        bridge.ok(json!({"action":"history_search","kind":"tool_summary","operation":"edit"}));
    assert!(!edits.to_string().contains("PRIVATE_TAIL_"));
    let request =
        json!({"action":"history_read","id":edits["records"][0]["id"],"field":"arguments"});
    let read = bridge.ok(request.clone());
    assert!(read["arguments"]["text"]
        .as_str()
        .unwrap()
        .contains("PRIVATE_TAIL_PATCH"));
    assert_eq!(
        bridge.ok(request)["arguments"]["status"],
        "permission_spent"
    );
    let id = &edits["records"][0]["id"];
    let first = bridge.ok(json!({"action":"history_read","id":id,"field":"result","bytes":4}));
    let page = &first["result"];
    assert_eq!(page["next_offset"], 4);
    let mut tail =
        json!({"action":"history_read","id":id,"field":"result","grant":page["grant"],"offset":5});
    assert_eq!(bridge.post(tail.clone()).0, 409);
    tail["offset"] = page["next_offset"].clone();

    let nonce = "11111111-2222-4333-a444-000000000001";
    emit(
        json!({"type":"extension_ui_request","method":"confirm","id":"page-review",
        "title":hook_title(),"message":json!({"id":"page-call","nonce":nonce,
        "tool":"e_history_read","input":tail}).to_string()}),
    );
    let answer: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(answer["id"], "page-review");
    assert_eq!(answer["confirmed"], true);
    hook_status(
        "result",
        &json!({"id":"page-call","nonce":nonce,"allowed":true}).to_string(),
    );
    let result = bridge.ok(tail.clone());
    let text =
        page["text"].as_str().unwrap().to_owned() + result["result"]["text"].as_str().unwrap();
    assert!(text.contains("PRIVATE_TAIL_OUTPUT"));
    assert_eq!(bridge.post(tail).0, 409);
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
            "config/read" => reply(json!({"config":{},"origins":{}})),
            "configRequirements/read" => reply(json!({"requirements":null})),
            "thread/start" => reply(json!({
                "cwd":cwd,"model":"fixture-model","modelProvider":"test",
                "approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":{"type":"dangerFullAccess"},
                "thread":{"id":thread,"cwd":cwd,"preview":"","createdAt":0,"status":{"type":"idle"}}
            })),
            "turn/start" => {
                let prompt = params["input"][0]["text"].as_str().unwrap();
                assert!(prompt.starts_with(CODEX_TURN));
                fs::write("codex-wire", prompt).unwrap();
                reply(json!({"turn":{"id":"ordinary","status":"inProgress","items":[]}}));
                for (event, status) in
                    [("item/started", "inProgress"), ("item/completed", "failed")]
                {
                    notice(
                        event,
                        json!({"threadId":thread,"turnId":"ordinary","item":{"id":"tail-command","type":"commandExecution","command":PRIVATE_COMMAND,"shell":"bash","status":status,"exitCode":7,"aggregatedOutput":PRIVATE_OUTPUT}}),
                    );
                }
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
