use std::{
    env, fs,
    io::{self, BufRead, Write},
    net::TcpListener,
    path::Path,
    process::{self, Command, Stdio},
};

use serde_json::{json, Value};

pub(super) fn descendant() -> ! {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    fs::write("child-address", listener.local_addr().unwrap().to_string()).unwrap();
    loop {
        let _ = listener.accept();
    }
}

type Rpc<'a> = dyn Fn(u64, &str, Value) -> Value + 'a;

pub(super) fn run_with_tools(
    args: &[String],
    exercise: fn(&str, &Rpc<'_>),
    staged_peer: Option<fn(&str, &Path)>,
) {
    if args == ["--version"] {
        let version = env::var("CLAUDE_FIXTURE_VERSION").unwrap_or_else(|_| "2.1.185".into());
        println!("{version} (Claude Code)");
        return;
    }
    assert!(!args.iter().any(|arg| matches!(
        arg.split('=').next(),
        Some("--resume" | "--continue" | "-r" | "-c")
    )));
    let session = args.windows(2).find(|p| p[0] == "--session-id").unwrap()[1].clone();
    let cwd = env::current_dir().unwrap();
    let scenario = cwd.file_name().unwrap().to_str().unwrap();
    let ephemeral = args.iter().any(|arg| arg == "--no-session-persistence");
    assert_eq!(
        ephemeral,
        scenario.starts_with("dispatch-sdk") || args.iter().any(|arg| arg == "--tools")
    );
    if scenario.starts_with("dispatch-sdk") {
        return staged_peer.expect("staged Claude fixture was not installed")(&session, &cwd);
    }
    if matches!(scenario, "read-only" | "wider-tools") {
        assert!(args.windows(2).any(|a| a == ["--tools", "Read,Glob,Grep"]));
        assert!(args.iter().any(|a| a == "--safe-mode"));
        assert!(args.iter().any(|a| a == "--strict-mcp-config"));
    }
    writeln!(
        fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open("starts")
            .unwrap(),
        "{session}"
    )
    .unwrap();
    let launch_number =
        (scenario == "workspace").then(|| fs::read_to_string("starts").unwrap().lines().count());
    let child = (scenario == "workspace").then(|| {
        Command::new(env::current_exe().unwrap())
            .arg("--descendant")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    });
    let emit = |mut value: Value| {
        if matches!(
            value["type"].as_str(),
            Some("user" | "system" | "assistant" | "stream_event" | "result")
        ) && value.get("session_id").is_none()
        {
            value["session_id"] = json!(session);
        }
        println!("{value}");
        io::stdout().flush().unwrap();
    };
    let stream = |event: Value| {
        emit(json!({"type":"stream_event","parent_tool_use_id":null,"event":event}));
    };
    let response = |id: &Value, response: Value| {
        emit(
            json!({"type":"control_response", "response": {"subtype":"success", "request_id": id,"response":response}}),
        )
    };
    let result = |success: bool, terminal: &str| {
        emit(
            json!({"type":"result", "subtype":if success {"success"} else {"error_during_execution"},"is_error":!success,"terminal_reason":terminal}),
        )
    };
    let mut servers = if scenario == "workspace" {
        json!([{"name":"fixture","status":"connected"}])
    } else {
        json!([])
    };
    let mut mcp = None;
    let mut turn = 0;
    let mut checks = 0;
    let mut delayed_echo = None;
    let mut effort_requested = false;
    let mut model = if args.iter().any(|a| a == "--model=claude-fixture-2") {
        "claude-fixture-2".to_owned()
    } else {
        "claude-fixture-1".to_owned()
    };
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        let msg: Value = serde_json::from_str(&line).unwrap();
        match (
            msg["type"].as_str().unwrap(),
            msg["request"]["subtype"].as_str(),
        ) {
            ("control_request", Some("initialize")) => {
                emit(json!({"type":"keep_alive"}));
                emit(json!({"type":"unknown_notice"}));
                emit(json!({"type":"system","subtype":"unknown_progress"}));
                if scenario == "prompt-refresh" {
                    let text = msg["request"]["appendSystemPrompt"].as_str().unwrap();
                    if text.contains("REJECT_FIXTURE") {
                        return;
                    }
                    if text.contains("STALE_FIXTURE") {
                        fs::write("candidate-ready", []).unwrap();
                        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
                        while !cwd.join("release-candidate").exists() {
                            assert!(std::time::Instant::now() < until);
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                    } else if cwd.join("desktop-dispatch").exists() {
                        assert!(text
                            .ends_with("image template\n\nRECOVERED_FIXTURE\n\nDESKTOP_FIXTURE"));
                        assert!(!text.contains("chart template"));
                    } else {
                        let common = if !cwd.join("sends").exists() {
                            "FIRST_FIXTURE"
                        } else if cwd.join("release-candidate").exists() {
                            "RECOVERED_FIXTURE"
                        } else {
                            "LATEST_FIXTURE"
                        };
                        assert!(text.ends_with(&format!("{common}\n\nLOCAL_FIXTURE")));
                    }
                    assert_eq!(text.matches("_FIXTURE").count(), 2);
                }
                let init = if scenario == "wrong-effort" {
                    json!({"claude_code_version":"2.1.330", "session_state":"idle", "models":[{
                        "value":model, "resolvedModel":model, "supportsEffort":true,
                        "supportedEffortLevels":["low","high"]
                    }]})
                } else {
                    json!({"models":[]})
                };
                response(&msg["request_id"], init)
            }
            ("control_request", Some("mcp_status")) => {
                response(&msg["request_id"], json!({"mcpServers":servers}));
            }
            ("control_request", Some("mcp_set_servers")) => {
                assert!(!args.iter().any(|a| matches!(
                    a.as_str(),
                    "--strict-mcp-config" | "--safe-mode" | "--tools"
                )));
                assert!(mcp.is_none());
                if scenario == "refused-mcp" {
                    response(
                        &msg["request_id"],
                        json!({"added":[],"removed":[],"errors":{"e-agent":"foreign provider payload"}}),
                    );
                    continue;
                }
                let mut config = msg["request"]["servers"]["e-agent"].clone();
                let env = config.as_object_mut().unwrap().remove("env").unwrap();
                assert_eq!(config["args"], json!(["--internal-mcp-stdio"]));
                let mut helper = Command::new(config["command"].as_str().unwrap())
                    .arg("--internal-mcp-stdio")
                    .envs(
                        env.as_object()
                            .unwrap()
                            .iter()
                            .map(|(k, v)| (k, v.as_str().unwrap())),
                    )
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                let input = std::cell::RefCell::new(helper.stdin.take().unwrap());
                let output = std::cell::RefCell::new(
                    io::BufReader::new(helper.stdout.take().unwrap()).lines(),
                );
                let rpc = move |id: u64, method: &str, params: Value| {
                    writeln!(
                        input.borrow_mut(),
                        "{}",
                        json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
                    )
                    .unwrap();
                    let packet: Value =
                        serde_json::from_str(&output.borrow_mut().next().unwrap().unwrap())
                            .unwrap();
                    assert_eq!(packet["id"], id);
                    packet["result"].clone()
                };
                let info = rpc(1, "initialize", json!({"protocolVersion":"2025-06-18"}));
                let tools = rpc(2, "tools/list", json!({}));
                servers = json!([{"name":"e-agent","status":"connected","scope":"dynamic","serverInfo":info["serverInfo"],"config":config,"tools":tools["tools"]}]);
                if scenario == "workspace" {
                    servers
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"name":"fixture","status":"connected"}));
                }
                if scenario == "extra-mcp" {
                    servers[0]["tools"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"name":"e_command"}));
                }
                mcp = Some((helper, rpc));
                response(
                    &msg["request_id"],
                    json!({"added":["e-agent"],"removed":[],"errors":{}}),
                );
            }
            ("control_request", Some("get_context_usage")) => {
                response(&msg["request_id"], json!({"model":model}))
            }
            ("control_request", Some("apply_flag_settings")) if scenario == "wrong-effort" => {
                assert_eq!(msg["request"]["settings"], json!({"effortLevel":"low"}));
                effort_requested = true;
                response(&msg["request_id"], json!({}));
            }
            ("control_request", Some("get_settings")) if scenario == "wrong-effort" => {
                if effort_requested {
                    fs::write("effort-readback", []).unwrap();
                }
                response(
                    &msg["request_id"],
                    json!({"applied":{"model": model, "effort":"high"}}),
                );
            }
            ("control_request", Some("set_model")) => {
                model = msg["request"]["model"].as_str().unwrap().into();
                response(&msg["request_id"], json!({}));
            }
            ("control_request", Some("interrupt")) => {
                response(&msg["request_id"], json!({}));
                if let Some(echo) = delayed_echo.take() {
                    emit(echo);
                    result(false, "aborted_streaming");
                    continue;
                }
                fs::write("interrupt-ack", "acknowledged").unwrap();
                let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
                while !cwd.join("finish-interrupt").exists() {
                    assert!(
                        std::time::Instant::now() < until,
                        "test did not release interrupt"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                emit(json!({"type":"system", "subtype":"status", "status":null}));
                result(false, "aborted_streaming");
            }
            ("control_response", _) => {
                let requested = msg["response"]["request_id"].as_str().unwrap();
                let grant = msg["response"]["response"]["behavior"] == "allow";
                if requested != "unknown-consent" {
                    assert_eq!(msg["response"]["subtype"], "success");
                }
                match requested {
                    "unknown-consent" => {
                        assert_eq!(msg["response"]["subtype"], "error");
                        assert!(msg["response"]["error"].is_string() && !grant);
                    }
                    "Glob"
                    | "Bash"
                    | "Agent"
                    | "mcp__fixture__check"
                    | "UnfamiliarTool"
                    | "UnfamiliarChildTool"
                    | "AskUserQuestion" => {
                        assert_eq!(grant, requested != "AskUserQuestion");
                        if grant {
                            assert_eq!(
                                msg["response"]["response"]["updatedInput"],
                                json!({"pattern":"**/*","path":cwd.parent()})
                            );
                            assert!(msg["response"]["response"]
                                .get("updatedPermissions")
                                .is_none());
                        }
                        let parent = (requested == "UnfamiliarChildTool").then_some("launch-child");
                        emit(
                            json!({"type":"user","parent_tool_use_id":parent,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":format!("tool_{turn}"),"is_error":!grant,"content":"ok"}]}}),
                        );
                        if let Some(parent) = parent {
                            emit(
                                json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":parent,"content":"ok"}]}}),
                            );
                        }
                        result(true, "completed");
                    }
                    "review-1" | "review-2" | "review-3" => {
                        assert_eq!(grant, requested != "review-1");
                        assert!(msg["response"]["response"]
                            .get("updatedPermissions")
                            .is_none());
                        if grant {
                            let input = &msg["response"]["response"]["updatedInput"];
                            assert_eq!(input["content"], "synthetic edit");
                            fs::write("owned.txt", "synthetic edit").unwrap();
                        }
                        emit(
                            json!({"type":"user", "message":{"role":"user","content":[{"type":"tool_result","tool_use_id":format!("tool_{turn}"),"is_error":!grant,"content":"not a transcript body"}]}}),
                        );
                        result(true, "completed");
                    }
                    _ => panic!("unexpected permission reply"),
                }
                checks += 1;
                fs::write("permission-count", checks.to_string()).unwrap();
            }
            ("user", _) => {
                turn += 1;
                fs::OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open("sends")
                    .unwrap()
                    .write_all(b"+\n")
                    .unwrap();
                let input = msg["message"]["content"].as_str().unwrap();
                let callback = input.contains("<e_task_result>\n{");
                if scenario == "claude" && !callback {
                    assert_eq!(mcp.is_some(), !input.contains("private question"));
                    writeln!(
                        fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open("prompts")
                            .unwrap(),
                        "{}",
                        json!([session, input])
                    )
                    .unwrap();
                }
                if scenario == "prompt-refresh" {
                    assert!(!input.contains("_FIXTURE"));
                    if input.starts_with("continue after refresh") {
                        assert!(input.contains("review first"));
                    }
                }
                if turn == 1 && matches!(launch_number, Some(2 | 3)) {
                    let returning = launch_number == Some(3);
                    assert_eq!(
                        input.lines().next(),
                        Some(if returning {
                            "return to Claude"
                        } else {
                            "reopened"
                        })
                    );
                    assert_eq!(input.matches("<historical-reference>").count(), 1);
                    for marker in ["review second", "progress 2 and final"] {
                        assert_eq!(
                            input.matches(marker).count(),
                            1,
                            "missing or duplicated handoff marker: {marker}"
                        );
                    }
                    assert_eq!(
                        input.matches("ACP fixture destination").count(),
                        usize::from(returning),
                        "the return must include the intervening agent's final answer"
                    );
                }
                let version = if scenario == "version-mismatch" {
                    "2.1.197"
                } else {
                    "2.1.185"
                };
                let mut tools = vec!["Read".to_owned(), "Glob".into(), "Grep".into()];
                if scenario != "read-only" {
                    tools.extend([
                        "Edit".into(),
                        "Write".into(),
                        "Bash".into(),
                        "Agent".into(),
                        "mcp__fixture__check".into(),
                    ]);
                }
                if let Some(list) = servers[0]["tools"].as_array() {
                    tools.extend(
                        list.iter()
                            .map(|t| format!("mcp__e-agent__{}", t["name"].as_str().unwrap())),
                    );
                }
                emit(
                    json!({"type":"system", "subtype":"init", "claude_code_version":version, "model":model,
                    "cwd":cwd,"tools":tools,"mcp_servers":servers}),
                );
                if scenario == "bad-frame" {
                    println!("{{\"type\":");
                    io::stdout().flush().unwrap();
                }
                if scenario == "process-loss" {
                    process::exit(2);
                }
                let mid = format!("msg_e_{turn}");
                let thinking =
                    input == "continue after interrupt" || scenario == "foreign-thinking";
                if thinking {
                    emit(json!({"type":"system","subtype":"status","status":null}));
                    emit(json!({"type":"system","subtype":"api_retry","attempt":1}));
                    stream(json!({"type":"message_start","message":{"id":mid}}));
                    stream(
                        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
                    );
                    let mut progress =
                        json!({"type":"system","subtype":"thinking_tokens","tokens":3});
                    if scenario == "foreign-thinking" {
                        progress["session_id"] = json!("foreign-session");
                    } else {
                        emit(json!({"type":"unknown_notice"}));
                        emit(json!({"type":"system","subtype":"unknown_progress"}));
                        stream(json!({"type":"unknown_event"}));
                    }
                    emit(progress);
                    stream(
                        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":super::PRIVATE_THINKING}}),
                    );
                    emit(json!({"type":"system","subtype":"thinking_tokens","tokens":6}));
                    stream(
                        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":super::PRIVATE_THINKING}}),
                    );
                }
                let echo = json!({"type":"user", "isReplay":true, "parent_tool_use_id":null,
                    "uuid":if scenario == "wrong-echo" {json!("other")} else {msg["uuid"].clone()}, "message":msg["message"]});
                if input == "stop before echo" {
                    delayed_echo = Some(echo);
                    continue;
                }
                emit(echo);
                if input == "continue after interrupt" {
                    emit(
                        json!({"type":"rate_limit_event","session_id":session,"rate_limit_info":{"status":"allowed_warning"}}),
                    );
                }
                if scenario == "claude" && callback {
                    if input.contains("delegated answer") {
                        fs::write("callback", "received").unwrap();
                    } else {
                        assert!(input.to_lowercase().contains("cancelled"));
                        fs::write("cancelled", []).unwrap();
                    }
                } else if scenario == "claude"
                    && (input.contains("after compact") || input == "interrupt me")
                {
                    exercise(input, &mcp.as_ref().unwrap().1);
                }
                if scenario == "auth" {
                    emit(
                        json!({"type":"assistant", "error":"authentication_failed","message":{"content":[{"type":"text","text":"foreign provider payload"}]}}),
                    );
                    emit(
                        json!({"type":"result", "subtype":"success", "is_error":true, "api_error_status":401}),
                    );
                    continue;
                }
                if thinking {
                    emit(
                        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":mid,"content":[{"type":"thinking","thinking":super::PRIVATE_THINKING,"signature":super::PRIVATE_THINKING},{"type":"unknown_block","text":super::PRIVATE_THINKING}]}}),
                    );
                    stream(json!({"type":"content_block_stop","index":0}));
                } else {
                    stream(json!({"type":"message_start","message":{"id":mid}}));
                }
                let index = if thinking { 2 } else { 0 };
                stream(
                    json!({"type":"content_block_start","index":index,"content_block":{"type":"text","text":""}}),
                );
                let (parts, part, suffix) = if input == "long streamed answer" {
                    (17, "x".repeat(16 * 1024), " revised")
                } else {
                    (1, format!("progress {turn}"), " and final")
                };
                for _ in 0..parts {
                    stream(
                        json!({"type":"content_block_delta","index":index,"delta":{"type":"text_delta","text":part}}),
                    );
                }
                if input == "interrupt me" {
                    continue;
                }
                emit(
                    json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":mid,"content":[{"type":"text","text":part.repeat(parts) + suffix}]}}),
                );
                stream(json!({"type":"content_block_stop","index":index}));
                if scenario == "foreign-tool-result" {
                    emit(
                        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":mid,"content":[{"type":"tool_use","id":"tool_disabled","name":"Bash","input":{}}]}}),
                    );
                    emit(json!({"type":"user","parent_tool_use_id":null,
                        "message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"other","content":"foreign provider payload"}]}}));
                }
                if let Some(name) = input.strip_prefix("native permission ") {
                    let id = format!("tool_{turn}");
                    let args = if name == "AskUserQuestion" {
                        json!({"questions":[{"question":"Which option?","header":"Choice","options":[{"label":"First","description":"First option"},{"label":"Second","description":"Second option"}],"multiSelect":false}]})
                    } else {
                        json!({"pattern":"**/*","path":cwd.parent()})
                    };
                    let parent = (name == "UnfamiliarChildTool").then_some("launch-child");
                    if let Some(parent) = parent {
                        emit(
                            json!({"type":"assistant","message":{"id":mid,"content":[{"type":"tool_use","id":parent,"name":"Agent","input":{}}]}}),
                        );
                        stream(json!({"type":"message_stop"}));
                    }
                    emit(
                        json!({"type":"assistant","parent_tool_use_id":parent,"message":{"id":if parent.is_some() {format!("{mid}_child")} else {mid},"content":[{"type":"tool_use","id":id,"name":name,"input":args}]}}),
                    );
                    if parent.is_none() {
                        stream(json!({"type":"message_stop"}));
                    }
                    emit(
                        json!({"type":"control_request","request_id":name,"request":{"subtype":"can_use_tool","tool_use_id":id,"tool_name":name,"input":args,"blocked_path":cwd.parent()}}),
                    );
                } else if input.starts_with("review ") {
                    let relative = if turn == 1 {
                        "new/nested/owned.txt"
                    } else {
                        "owned.txt"
                    };
                    let mut input =
                        json!({"file_path":format!("./{relative}"),"content":"synthetic edit"});
                    let tool = format!("tool_{turn}");
                    emit(
                        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":mid,"content":[{"type":"tool_use","id":tool,"name":"Write","input":input}]}}),
                    );
                    input["file_path"] = json!(cwd.join(relative));
                    emit(json!({"type":"stream_event","event":{"type":"message_stop"}}));
                    if turn == 1 {
                        emit(
                            json!({"type":"control_request","request_id":"unknown-consent","request":{"subtype":"request_user_dialog"}}),
                        );
                    }
                    emit(
                        json!({"type":"control_request","request_id":format!("review-{turn}"),"request":{"subtype":"can_use_tool","tool_use_id":tool,"tool_name":"Write","input":input}}),
                    );
                } else {
                    emit(json!({"type":"stream_event","event":{"type":"message_stop"}}));
                    result(true, "completed");
                    if matches!(scenario, "wrong-echo" | "foreign-tool-result") {
                        // An ordered request fences the incomplete turn without breaking the pipe.
                        emit(
                            json!({"type":"control_request", "request_id":"unknown-consent", "request":{"subtype":"request_user_dialog"}}),
                        );
                    }
                }
            }
            _ => panic!("unexpected adapter request"),
        }
    }
    if let Some((mut helper, rpc)) = mcp {
        drop(rpc);
        let _ = helper.wait();
    }
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub(super) fn dsh_child() {
    let session = "fixture-dsh-child";
    let mut wire = io::stdin().lock().lines();
    while let Some(line) = wire.next() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let params = &msg["params"];
        let result = match msg["method"].as_str().unwrap() {
            "initialize" => json!({"protocolVersion":1,"agentCapabilities":{}}),
            "session/new" => {
                assert_eq!(params["mcpServers"], json!([]));
                json!({"sessionId":session,"cwd":env::current_dir().unwrap()})
            }
            "session/prompt" => {
                assert_eq!(params["sessionId"], session);
                let prompt = params["prompt"][0]["text"].as_str().unwrap();
                assert!(!params.to_string().contains("loopback keep prior turn"));
                if prompt.contains("hold synthetic child") {
                    fs::write("child-ready", []).unwrap();
                    let cancel: Value =
                        serde_json::from_str(&wire.next().unwrap().unwrap()).unwrap();
                    assert_eq!(cancel["method"], "session/cancel");
                    assert_eq!(cancel["params"]["sessionId"], session);
                    fs::write("child-cancelled", []).unwrap();
                    json!({"stopReason":"cancelled"})
                } else {
                    assert!(prompt.contains("finish synthetic child"));
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,
                        "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"synthetic child answer"}}}})
                    );
                    json!({"stopReason":"end_turn"})
                }
            }
            method => panic!("unexpected child request: {method}"),
        };
        println!(
            "{}",
            json!({"jsonrpc":"2.0","id":msg["id"],"result":result})
        );
        io::stdout().flush().unwrap();
    }
}

pub(super) fn acp() {
    let cwd = env::current_dir().unwrap();
    let session = "fixture-acp-destination";
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        let msg: Value = serde_json::from_str(&line).unwrap();
        let result = match msg["method"].as_str() {
            Some("initialize") => {
                json!({"protocolVersion":1,"agentCapabilities":{"_meta":{"antigravity":{"systemPrompt":{"append":true}}}}})
            }
            Some("session/new") => json!({"sessionId":session,"cwd":cwd}),
            Some("session/prompt") => {
                assert_eq!(msg["params"]["sessionId"], session);
                let prompt = msg["params"]["prompt"][0]["text"].as_str().unwrap();
                assert!(
                    prompt.starts_with("handoff from Claude")
                        && prompt.contains("<historical-reference>")
                );
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,
                    "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ACP fixture destination"}}}})
                );
                json!({"stopReason":"end_turn"})
            }
            _ => panic!("unexpected ACP fixture request"),
        };
        println!(
            "{}",
            json!({"jsonrpc":"2.0","id":msg["id"],"result":result})
        );
        io::stdout().flush().unwrap();
    }
}
