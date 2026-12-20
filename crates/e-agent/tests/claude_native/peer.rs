use std::{
    env, fs,
    io::{self, BufRead, Write},
    net::TcpListener,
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

pub(super) fn run(args: &[String]) {
    if args == ["--version"] {
        let version = env::var("CLAUDE_FIXTURE_VERSION").unwrap_or_else(|_| "2.1.185".into());
        println!("{version} (Claude Code)");
        return;
    }
    let session = args.windows(2).find(|p| p[0] == "--session-id").unwrap()[1].clone();
    let cwd = env::current_dir().unwrap();
    let scenario = cwd.file_name().unwrap().to_str().unwrap();
    if matches!(scenario, "read-only" | "wider-tools") {
        assert!(args.windows(2).any(|a| a == ["--tools", "Read,Glob,Grep"]));
        assert!(args.iter().any(|a| a == "--safe-mode"));
        assert!(args.iter().any(|a| a == "--strict-mcp-config"));
    }
    fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open("starts")
        .unwrap()
        .write_all(b"+\n")
        .unwrap();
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
    let mut turn = 0;
    let mut checks = 0;
    let mut delayed_echo = None;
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
                response(&msg["request_id"], json!({"models":[]}))
            }
            ("control_request", Some("get_context_usage")) => {
                response(&msg["request_id"], json!({"model":model}))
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
                assert_eq!(msg["response"]["subtype"], "success");
                let requested = msg["response"]["request_id"].as_str().unwrap();
                let grant = msg["response"]["response"]["behavior"] == "allow";
                match requested {
                    "unknown-consent" => assert!(!grant),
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
                if scenario == "claude" {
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
                if input.starts_with("reopened") || input.starts_with("return to Claude") {
                    assert!(input.len() > "reopened".len());
                }
                let version = if scenario == "version-mismatch" {
                    "2.1.197"
                } else {
                    "2.1.185"
                };
                emit(
                    json!({"type":"system", "subtype":"init", "claude_code_version":version, "model":model,
                    "cwd":cwd,"tools":if scenario == "read-only" { json!(["Read","Glob","Grep"]) } else { json!(["Read","Glob","Grep","Edit","Write"]) },"mcp_servers":[]}),
                );
                if scenario == "bad-frame" {
                    println!("{{\"type\":");
                    io::stdout().flush().unwrap();
                    continue;
                }
                if scenario == "process-loss" {
                    process::exit(2);
                }
                let mid = format!("msg_e_{turn}");
                let thinking = input == "continue after interrupt"
                    || matches!(scenario, "unknown-system" | "foreign-thinking");
                if thinking {
                    emit(json!({"type":"system","subtype":"status","status":null}));
                    stream(json!({"type":"message_start","message":{"id":mid}}));
                    stream(
                        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
                    );
                    let mut progress =
                        json!({"type":"system","subtype":"thinking_tokens","tokens":3});
                    match scenario {
                        "unknown-system" => progress["subtype"] = json!("unknown_progress"),
                        "foreign-thinking" => progress["session_id"] = json!("foreign-session"),
                        _ => {}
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
                        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":mid,"content":[{"type":"thinking","thinking":super::PRIVATE_THINKING,"signature":super::PRIVATE_THINKING}]}}),
                    );
                    stream(json!({"type":"content_block_stop","index":0}));
                } else {
                    stream(json!({"type":"message_start","message":{"id":mid}}));
                }
                let index = u64::from(thinking);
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
                if input.starts_with("review ") {
                    let input =
                        json!({"file_path":cwd.join("owned.txt"),"content":"synthetic edit"});
                    let tool = format!("tool_{turn}");
                    emit(
                        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":mid,"content":[{"type":"tool_use","id":tool,"name":"Write","input":input}]}}),
                    );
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
                }
            }
            _ => panic!("unexpected adapter request"),
        }
    }
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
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
