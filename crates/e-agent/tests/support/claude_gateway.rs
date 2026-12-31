use serde_json::{json, Value};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::process::Command;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinSet,
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(25);
pub const MODEL: &str = "claude-sonnet-4-6";
pub const SECOND_MODEL: &str = "claude-sonnet-4-5";
pub const CUSTOM_MODEL: &str = "fixture-pro";

pub fn isolated(executable: &Path, root: &Path) -> Command {
    let mut command = Command::new(executable);
    command
        .env_clear()
        .current_dir(root)
        .kill_on_drop(true)
        .stdin(Stdio::null());
    for key in [
        "SYSTEMROOT",
        "WINDIR",
        "SYSTEMDRIVE",
        "PATH",
        "PATHEXT",
        "COMSPEC",
        "NUMBER_OF_PROCESSORS",
    ] {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    for (key, name) in [
        ("HOME", "home"),
        ("USERPROFILE", "home"),
        ("CLAUDE_CONFIG_DIR", "claude"),
        ("EAGENT_CONFIG_DIR", "config"),
        ("LOCALAPPDATA", "local"),
        ("APPDATA", "roaming"),
        ("TEMP", "temp"),
        ("TMP", "temp"),
    ] {
        let path = root.join(name);
        fs::create_dir_all(&path).unwrap();
        command.env(key, path);
    }
    command
}

pub fn copy_binary(binary: &Path, root: &Path) -> PathBuf {
    // Do not run under Cargo's Windows development-data marker.
    let copy = root.join(binary.file_name().unwrap());
    if !copy.exists() {
        fs::copy(binary, &copy).unwrap();
    }
    copy
}

pub struct Gateway {
    pub write: Arc<PathBuf>,
    pub requests: mpsc::Receiver<(u64, bool)>,
    pub tasks: JoinSet<()>,
    url: String,
}

impl Gateway {
    pub async fn start(cwd: &Path) -> Self {
        let gateway = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", gateway.local_addr().unwrap());
        let write = Arc::new(cwd.join("native-review.txt"));
        let (observed, requests) = mpsc::channel(32);
        let mut tasks = JoinSet::new();
        let path = write.clone();
        tasks.spawn(async move {
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                Some(joined) = connections.join_next(), if !connections.is_empty() => { joined.unwrap(); }
                socket = gateway.accept() => {
                    let (socket, _) = socket.unwrap();
                    let (observed, path) = (observed.clone(), path.clone());
                    connections.spawn(async move {
                        let _ = timeout(WAIT, respond(socket, observed, path)).await;
                    });
                }
            }
        }
    });
        Self {
            write,
            requests,
            tasks,
            url,
        }
    }
    pub fn configure(&self, command: &mut Command) {
        let url = &self.url;
        command
            .env("ANTHROPIC_BASE_URL", url)
            .env("ANTHROPIC_MODEL", MODEL)
            .env("HTTP_PROXY", url)
            .env("HTTPS_PROXY", url)
            .env("NO_PROXY", "127.0.0.1")
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
    }
}

fn tool_result(block: &Value) -> Value {
    assert_ne!(
        block["is_error"], true,
        "failed tool {}",
        block["tool_use_id"]
    );
    let content = &block["content"];
    let body = content
        .as_str()
        .or_else(|| content[0]["text"].as_str())
        .unwrap();
    serde_json::from_str(body).expect("expected structured tool result")
}

/// The HTTP fixture is reached by the real CLI, not by the e-server adapter.
async fn respond(
    mut socket: TcpStream,
    observed: mpsc::Sender<(u64, bool)>,
    path: Arc<PathBuf>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(&mut socket);
    let mut first = String::new();
    reader.read_line(&mut first).await?;
    let mut content_length = 0;
    let mut long_context = false;
    for _ in 0..96 {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        if line == "\r\n" {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case("content-length") {
            content_length = value.trim().parse::<usize>().unwrap();
        } else if name.eq_ignore_ascii_case("anthropic-beta") {
            long_context = value
                .split(',')
                .any(|beta| beta.trim() == "context-1m-2025-08-07");
        }
    }
    assert!(content_length < 2 * 1024 * 1024);
    let mut data = vec![0; content_length];
    if content_length > 0 {
        reader.read_exact(&mut data).await?;
    }
    let route = first.split_whitespace().nth(1).unwrap_or_default();
    if route.starts_with("/v1/messages/count_tokens") {
        return socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 18\r\nConnection: close\r\n\r\n{\"input_tokens\":8}").await;
    }
    if !route.starts_with("/v1/messages") {
        return socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
    }
    let request: Value = serde_json::from_slice(&data).unwrap();
    assert!(!request["system"]
        .to_string()
        .contains("synthetic repository marker"));
    let messages = request["messages"].as_array().unwrap();
    let previous = messages
        .iter()
        .any(|message| message["role"] == "assistant");
    let last = &messages
        .iter()
        .rev()
        .find(|message| message["role"] == "user")
        .unwrap()["content"];
    let text = last.to_string();
    let mut application = None;
    let result = last
        .as_array()
        .and_then(|blocks| blocks.iter().find(|b| b["type"] == "tool_result"));
    let delegation = || {
        let block = messages
            .iter()
            .rev()
            .filter_map(|m| m["content"].as_array())
            .flatten()
            .find(|b| b["tool_use_id"] == "toolu_finish" || b["tool_use_id"] == "toolu_hold")
            .expect("parent must retain the delegation result");
        tool_result(block)
    };
    let step = if text.contains("loopback isolated side") || text.contains("loopback disabled MCP")
    {
        assert!(request["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| !t["name"].as_str().unwrap().starts_with("mcp__")));
        assert!(!request["system"].to_string().contains("e_history_search"));
        if text.contains("loopback isolated side") {
            14
        } else {
            15
        }
    } else if text.contains("loopback delegate completion") {
        application = Some((
            "toolu_finish",
            "mcp__e-agent__e_delegate",
            json!({"agent":"dsh","label":"Finish","prompt":"finish synthetic child"}),
        ));
        16
    } else if text.contains("loopback delegate cancellation") {
        application = Some((
            "toolu_hold",
            "mcp__e-agent__e_delegate",
            json!({"agent":"dsh","label":"Hold","prompt":"hold synthetic child"}),
        ));
        19
    } else if text.contains("<e_task_result>") {
        assert_eq!(text.matches("<e_task_result>").count(), 1);
        let callback = last
            .as_str()
            .or_else(|| {
                last.as_array()?
                    .iter()
                    .filter_map(|b| b["text"].as_str())
                    .find(|s| s.contains("<e_task_result>"))
            })
            .unwrap();
        let (_, payload) = callback.split_once("<e_task_result>").unwrap();
        let (payload, _) = payload.split_once("</e_task_result>").unwrap();
        let task: Value = serde_json::from_str(payload).unwrap();
        assert_eq!(task["task_id"], delegation()["task_id"]);
        assert_eq!(task["agent"], "dsh");
        match task["status"].as_str().unwrap() {
            "Completed" => {
                assert_eq!(task["result"], "synthetic child answer");
                18
            }
            "Cancelled" => 23,
            other => panic!("unexpected child outcome: {other}"),
        }
    } else if text.contains("loopback application tools") {
        assert!(request["system"].to_string().contains("e_history_search"));
        assert!(!request.to_string().contains("EAGENT_MCP_STDIO"));
        application = Some((
            "toolu_denied",
            "mcp__e-agent__e_tool_help",
            json!({"name":"e_spawn_session"}),
        ));
        8
    } else if let Some(block) = result
        .filter(|b| b["tool_use_id"] != "toolu_e_native" && b["tool_use_id"] != "toolu_e_image")
    {
        let id = block["tool_use_id"].as_str().unwrap();
        if id == "toolu_unavailable" {
            assert_eq!(block["is_error"], true);
            26
        } else if id == "toolu_denied" {
            assert_eq!(block["is_error"], true);
            application = Some((
                "toolu_help",
                "mcp__e-agent__e_tool_help",
                json!({"name":"e_spawn_session"}),
            ));
            9
        } else {
            let value = tool_result(block);
            match id {
                "toolu_finish" | "toolu_hold" => {
                    assert!(value["task_id"].is_string());
                    assert_eq!(value["agent"], "dsh");
                    assert_eq!(value["status"], "running");
                    if id == "toolu_finish" {
                        17
                    } else {
                        application = Some((
                            "toolu_status",
                            "mcp__e-agent__e_task_status",
                            json!({"task_id":value["task_id"]}),
                        ));
                        20
                    }
                }
                "toolu_status" => {
                    assert_eq!(value["task_id"], delegation()["task_id"]);
                    assert_eq!(value["status"], "running");
                    application = Some((
                        "toolu_cancel",
                        "mcp__e-agent__e_task_cancel",
                        json!({"task_id":value["task_id"]}),
                    ));
                    21
                }
                "toolu_cancel" => {
                    assert_eq!(value["task_id"], delegation()["task_id"]);
                    assert_eq!(value["status"], "cancellation_requested");
                    22
                }
                "toolu_help" => {
                    assert_eq!(value["session_targets"], json!(["pi", "codex"]));
                    assert!(value.get("commands").is_none());
                    application = Some((
                        "toolu_search",
                        "mcp__e-agent__e_history_search",
                        json!({"kind":"user","keyword":"loopback keep prior turn"}),
                    ));
                    10
                }
                "toolu_search" => {
                    let record = &value["records"][0];
                    assert!(!record.is_null() && record.get("body").is_none());
                    application = Some((
                        "toolu_read",
                        "mcp__e-agent__e_history_read",
                        json!({"id":record["id"],"bytes":8}),
                    ));
                    11
                }
                "toolu_read" => {
                    assert_eq!(value["message"]["text"], "loopback");
                    let read = messages
                        .iter()
                        .filter_map(|m| m["content"].as_array())
                        .flatten()
                        .find(|b| b["id"] == "toolu_read")
                        .unwrap();
                    application = Some((
                        "toolu_page",
                        "mcp__e-agent__e_history_read",
                        json!({"id":read["input"]["id"],"offset":value["message"]["next_offset"]}),
                    ));
                    12
                }
                "toolu_page" => {
                    assert_eq!(value["message"]["text"], " keep prior turn");
                    13
                }
                _ => panic!("unknown application tool result"),
            }
        }
    } else if text.contains("loopback native review") {
        if text.contains("review [#1]") {
            assert!(text.contains("Attachments:") && text.contains("attachment-"));
            assert!(!text.contains("desktop paste sentinel"));
        }
        1
    } else if text.contains("toolu_e_native") {
        2
    } else if text.contains("loopback keep prior turn") {
        3
    } else if text.contains("loopback interrupt now") {
        4
    } else if text.contains("loopback continue successfully") {
        5
    } else if text.contains("loopback read host image") {
        if text.contains("paste") {
            let uploaded = usize::from(text.contains("with paste [#8]"));
            assert!(!text.contains("before edit"));
            assert!(text.contains(r#"Attachments:\n[#2] \"example.txt\""#));
            assert_eq!(text.matches("Attachments:").count(), 1 + uploaded);
            assert_eq!(text.matches(r"Attachments:\n[#8] ").count(), uploaded);
            assert_eq!(text.matches("attachment-").count(), uploaded);
        }
        6
    } else if text.contains("toolu_e_image") {
        assert!(text.contains("image/png"), "CLI did not read the PNG");
        7
    } else if text.contains("loopback custom cold") {
        assert!(long_context);
        assert_eq!(request["output_config"]["effort"], "low");
        24
    } else if text.contains("loopback custom effort") {
        assert!(long_context);
        assert_eq!(request["output_config"]["effort"], "high");
        25
    } else if text.contains("loopback custom switch") {
        assert!(!long_context);
        assert_eq!(request["output_config"]["effort"], "medium");
        assert!(request["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "Bash"));
        27
    } else {
        panic!("unexpected or unauthenticated native model call");
    };
    let model = match step {
        1 | 2 => MODEL,
        24..=27 => CUSTOM_MODEL,
        _ => SECOND_MODEL,
    };
    assert_eq!(request["model"], model);
    observed.try_send((step, previous)).unwrap();
    socket
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )
        .await?;
    sse(&mut socket, "message_start", json!({"message":{"id":format!("msg_e_real_{step}"),"role":"assistant","type":"message",
        "model":model,"content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":8,"output_tokens":1}}})).await?;
    let text_index = u8::from(step == 26);
    if step == 26 {
        sse(
            &mut socket,
            "content_block_start",
            json!({"index":0,"content_block":{"type":"thinking","thinking":""}}),
        )
        .await?;
        sse(&mut socket, "content_block_delta", json!({"index":0,"delta":{"type":"thinking_delta","thinking":"synthetic-private-thinking"}})).await?;
        sse(&mut socket, "content_block_delta", json!({"index":0,"delta":{"type":"signature_delta","signature":"synthetic-private-thinking"}})).await?;
        sse(&mut socket, "content_block_stop", json!({"index":0})).await?;
    }
    if step == 27 {
        sse(&mut socket, "content_block_start", json!({"index":0,"content_block":{"type":"tool_use","id":"toolu_unavailable","name":"MissingFixtureTool","input":{}}})).await?;
        sse(
            &mut socket,
            "content_block_delta",
            json!({"index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}),
        )
        .await?;
    } else {
        sse(
            &mut socket,
            "content_block_start",
            json!({"index":text_index,"content_block":{"type":"text","text":""}}),
        )
        .await?;
        sse(
        &mut socket,
        "content_block_delta",
        json!({"index":text_index,"delta":{"type":"text_delta","text":format!("loopback output {step}")}}),
    )
    .await?;
    }
    if step == 4 {
        std::future::pending::<()>().await;
    }
    sse(
        &mut socket,
        "content_block_stop",
        json!({"index":text_index}),
    )
    .await?;
    let tool = application.is_some() || matches!(step, 1 | 6);
    if tool {
        let (id, name, input) = if let Some(call) = application {
            assert!(
                request["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|t| t["name"] == call.1),
                "missing {} at step {step}: {:?}",
                call.1,
                request["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| &t["name"])
                    .collect::<Vec<_>>()
            );
            call
        } else if step == 1 {
            (
                "toolu_e_native",
                "Write",
                json!({"file_path":*path,"content":"synthetic native write"}),
            )
        } else {
            (
                "toolu_e_image",
                "Read",
                json!({"file_path":path.with_extension("png")}),
            )
        };
        sse(
            &mut socket,
            "content_block_start",
            json!({"index":1,"content_block":{"type":"tool_use","id":id,"name":name,"input":{}}}),
        )
        .await?;
        sse(
            &mut socket,
            "content_block_delta",
            json!({"index":1,"delta":{"type":"input_json_delta","partial_json":input.to_string()}}),
        )
        .await?;
        sse(&mut socket, "content_block_stop", json!({"index":1})).await?;
    }
    sse(&mut socket, "message_delta", json!({"delta":{"stop_reason":if tool || step == 27 { "tool_use" } else { "end_turn" },"stop_sequence":null},"usage":{"output_tokens":9}})).await?;
    sse(&mut socket, "message_stop", json!({})).await
}

async fn sse(socket: &mut TcpStream, kind: &str, mut fields: Value) -> std::io::Result<()> {
    fields["type"] = json!(kind);
    socket
        .write_all(format!("event: {kind}\ndata: {fields}\n\n").as_bytes())
        .await
}
