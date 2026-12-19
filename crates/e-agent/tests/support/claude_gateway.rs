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
        let (observed, requests) = mpsc::channel(16);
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
    let text = messages.last().unwrap()["content"].to_string();
    let step = if text.contains("loopback native review") {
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
    } else {
        panic!("unexpected or unauthenticated native model call");
    };
    let model = if step <= 2 { MODEL } else { SECOND_MODEL };
    assert_eq!(request["model"], model);
    observed.send((step, previous)).await.unwrap();
    socket
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )
        .await?;
    sse(&mut socket, "message_start", json!({"message":{"id":format!("msg_e_real_{step}"),"role":"assistant","type":"message",
        "model":model,"content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":8,"output_tokens":1}}})).await?;
    sse(
        &mut socket,
        "content_block_start",
        json!({"index":0,"content_block":{"type":"text","text":""}}),
    )
    .await?;
    sse(
        &mut socket,
        "content_block_delta",
        json!({"index":0,"delta":{"type":"text_delta","text":format!("loopback output {step}")}}),
    )
    .await?;
    if step == 4 {
        std::future::pending::<()>().await;
    }
    sse(&mut socket, "content_block_stop", json!({"index":0})).await?;
    let tool = matches!(step, 1 | 6);
    if tool {
        let (id, name, input) = if step == 1 {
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
    sse(&mut socket, "message_delta", json!({"delta":{"stop_reason":if tool { "tool_use" } else { "end_turn" },"stop_sequence":null},"usage":{"output_tokens":9}})).await?;
    sse(&mut socket, "message_stop", json!({})).await
}

async fn sse(socket: &mut TcpStream, kind: &str, mut fields: Value) -> std::io::Result<()> {
    fields["type"] = json!(kind);
    socket
        .write_all(format!("event: {kind}\ndata: {fields}\n\n").as_bytes())
        .await
}
