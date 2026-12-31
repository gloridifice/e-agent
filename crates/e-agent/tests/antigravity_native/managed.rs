use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::Duration,
};

use e_runtime::{
    agent::{InteractionEvent, TimelineEvent, TimelineFact},
    local_ipc::Endpoint,
    shared_session::{
        Action, AttachMode, AttachTarget, ChildResponse, ChildReview, ClientMessage, ServerMessage,
        Update,
    },
    AgentEvent, ApprovalDecision, QuestionAnswer,
};
use e_server::storage::{ConversationId, Store, TaskChildState, TaskDeliveryState};
use serde_json::{json, Value};

use super::shared::{act, join, next, snapshot_cursor, submission, wait_for};

const INPUT: &str = "Start one managed task";
const ADMITTED: &str = "Parent has started";
const BRIEF: &str = "Return a test result";
const ANSWER: &str = "Managed Antigravity child answer";
const RECEIVED: &str = "Parent received the managed result";
const SNAPSHOT_OUTPUT: &str = "雪🙂PRIVATE_SNAPSHOT_BODY";
const SNAPSHOT_ARGUMENT: &str = "PRIVATE_ARGUMENT_BODY";

pub(super) async fn check() {
    for settled in [true, false] {
        tokio::time::timeout(Duration::from_secs(20), run(settled, None))
            .await
            .expect("Antigravity managed delegation did not settle");
    }
}

pub(super) async fn check_live() {
    let agy = std::env::var_os("E_TEST_AGY_EXECUTABLE")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file())
        .expect("set E_TEST_AGY_EXECUTABLE to an absolute agy path");
    tokio::time::timeout(Duration::from_secs(85), run(true, Some(agy)))
        .await
        .expect("Live Antigravity managed delegation did not settle");
}

async fn run(settled: bool, live: Option<std::path::PathBuf>) {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("managed-acp");
    fs::create_dir(&cwd).unwrap();
    if !settled {
        fs::write(cwd.join("unsettled-result"), []).unwrap();
    }
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"));
    cmd.arg("--state-dir")
        .arg(endpoint.state_dir())
        .env_remove("E_TEST_MANAGED_AGY_LAUNCHER")
        .kill_on_drop(true);
    if let Some(agy) = &live {
        cmd.env("E_TEST_MANAGED_AGY_LAUNCHER", agy);
    } else {
        let level = if settled { "automatic" } else { "manual" };
        fs::write(
            temp.path().join("config.toml"),
            format!("[permissions]\nlevel = \"{level}\"\n[[runtime_models]]\nbackend = 'codex'\nmodel_marks = [{{ letter = 'q', provider = 'test', model = 'fixture-model' }}]\n"),
        )
        .unwrap();
        cmd.env("EAGENT_CONFIG_DIR", temp.path());
        cmd.env("EAGENT_CODEX_EXECUTABLE", std::env::current_exe().unwrap());
        cmd.env(
            "EAGENT_DSH_ACP_EXECUTABLE",
            std::env::current_exe().unwrap(),
        );
    }
    let mut server = cmd.spawn().unwrap();
    let mut client = loop {
        assert!(server.try_wait().unwrap().is_none());
        if let Ok(client) = endpoint.connect().await {
            break client;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let target = AttachTarget::NewAntigravity {
        route: None,
        cwd: Some(cwd.clone()),
        executable: Some(std::env::current_exe().unwrap()),
    };
    let attach = if live.is_none() {
        ClientMessage::AttachWithPrompts {
            continuity: None,
            target,
            frontend: e_runtime::prompt::Frontend::Desktop,
        }
    } else {
        ClientMessage::Attach { target }
    };
    client.send(&attach).await.unwrap();
    if live.is_none() {
        client
            .recv::<e_runtime::prompt::Settings>()
            .await
            .unwrap()
            .unwrap();
        let sections = [
            ("desktop.image", "![demo](image.png)"),
            ("desktop.chart", "echart"),
        ]
        .map(|(id, text)| e_runtime::prompt::Section {
            id: id.into(),
            text: text.into(),
        });
        client.send(&sections).await.unwrap();
    }
    let ServerMessage::Attached {
        conversation,
        stream,
        mut control,
        ..
    } = next(&mut client).await
    else {
        panic!("missing Antigravity attachment");
    };
    let input = if live.is_some() {
        "Compatibility check. Say you are starting, then call the MCP e_delegate tool exactly once with agent antigravity, label Probe, and prompt 'Reply with only AGY_CHILD_TEST_OK. Do not use tools or touch files.'. End the turn. When the application sends the result, repeat the returned marker. Do not use other tools or touch files."
    } else {
        INPUT
    };
    act(&mut client, control.generation, 1, None, submission(input)).await;
    let mut binding = None;
    let mut result_seen = false;
    let mut settlements = 0;
    let mut approvals = 0;
    let mut history_approvals = 0u64;
    loop {
        match client
            .recv::<ServerMessage>()
            .await
            .unwrap()
            .expect("managed ACP disconnected")
        {
            ServerMessage::Update {
                update: Update::Failure(message),
                ..
            } if !settled && result_seen && message.contains("did not confirm a child result") => {}
            ServerMessage::Error { message }
            | ServerMessage::Update {
                update: Update::Failure(message),
                ..
            } => {
                panic!(
                    "{message}; fixture: {}",
                    fs::read_to_string(cwd.join("fixture-error")).unwrap_or_default()
                );
            }
            ServerMessage::Update {
                update: Update::Binding(current),
                ..
            } => binding = current,
            ServerMessage::Update {
                update: Update::ChildTask(child),
                sequence,
            } if live.is_none() => {
                let parent = binding.expect("child without a parent binding");
                client.send(&ClientMessage::Detach).await.unwrap();
                drop(client);
                let cursor = if settled { None } else { snapshot_cursor() };
                client = join(&endpoint, &conversation, cursor).await;
                let ServerMessage::Attached {
                    conversation: attached,
                    stream: resumed,
                    binding: reported,
                    mode,
                    control: resumed_control,
                    ..
                } = next(&mut client).await
                else {
                    panic!("missing managed reattachment");
                };
                control = resumed_control;
                assert_eq!(attached, conversation);
                assert_eq!(resumed, stream);
                assert!(matches!(
                    next(&mut client).await,
                    ServerMessage::History { .. }
                ));
                match mode {
                    AttachMode::Initial if settled => {
                        assert_eq!(reported, None);
                        let mut replayed = None;
                        loop {
                            let ServerMessage::Update {
                                sequence: seq,
                                update,
                            } = next(&mut client).await
                            else {
                                panic!("expected initial replay");
                            };
                            match update {
                                Update::Binding(current) => replayed = current,
                                Update::ChildTask(status) => {
                                    assert_eq!(seq, sequence);
                                    assert_eq!(status, child);
                                    break;
                                }
                                _ => {}
                            }
                        }
                        assert_eq!(replayed, Some(parent));
                    }
                    AttachMode::Snapshot { state_events, .. } if !settled => {
                        assert_eq!(reported, Some(parent));
                        let mut active = Vec::new();
                        for _ in 0..state_events {
                            if let ServerMessage::SnapshotChildTasks { tasks, .. } =
                                next(&mut client).await
                            {
                                active.extend(tasks);
                            }
                        }
                        assert_eq!(active, [child]);
                    }
                    _ => panic!("unexpected managed reattachment mode"),
                }
                fs::write(cwd.join("complete-child"), []).unwrap();
            }
            ServerMessage::Update {
                update: Update::ChildDecisions(decisions),
                ..
            } if settled && live.is_none() => {
                if let [decision] = decisions.as_slice() {
                    let ChildReview::Questions {
                        request_id,
                        questions,
                        ..
                    } = &decision.review
                    else {
                        panic!("expected child question")
                    };
                    assert_eq!(
                        questions[0].options.as_ref().unwrap()[0].label,
                        "Use child scope"
                    );
                    act(
                        &mut client,
                        control.generation,
                        20,
                        binding,
                        Action::RespondToChild {
                            task: decision.task.clone(),
                            response: ChildResponse::Answers {
                                request_id: request_id.clone(),
                                answers: vec![QuestionAnswer {
                                    id: questions[0].id.clone(),
                                    selected: vec!["Use child scope".into()],
                                    custom: None,
                                }],
                            },
                        },
                    )
                    .await;
                }
            }
            ServerMessage::Reply { id: 20, error } => assert_eq!(error, None),
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                ..
            } => {
                if let TimelineFact::AssistantChunk { text, .. } = record.fact {
                    if text == ADMITTED {
                        fs::write(cwd.join("delegate-now"), []).unwrap();
                    }
                    if text == "History projection checked" {
                        fs::write(cwd.join("history-projection-now"), []).unwrap();
                    }
                    result_seen |= text == RECEIVED;
                }
            }
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed,
                        ..
                    })),
                ..
            } if result_seen || live.is_some() => {
                assert_eq!(confirmed, settled);
                settlements += 1;
                if live.is_none() || settlements == 2 {
                    break;
                }
            }
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                        label,
                        review,
                        ..
                    })),
                ..
            } if live.is_none() => {
                assert_eq!(label, "Historical tool data (application permission)");
                let review = review.expect("missing application history review");
                let field = review
                    .fields
                    .iter()
                    .find(|item| item.label == "Field")
                    .unwrap();
                assert_eq!(
                    field.value,
                    if history_approvals == 0 {
                        "result"
                    } else {
                        "arguments"
                    }
                );
                assert!(!serde_json::to_string(&review).unwrap().contains("PRIVATE_"));
                history_approvals += 1;
                if !settled && field.value == "arguments" {
                    let mut observer = join(&endpoint, &conversation, snapshot_cursor()).await;
                    let ServerMessage::Attached { control, .. } = next(&mut observer).await else {
                        panic!("missing observer")
                    };
                    assert!(!control.controller);
                    act(
                        &mut observer,
                        control.generation,
                        1,
                        Some(review.key.binding),
                        e_runtime::shared_session::Action::DecideApproval {
                            key: review.key,
                            decision: ApprovalDecision::Approve,
                        },
                    )
                    .await;
                    loop {
                        if let ServerMessage::Reply { id: 1, error } = next(&mut observer).await {
                            assert!(error.unwrap().contains("Observer"));
                            break;
                        }
                    }
                    observer
                        .send(&ClientMessage::TakeControl {
                            generation: control.generation,
                            id: 2,
                        })
                        .await
                        .unwrap();
                    while !matches!(
                        next(&mut observer).await,
                        ServerMessage::Reply { id: 2, error: None }
                    ) {}
                    continue;
                }
                let decision = if settled {
                    ApprovalDecision::Approve
                } else {
                    ApprovalDecision::Deny
                };
                let mut stale = review.key.clone();
                stale.request_id.push('x');
                let id = 10 + history_approvals * 2;
                act(
                    &mut client,
                    control.generation,
                    id,
                    Some(stale.binding),
                    e_runtime::shared_session::Action::DecideApproval {
                        key: stale,
                        decision,
                    },
                )
                .await;
                loop {
                    if let ServerMessage::Reply { id: request, error } = next(&mut client).await {
                        assert_eq!(request, id);
                        assert!(error.unwrap().contains("no longer pending"));
                        break;
                    }
                }
                act(
                    &mut client,
                    control.generation,
                    id + 1,
                    Some(review.key.binding),
                    e_runtime::shared_session::Action::DecideApproval {
                        key: review.key,
                        decision,
                    },
                )
                .await;
            }
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                        label,
                        review,
                        ..
                    })),
                ..
            } if live.is_some() => {
                let review = review.expect("unreviewable live MCP approval");
                assert_eq!(approvals, 0, "more than one approval: {label}");
                assert!(
                    label.contains("e_delegate")
                        && review
                            .fields
                            .iter()
                            .any(|field| field.value.contains("AGY_CHILD_TEST_OK")),
                    "unexpected approval: {label}"
                );
                approvals += 1;
                let binding = review.key.binding;
                act(
                    &mut client,
                    control.generation,
                    2,
                    Some(binding),
                    e_runtime::shared_session::Action::DecideApproval {
                        key: review.key,
                        decision: ApprovalDecision::Approve,
                    },
                )
                .await;
            }
            _ => {}
        }
    }
    if live.is_none() {
        assert_eq!(
            history_approvals, 2,
            "both fields require a separate review"
        );
    }
    let tasks = Store::read_task_list(
        endpoint.state_dir().to_owned(),
        ConversationId::parse(&conversation).unwrap(),
    )
    .await
    .unwrap();
    let delivery_state = if settled {
        TaskDeliveryState::Consumed
    } else {
        TaskDeliveryState::Unreconciled
    };
    let expected = if live.is_some() {
        "AGY_CHILD_TEST_OK"
    } else {
        ANSWER
    };
    assert!(
        matches!(tasks.as_slice(), [task]
        if task.child_state == TaskChildState::Completed
            && task.delivery_state == delivery_state
            && task.result_summary.as_deref().is_some_and(|text| text.trim() == expected)),
        "{tasks:?}"
    );
    server.kill().await.unwrap();
    if live.is_some() {
        println!("Live agy parent and child through e-server: managed result confirmed");
    }
}

struct Mcp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Mcp {
    fn open(descriptor: &Value) -> Self {
        let mut cmd = Command::new(descriptor["command"].as_str().unwrap());
        for arg in descriptor["args"].as_array().unwrap() {
            cmd.arg(arg.as_str().unwrap());
        }
        for row in descriptor["env"].as_array().unwrap() {
            cmd.env(
                row["name"].as_str().unwrap(),
                row["value"].as_str().unwrap(),
            );
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut mcp = Self {
            child,
            input,
            output,
        };
        assert_eq!(
            mcp.rpc(1, "initialize", json!({"protocolVersion":"2025-03-26"}))["protocolVersion"],
            "2025-03-26"
        );
        let list = mcp.rpc(2, "tools/list", json!({}));
        let delegate = list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "e_delegate")
            .unwrap();
        let agents = delegate["inputSchema"]["properties"]["agent"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(agents.iter().any(|agent| agent == "dsh"), cfg!(windows));
        mcp
    }

    fn rpc(&mut self, id: u64, method: &str, params: Value) -> Value {
        let packet = json!({"jsonrpc":"2.0", "id":id,"method":method,"params":params});
        writeln!(self.input, "{packet}").unwrap();
        let mut line = String::new();
        assert_ne!(self.output.read_line(&mut line).unwrap(), 0);
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }

    fn delegate(&mut self, id: u64) -> Value {
        self.rpc(
            id,
            "tools/call",
            json!({"name":"e_delegate", "arguments":{"agent":"antigravity", "prompt":BRIEF}}),
        )
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) fn fixture(cwd: &str) {
    std::panic::set_hook(Box::new(|panic| {
        let _ = fs::write("fixture-error", panic.to_string());
    }));
    assert!(!std::env::args().any(|arg| arg == "--dangerously-skip-permissions"));
    if let Some(agy) = std::env::var_os("E_TEST_MANAGED_AGY_LAUNCHER") {
        let home = tempfile::tempdir_in(cwd).unwrap();
        let status = Command::new(agy)
            .args(["acp", "--disable-telemetry", "--gemini-dir"])
            .arg(home.path())
            .args(["--app-data-dir", "antigravity-acp"])
            .env_remove("GOOGLE_APPLICATION_CREDENTIALS")
            .env_remove("GEMINI_API_KEY")
            .env_remove("GOOGLE_API_KEY")
            .env_remove("ANTIGRAVITY_API_KEY")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let mut authenticated = false;
    let mut mcp = None;
    let mut received = false;
    for line in io::stdin().lock().lines() {
        let packet: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &packet["id"];
        let p = &packet["params"];
        match packet["method"].as_str().unwrap() {
            "initialize" => super::reply(
                id,
                json!({"protocolVersion":1,
                "authMethods":[{"id":"oauth-personal"}], "agentCapabilities":{
                    "sessionCapabilities":{"close":{}}, "_meta":{"antigravity":{"systemPrompt":{"append":true}}}
                }}),
            ),
            "authenticate" => {
                assert_eq!(p["methodId"], "oauth-personal");
                authenticated = true;
                super::reply(id, json!({}));
            }
            "session/new" => {
                assert!(authenticated);
                let servers = p["mcpServers"].as_array().unwrap();
                let guidance = p["_meta"]["antigravity"]["systemPrompt"]["append"]
                    .as_str()
                    .unwrap_or_default();
                assert_eq!(guidance.contains("!["), !servers.is_empty());
                assert_eq!(guidance.contains("echart"), !servers.is_empty());
                if !servers.is_empty() {
                    assert_eq!(servers.len(), 1);
                    assert!(guidance.contains("`e_delegate`"));
                    mcp = Some(Mcp::open(&servers[0]));
                }
                super::reply(id, json!({"sessionId":"fixture-session","cwd":cwd}));
            }
            "session/prompt" => {
                assert_eq!(p["sessionId"], "fixture-session");
                let text = p["prompt"][0]["text"].as_str().unwrap();
                let chunk = |text| {
                    super::update(
                        json!({"sessionUpdate":"agent_message_chunk", "content":{"type":"text","text":text}}),
                    )
                };
                if mcp.is_none() {
                    if text.contains(BRIEF) {
                        wait_for("complete-child");
                        if !std::path::Path::new("unsettled-result").exists() {
                            super::shared::ask_question(
                                "child-question",
                                "Which scope should the task use?",
                                json!(["Use child scope"]),
                            );
                            super::reply(id, json!({"stopReason":"end_turn"}));
                            continue;
                        }
                    } else {
                        assert_eq!(text, "Answers to your questions:\n1. Which scope should the task use?: Use child scope\n");
                    }
                    chunk(ANSWER);
                } else if text == INPUT {
                    let mcp = mcp.as_mut().unwrap();
                    let denied = mcp.delegate(3);
                    assert_eq!(denied["isError"], true);
                    assert!(denied["content"][0]["text"]
                        .as_str()
                        .unwrap()
                        .contains("active parent run"));
                    let search = json!({"name":"e_history_search","arguments":{"kind":"user","keyword":INPUT}});
                    let denied = mcp.rpc(5, "tools/call", search.clone());
                    assert_eq!(denied["isError"], true);
                    assert!(denied["content"][0]["text"]
                        .as_str()
                        .unwrap()
                        .contains("active parent run"));
                    super::update(
                        json!({"sessionUpdate":"tool_call","toolCallId":"private-source","kind":"execute","status":"in_progress","rawInput":{"data":SNAPSHOT_ARGUMENT,"shell":"/bin/bash","command":"echo ignored # token PRIVATE_COMMAND"}}),
                    );
                    super::update(
                        json!({"sessionUpdate":"tool_call_update","toolCallId":"private-source","status":"failed","rawOutput":SNAPSHOT_OUTPUT}),
                    );
                    chunk(ADMITTED);
                    wait_for("delegate-now");
                    let response = mcp.rpc(6, "tools/call", search);
                    assert_eq!(response["isError"], false, "{response}");
                    let payload: Value =
                        serde_json::from_str(response["content"][0]["text"].as_str().unwrap())
                            .unwrap();
                    let [record] = payload["records"].as_array().unwrap().as_slice() else {
                        panic!("expected admitted input ID");
                    };
                    let response = mcp.rpc(
                        7,
                        "tools/call",
                        json!({"name":"e_history_read","arguments":{"id":record["id"]}}),
                    );
                    assert_eq!(response["isError"], false, "{response}");
                    let payload: Value =
                        serde_json::from_str(response["content"][0]["text"].as_str().unwrap())
                            .unwrap();
                    assert_eq!(payload["message"]["text"], INPUT);
                    let tools = |mcp: &mut Mcp, id| {
                        mcp.rpc(
                            id,
                            "tools/call",
                            json!({"name":"e_history_search","arguments":{"kind":"tool_summary"}}),
                        )
                    };
                    let read = |mcp: &mut Mcp, id, args| {
                        mcp.rpc(
                            id,
                            "tools/call",
                            json!({"name":"e_history_read","arguments":args}),
                        )
                    };
                    let body = |reply: Value| -> Value {
                        assert_eq!(reply["isError"], false, "{reply}");
                        serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap()
                    };
                    let caps = body(mcp.rpc(
                        80,
                        "tools/call",
                        json!({"name":"e_tool_help","arguments":{"name":"e_spawn_session"}}),
                    ));
                    assert_eq!(caps["session_targets"], json!(["pi", "codex"]));
                    assert!(caps.get("commands").is_none());
                    let alias = body(mcp.rpc(
                        81,
                        "tools/call",
                        json!({"name":"resolve_model_alias","arguments":{"letter":"q"}}),
                    ));
                    assert_eq!(alias["model"], "test/fixture-model");
                    let launch = json!({"name":"e_spawn_session","arguments":{"workspace":".","prompt":"independent","model":"q"}});
                    let session = body(mcp.rpc(82, "tools/call", launch.clone()));
                    assert_eq!(session["submitted"], true);
                    assert_eq!(session, body(mcp.rpc(82, "tools/call", launch)));
                    let found = body(tools(mcp, 20));
                    let [source] = found["records"].as_array().unwrap().as_slice() else {
                        panic!("expected one source snapshot");
                    };
                    let record = &source["id"];
                    assert_eq!(source["operation"], "command");
                    assert_eq!(source["shell"], "bash");
                    assert_eq!(source["status"], "failed");
                    assert!(!found.to_string().contains("PRIVATE_"));
                    assert!(source.get("text").is_none());
                    for (request, shell) in [(29, "bash"), (30, "pwsh"), (31, "unknown")] {
                        let found = body(mcp.rpc(request, "tools/call", json!({
                            "name":"e_history_search","arguments":{"kind":"tool_summary","operation":"command","shell":shell,"status":"failed","limit":1}
                        })));
                        let rows = found["records"].as_array().unwrap();
                        if shell == "bash" {
                            assert_eq!(rows.as_slice(), std::slice::from_ref(source));
                        } else {
                            assert!(rows.is_empty(), "shell filter matched {shell}: {found}");
                        }
                    }
                    let result = body(read(
                        mcp,
                        21,
                        json!({"id":record,"field":"result","bytes":4}),
                    ));
                    if std::path::Path::new("unsettled-result").exists() {
                        assert_eq!(result["result"], json!({"status":"denied"}));
                    } else {
                        assert_eq!(result["result"]["text"], "雪");
                        assert_eq!(result["result"]["next_offset"], 3);
                        let grant = &result["result"]["grant"];
                        assert_eq!(
                            read(
                                mcp,
                                22,
                                json!({"id":record,"field":"arguments","offset":3,"grant":grant})
                            )["isError"],
                            true
                        );
                        assert_eq!(
                            read(
                                mcp,
                                23,
                                json!({"id":record,"field":"result","offset":4,"grant":grant})
                            )["isError"],
                            true
                        );
                        let tail = body(read(
                            mcp,
                            24,
                            json!({"id":record,"field":"result","offset":3,"grant":grant}),
                        ));
                        assert_eq!(tail["result"]["text"], &SNAPSHOT_OUTPUT[3..]);
                        assert!(tail["result"]["next_offset"].is_null());
                        assert!(tail["result"].get("grant").is_none());
                        assert_eq!(
                            read(
                                mcp,
                                25,
                                json!({"id":record,"field":"result","offset":3,"grant":grant})
                            )["isError"],
                            true
                        );
                    }
                    let retry = body(read(mcp, 26, json!({"id":record,"field":"result"})));
                    assert_eq!(retry["result"]["status"], "permission_spent");
                    let args = body(read(mcp, 27, json!({"id":record,"field":"arguments"})));
                    if std::path::Path::new("unsettled-result").exists() {
                        assert_eq!(args["arguments"], json!({"status":"expired"}));
                    } else {
                        assert_eq!(
                            serde_json::from_str::<Value>(
                                args["arguments"]["text"].as_str().unwrap()
                            )
                            .unwrap(),
                            json!({"data":SNAPSHOT_ARGUMENT,"shell":"/bin/bash","command":"echo ignored # token PRIVATE_COMMAND"})
                        );
                    }
                    super::update(
                        json!({"sessionUpdate":"tool_call","toolCallId":"history-source","name":"mcp_e_agent_e_history_read","kind":"other","status":"in_progress","rawInput":{"record":record}}),
                    );
                    super::update(
                        json!({"sessionUpdate":"tool_call_update","toolCallId":"history-source","status":"completed","rawOutput":result}),
                    );
                    chunk("History projection checked");
                    wait_for("history-projection-now");
                    assert_eq!(
                        body(tools(mcp, 28))["records"].as_array().unwrap().len(),
                        1,
                        "history retrieval was recursively stored"
                    );
                    let first = mcp.delegate(4);
                    let task_id = |reply: Value| {
                        assert_eq!(reply["isError"], false, "{reply}");
                        let payload: Value =
                            serde_json::from_str(reply["content"][0]["text"].as_str().unwrap())
                                .unwrap();
                        payload["task_id"].as_str().unwrap().to_owned()
                    };
                    assert_eq!(task_id(mcp.delegate(4)), task_id(first));
                } else {
                    assert!(!std::mem::replace(&mut received, true));
                    assert!(text.contains("<e_task_result>") && text.contains(ANSWER));
                    chunk(RECEIVED);
                    if std::path::Path::new("unsettled-result").exists() {
                        super::update(
                            json!({"sessionUpdate":"tool_call","toolCallId":"outstanding","title":"Pending native work","kind":"other","status":"in_progress"}),
                        );
                    }
                }
                super::reply(id, json!({"stopReason":"end_turn"}));
            }
            "session/close" => super::reply(id, json!({})),
            method => panic!("unexpected ACP method: {method}"),
        }
    }
}
