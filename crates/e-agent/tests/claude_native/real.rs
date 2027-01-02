use super::*;
use gateway::{Gateway, CUSTOM_MODEL, SECOND_MODEL};
#[cfg(windows)]
use tokio::sync::mpsc;

#[cfg(windows)]
#[path = "lan.rs"]
mod lan;

async fn send_exact(client: &mut Client, text: &str) {
    let id = client
        .action(Action::Submit {
            text: text.into(),
            route: Route {
                backend: BackendId::Claude,
                model: Some(ModelSelection {
                    provider: "claude".into(),
                    model: SECOND_MODEL.into(),
                    reasoning_effort: None,
                }),
            },
            delivery: PromptDelivery::AfterTurn,
        })
        .await;
    assert_eq!(client.reply(id).await, None);
}

async fn application_tools(client: &mut Client) {
    use e_runtime::{agent::ActivityState, shared_session::BtwState};
    fn fact(message: ServerMessage) -> Option<TimelineFact> {
        let AgentEvent::Timeline(TimelineEvent::Append(row)) = agent(message)? else {
            return None;
        };
        Some(match row.fact {
            TimelineFact::ToolSnapshot { fact, .. } => *fact,
            fact => fact,
        })
    }
    send_exact(client, "loopback application tools").await;
    let mut stale = None;
    for (tool, name) in [
        ("toolu_denied", "e_tool_help"),
        ("toolu_help", "e_tool_help"),
        ("toolu_search", "e_history_search"),
        ("toolu_read", "e_history_read"),
        ("toolu_page", "e_history_read"),
    ] {
        if name == "e_tool_help" {
            let call = find(&mut client.connection, |m| match fact(m)? {
                TimelineFact::ToolCall(call) => Some(call),
                _ => None,
            })
            .await;
            assert_eq!(call.id, tool);
            assert!(call.label.contains(name));
        }
        let review = client.review().await;
        assert!(review.fields.iter().any(|f| f.value == name));
        let denied = tool == "toolu_denied";
        if let Some(key) = stale.take() {
            let id = client
                .action(Action::DecideApproval {
                    key,
                    decision: ApprovalDecision::Approve,
                })
                .await;
            assert!(client.reply(id).await.is_some());
        }
        if denied {
            stale = Some(review.key.clone());
        }
        let id = client
            .action(Action::DecideApproval {
                key: review.key,
                decision: if denied {
                    ApprovalDecision::Deny
                } else {
                    ApprovalDecision::Approve
                },
            })
            .await;
        assert_eq!(client.reply(id).await, None);
        if name != "e_tool_help" {
            continue;
        }
        let state = find(&mut client.connection, |m| match fact(m)? {
            TimelineFact::ToolResult {
                activity_id,
                state,
                output,
                ..
            } => {
                assert_eq!(activity_id, tool);
                assert!(!output.contains("session_targets"));
                Some(state)
            }
            _ => None,
        })
        .await;
        assert_eq!(
            state,
            if denied {
                ActivityState::Failure
            } else {
                ActivityState::Success
            }
        );
    }
    client.turn(Some("loopback output 13"), false).await;
    let id = client
        .action(Action::Btw {
            question: "loopback isolated side".into(),
        })
        .await;
    assert_eq!(client.reply(id).await, None);
    let answer = find(&mut client.connection, |m| match m {
        ServerMessage::Update {
            update: Update::Btw { exchange, .. },
            ..
        } if exchange.state != BtwState::Pending => Some(exchange.state),
        _ => None,
    })
    .await;
    assert_eq!(answer, BtwState::Answered("loopback output 14".into()));
}

async fn orchestration(client: &mut Client, cwd: &Path, endpoint: &Endpoint) {
    use e_server::storage::{Store, TaskChildState, TaskDeliveryState};
    use serde_json::{json, Value};

    async fn approve(client: &mut Client, tool: &str, args: Value) {
        let review = client.review().await;
        assert_eq!(review.scope, e_runtime::ApprovalScope::Once);
        assert_eq!(review.fields[0].value, tool);
        assert_eq!(
            serde_json::from_str::<Value>(&review.fields[1].value).unwrap(),
            args
        );
        let id = client
            .action(Action::DecideApproval {
                key: review.key,
                decision: ApprovalDecision::Approve,
            })
            .await;
        assert_eq!(client.reply(id).await, None);
    }

    let conversation = ConversationId::parse(&client.conversation).unwrap();
    let tasks = || {
        Store::inspect_tasks(
            Some(endpoint.state_dir().into()),
            conversation.clone(),
            None,
        )
    };
    send_exact(client, "loopback delegate completion").await;
    approve(
        client,
        "e_delegate",
        json!({"agent":"dsh","label":"Finish","prompt":"finish synthetic child"}),
    )
    .await;
    client.turn(Some("loopback output 17"), false).await;
    client.turn(Some("loopback output 18"), false).await;

    send_exact(client, "loopback delegate cancellation").await;
    approve(
        client,
        "e_delegate",
        json!({"agent":"dsh","label":"Hold","prompt":"hold synthetic child"}),
    )
    .await;
    timeout(WAIT, async {
        while !cwd.join("child-ready").exists() {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("DSH peer did not receive its brief");
    let running = tasks()
        .await
        .unwrap()
        .into_iter()
        .find(|t| t.child_state == TaskChildState::Running)
        .unwrap();
    for tool in ["e_task_status", "e_task_cancel"] {
        approve(client, tool, json!({"task_id":running.id})).await;
    }
    client.turn(Some("loopback output 22"), false).await;
    client.turn(Some("loopback output 23"), false).await;
    assert!(cwd.join("child-cancelled").exists());
    let tasks = tasks().await.unwrap();
    assert_eq!(tasks.len(), 2);
    for task in tasks {
        assert_eq!(
            task.child_state,
            if task.id == running.id {
                TaskChildState::Cancelled
            } else {
                TaskChildState::Completed
            }
        );
        assert_eq!(task.delivery_state, TaskDeliveryState::Consumed);
    }
}

async fn custom_routes(
    root: &Path,
    cwd: &Path,
    executable: &Path,
    gateway: &mut Gateway,
    key: &str,
) {
    use e_runtime::local_catalog::{Reply, Request};

    const LONG_CUSTOM_MODEL: &str = "fixture-pro[1m]";
    const CUSTOM_DEFAULT: &str = "fixture-flash[1m]";
    let state = root.join("custom-model-test");
    fs::create_dir(&state).unwrap();
    let endpoint = Endpoint::new(state.join("state")).unwrap();
    let mut command = server(&state, &endpoint);
    let native_settings = state.join("claude/settings.json");
    let native_defaults = br#"{"effortLevel":"high"}"#;
    fs::write(&native_settings, native_defaults).unwrap();
    gateway.configure(&mut command);
    command
        .env("EAGENT_CLAUDE_EXECUTABLE", executable)
        .env("ANTHROPIC_API_KEY", key)
        .env("ANTHROPIC_MODEL", CUSTOM_DEFAULT)
        .env("ANTHROPIC_DEFAULT_OPUS_MODEL", LONG_CUSTOM_MODEL)
        .env("ANTHROPIC_DEFAULT_SONNET_MODEL", LONG_CUSTOM_MODEL)
        .env("ANTHROPIC_DEFAULT_HAIKU_MODEL", CUSTOM_MODEL)
        .env("ANTHROPIC_DEFAULT_OPUS_MODEL_NAME", "Fixture Pro")
        .env("ANTHROPIC_DEFAULT_SONNET_MODEL_NAME", "Fixture Pro")
        .env("ANTHROPIC_DEFAULT_HAIKU_MODEL_NAME", "Fixture Pro");
    let mut process = command.spawn().unwrap();
    let mut catalog = connect(&endpoint, &mut process).await;
    catalog
        .send(&ClientMessage::LocalCatalog {
            request: Request::Models {
                backend: BackendId::Claude,
                cwd: cwd.into(),
            },
        })
        .await
        .unwrap();
    let reply: Reply = timeout(WAIT, catalog.recv())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let providers = match reply {
        Reply::Models(Ok(providers)) => providers,
        Reply::Models(Err(error)) => panic!("Claude Code model discovery failed: {error:?}"),
        _ => panic!("expected native Claude Code model metadata"),
    };
    let [provider] = providers.as_slice() else {
        panic!("expected one Claude Code provider")
    };
    assert_eq!(provider.id, "claude");
    let models = &provider.models;
    assert!(!models.iter().any(|m| matches!(
        m.id.as_str(),
        "Fixture Pro" | "default" | "opus" | "sonnet" | "haiku"
    )));
    for id in [LONG_CUSTOM_MODEL, CUSTOM_MODEL] {
        let found: Vec<_> = models.iter().filter(|m| m.id == id).collect();
        let [model] = found.as_slice() else {
            panic!("expected one exact row for {id}, found {found:?}")
        };
        assert_eq!(model.name, "Fixture Pro");
        assert!(model
            .reasoning
            .as_ref()
            .unwrap()
            .efforts
            .iter()
            .any(|level| level.id == "low"));
    }
    assert!(models.iter().any(|m| m.id == CUSTOM_DEFAULT));
    assert!(
        gateway.requests.try_recv().is_err(),
        "model discovery used inference"
    );
    drop(catalog);

    let connection = connect(&endpoint, &mut process).await;
    let mut client = Client::attach(connection, target(cwd, executable.into(), None)).await;
    for (input, model, effort, step) in [
        ("loopback custom cold", LONG_CUSTOM_MODEL, "low", 24),
        ("loopback custom effort", LONG_CUSTOM_MODEL, "high", 25),
        ("loopback custom switch", CUSTOM_MODEL, "medium", 26),
    ] {
        let id = client
            .action(Action::Submit {
                text: input.into(),
                route: Route {
                    backend: BackendId::Claude,
                    model: Some(ModelSelection {
                        provider: "claude".into(),
                        model: model.into(),
                        reasoning_effort: Some(effort.into()),
                    }),
                },
                delivery: PromptDelivery::AfterTurn,
            })
            .await;
        assert_eq!(client.reply(id).await, None);
        if step == 24 {
            client.bind().await;
        }
        if step == 26 {
            find(&mut client.connection, |m| match agent(m) {
                Some(AgentEvent::Session(SessionEvent::ExtensionStatus {
                    key,
                    text: Some(label),
                })) if key == "model-progress" && label.starts_with("Thinking · ") => Some(()),
                Some(AgentEvent::Timeline(TimelineEvent::Append(row)))
                    if matches!(row.fact, TimelineFact::TurnEnd { .. }) =>
                {
                    panic!("missing native thinking progress after tool result")
                }
                _ => None,
            })
            .await;
        }
        client
            .turn(Some(&format!("loopback output {step}")), false)
            .await;
        if step == 26 {
            assert_eq!(gateway.requests.try_recv().unwrap(), (27, true));
        }
        assert_eq!(gateway.requests.try_recv().unwrap(), (step, step != 24));
        assert!(gateway.requests.try_recv().is_err());
    }
    drop(client);
    assert!(timeout(WAIT, process.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
    assert_eq!(fs::read(native_settings).unwrap(), native_defaults);
    println!(
        "Claude Code: detached model identities, context variant, independent effort and disabled-tool recovery confirmed by loopback requests"
    );
}

pub(super) async fn cold_resume(executable: &Path) {
    const OLD_INPUT: &str = "probe-old-input";
    const OLD_OUTPUT: &str = "probe-old-output";
    const NEW_INPUT: &str = "probe-new-input";
    const NEW_OUTPUT: &str = "probe-new-output";
    const LAST_INPUT: &str = "probe-last-input";
    const LAST_OUTPUT: &str = "probe-last-output";

    assert!(executable.is_absolute() && executable.is_file());
    let url = env::var("ANTHROPIC_BASE_URL").expect("run via probe-claude-continuation.py");
    let address: std::net::SocketAddrV4 = url.strip_prefix("http://").unwrap().parse().unwrap();
    assert!(address.ip().is_loopback() && address.port() != 0);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cwd = root.join("workspace");
    fs::create_dir(&cwd).unwrap();
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let start = || {
        let mut command = server(root, &endpoint);
        command
            .env("EAGENT_CLAUDE_EXECUTABLE", executable)
            .env("ANTHROPIC_BASE_URL", &url)
            .env("ANTHROPIC_API_KEY", "loopback-only-placeholder")
            .env("ANTHROPIC_MODEL", gateway::MODEL)
            .env("HTTP_PROXY", &url)
            .env("HTTPS_PROXY", &url)
            .env("NO_PROXY", "127.0.0.1")
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
        if let Some(git_bash) = env::var_os("CLAUDE_CODE_GIT_BASH_PATH") {
            command.env("CLAUDE_CODE_GIT_BASH_PATH", git_bash);
        }
        command.spawn().unwrap()
    };
    async fn turn(client: &mut Client, input: &str, output: &str) -> String {
        let request = client
            .action(Action::Submit {
                text: input.into(),
                route: Route {
                    backend: BackendId::Claude,
                    model: (input == LAST_INPUT).then(|| ModelSelection {
                        provider: "claude".into(),
                        model: gateway::MODEL.into(),
                        reasoning_effort: None,
                    }),
                },
                delivery: PromptDelivery::AfterTurn,
            })
            .await;
        assert_eq!(client.reply(request).await, None);
        client.bind().await;
        let id = find(&mut client.connection, |m| match agent(m) {
            Some(AgentEvent::Session(SessionEvent::Attached(session))) => Some(session.id),
            _ => None,
        })
        .await;
        assert!(!id.is_empty());
        client.turn(Some(output), false).await;
        id
    }

    let mut process = start();
    let connection = connect(&endpoint, &mut process).await;
    let mut client = Client::attach(connection, target(&cwd, executable.into(), None)).await;
    let first = turn(&mut client, OLD_INPUT, OLD_OUTPUT).await;
    let conversation = client.conversation.clone();
    drop(client);
    assert!(timeout(WAIT, process.wait())
        .await
        .unwrap()
        .unwrap()
        .success());

    let mut expected = vec![("user", OLD_INPUT), ("assistant", OLD_OUTPUT)];
    for (input, output) in [(NEW_INPUT, NEW_OUTPUT), (LAST_INPUT, LAST_OUTPUT)] {
        let mut process = start();
        let connection = connect(&endpoint, &mut process).await;
        let mut client = Client::attach(
            connection,
            AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: None,
            },
        )
        .await;
        assert!(client.binding.is_none());
        let ServerMessage::History { entries, .. } = next(&mut client.connection).await else {
            panic!("expected a saved transcript on cold reopen");
        };
        let messages: Vec<_> = entries
            .iter()
            .filter_map(|entry| match &entry.fact {
                HistoryFact::User(text) => Some(("user", text.as_str())),
                HistoryFact::Assistant { text, .. } => Some(("assistant", text.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(messages, expected);
        assert_eq!(
            turn(&mut client, input, output).await,
            first,
            "cold Claude input did not reuse the exact native UUID"
        );
        expected.extend([("user", input), ("assistant", output)]);
        drop(client);
        assert!(timeout(WAIT, process.wait())
            .await
            .unwrap()
            .unwrap()
            .success());
    }
    let conversation = ConversationId::parse(&conversation).unwrap();
    let saved = Inspection::new(Some(endpoint.state_dir().into()))
        .history(conversation.clone())
        .await
        .unwrap()
        .page(Default::default())
        .await
        .unwrap();
    let messages: Vec<_> = saved
        .records
        .iter()
        .filter_map(|(_, record)| match &record.content {
            RecordContent::User { text } => Some(("user", text.as_str())),
            RecordContent::Assistant { text, .. } => Some(("assistant", text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(messages, expected);
    let path = fs::read_dir(root.join("claude/projects"))
        .unwrap()
        .map(|project| project.unwrap().path().join(format!("{first}.jsonl")))
        .find(|path| path.is_file())
        .expect("Claude did not persist the ordinary parent transcript");
    let native_transcript = fs::read_to_string(&path).unwrap();
    let input: Vec<_> = native_transcript
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|row| row["type"] == "user")
        .map(|row| (row["uuid"].clone(), row["message"]["content"].clone()))
        .collect();
    assert_eq!(
        input
            .iter()
            .map(|(_, text)| text.as_str().unwrap())
            .collect::<Vec<_>>(),
        [OLD_INPUT, NEW_INPUT, LAST_INPUT]
    );
    let request_ids: std::collections::HashSet<_> =
        input.iter().map(|(id, _)| id.as_str().unwrap()).collect();
    assert_eq!(
        request_ids.len(),
        3,
        "native request identity reused after restart"
    );
    e_server::storage::WorkspaceMaintenance::new(Some(endpoint.state_dir().into()))
        .delete_session(cwd, conversation)
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        native_transcript,
        "e deletion changed Claude's native transcript"
    );
    println!("Claude Code + e-server: exact UUID {first} across two restarts; new native request UUIDs {} and {}; e deletion left the native transcript intact", input[1].0, input[2].0);
}

pub(super) async fn run(executable: &Path, remote: bool) {
    #[cfg(not(windows))]
    assert!(!remote);
    assert!(
        executable.is_absolute() && executable.is_file(),
        "pass the qualified native Claude Code executable"
    );
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    // Match Claude's long workspace paths when Windows TEMP contains an 8.3 alias.
    #[cfg(windows)]
    let canonical = root.canonicalize().unwrap();
    #[cfg(windows)]
    let root = canonical
        .to_str()
        .and_then(|p| p.strip_prefix(r"\\?\"))
        .map(Path::new)
        .filter(|p| p.is_absolute())
        .unwrap_or(root);
    let cwd = root.join("workspace");
    fs::create_dir(&cwd).unwrap();
    fs::create_dir(cwd.join(".claude")).unwrap();
    fs::write(
        cwd.join(".claude/settings.json"),
        br#"{"permissions":{"defaultMode":"default"}}"#,
    )
    .unwrap();
    fs::write(cwd.join("CLAUDE.md"), "synthetic repository marker").unwrap();
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let mut gateway = Gateway::start(&cwd).await;
    let write = gateway.write.clone();
    let with_gateway = |gateway: &Gateway| {
        let mut command = server(root, &endpoint);
        gateway.configure(&mut command);
        // The scripted gateway sends application calls directly, without a ToolSearch turn.
        command.env("ENABLE_TOOL_SEARCH", "false");
        command
    };

    {
        let mut random = [0; 24];
        getrandom::fill(&mut random).unwrap();
        let placeholder: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let mut version = isolated(executable, root);
        gateway.configure(&mut version);
        let version = version.arg("--version").output().await.unwrap();
        let catalog_release =
            version.stdout.starts_with(b"2.1.330 ") || version.stdout.starts_with(b"2.1.354 ");
        if catalog_release && !remote {
            custom_routes(root, &cwd, executable, &mut gateway, &placeholder).await;
        }
        let mut command = with_gateway(&gateway);
        command.env("ANTHROPIC_API_KEY", &placeholder);
        if catalog_release {
            command.env("ANTHROPIC_DEFAULT_SONNET_MODEL", SECOND_MODEL);
        }
        #[cfg(windows)]
        if remote {
            command.env("EAGENT_CLAUDE_EXECUTABLE", executable);
            fs::write(root.join("config/config.toml"), format!("permissions.auto_approve = false\nstartup_model = {{agent='claude', provider='claude', model='{SECOND_MODEL}'}}\n")).unwrap();
            let mut server_process = command.spawn().unwrap();
            let connection = connect(&endpoint, &mut server_process).await;
            lan::run(connection, &cwd, &write, &mut gateway.requests)
                .await
                .unwrap();
            assert!(timeout(WAIT, server_process.wait())
                .await
                .unwrap()
                .unwrap()
                .success());
            gateway.tasks.shutdown().await;
            println!(
                "Claude Code + real e-server: QUIC approval recovery, lost acknowledgement, host model selection, interrupt and image replay passed"
            );
            return;
        }
        command.env("EAGENT_DSH_ACP_EXECUTABLE", env::current_exe().unwrap());
        let mut server_process = command.spawn().unwrap();
        let connection = connect(&endpoint, &mut server_process).await;
        let mut client = Client::attach(connection, target(&cwd, executable.into(), None)).await;
        assert!(client.binding.is_none());
        assert!(gateway.requests.try_recv().is_err());
        client.send("loopback native review").await;
        client.bind().await;
        let review = client.review().await;
        assert!(!write.exists());
        let id = client
            .action(Action::DecideApproval {
                key: review.key,
                decision: ApprovalDecision::Approve,
            })
            .await;
        assert_eq!(client.reply(id).await, None);
        client.turn(Some("loopback output 2"), false).await;
        assert_eq!(
            fs::read_to_string(&*write).unwrap(),
            "synthetic native write"
        );
        send_exact(&mut client, "loopback keep prior turn").await;
        client.turn(Some("loopback output 3"), false).await;
        send_exact(&mut client, "loopback interrupt now").await;
        find(&mut client.connection, |m| match agent(m) {
            Some(AgentEvent::Timeline(TimelineEvent::Append(row)))
                if matches!(row.fact, TimelineFact::AssistantChunk { ref text, .. } if text == "loopback output 4") => Some(()),
            _ => None,
        }).await;
        let id = client.action(Action::Interrupt).await;
        assert_eq!(client.reply(id).await, None);
        client.turn(None, true).await;
        send_exact(&mut client, "loopback continue successfully").await;
        client.turn(Some("loopback output 5"), false).await;
        application_tools(&mut client).await;
        orchestration(&mut client, &cwd, &endpoint).await;
        println!(
            "Claude Code: e-tool consent, tool help, paged history, isolated side and DSH peer delegation, status, cancellation and callbacks passed"
        );
        drop(client);
        assert!(timeout(WAIT, server_process.wait())
            .await
            .unwrap()
            .unwrap()
            .success());
        let mut observations = Vec::new();
        while let Ok(observation) = gateway.requests.try_recv() {
            observations.push(observation);
        }
        let mut expected = vec![(1, false), (2, true), (3, true), (4, true), (5, true)];
        expected.extend((8..=13).map(|step| (step, true)));
        expected.push((14, false));
        expected.extend((16..=23).map(|step| (step, true)));
        assert_eq!(observations, expected);
        {
            let mut disabled = with_gateway(&gateway)
                .env("ANTHROPIC_API_KEY", placeholder)
                .env("ANTHROPIC_DEFAULT_SONNET_MODEL", SECOND_MODEL)
                .env("CLAUDE_CODE_DISABLE_MCP", "1")
                .spawn()
                .unwrap();
            let connection = connect(&endpoint, &mut disabled).await;
            let mut client =
                Client::attach(connection, target(&cwd, executable.into(), None)).await;
            send_exact(&mut client, "loopback disabled MCP").await;
            client.bind().await;
            client.turn(Some("loopback output 15"), false).await;
            assert_eq!(gateway.requests.try_recv().unwrap(), (15, false));
            drop(client);
            assert!(timeout(WAIT, disabled.wait())
                .await
                .unwrap()
                .unwrap()
                .success());
        }
    }
    let mut server_process = with_gateway(&gateway).spawn().unwrap();
    let connection = connect(&endpoint, &mut server_process).await;
    let mut client = Client::attach(connection, target(&cwd, executable.into(), None)).await;
    client.send("isolated unauthenticated turn").await;
    find(&mut client.connection, |m| match m {
        ServerMessage::Update {
            update: Update::Failure(message),
            ..
        } if message.contains("authentication failed") => Some(()),
        _ => None,
    })
    .await;
    assert!(gateway.requests.try_recv().is_err());
    drop(client);
    server_process.kill().await.unwrap();
    gateway.tasks.shutdown().await;
    println!(
        "Claude Code + local e-server: loopback context, streaming, native write approval, interruption and isolated no-auth passed"
    );
}
