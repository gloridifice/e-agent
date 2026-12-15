use std::{path::Path, sync::Arc};

use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinSet,
    time::timeout,
};

use super::*;

const MODEL: &str = "claude-sonnet-4-6";
const SECOND_MODEL: &str = "claude-sonnet-4-5";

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

pub(super) async fn run(executable: &Path) {
    assert!(
        executable.is_absolute() && executable.is_file(),
        "pass the qualified native Claude Code executable"
    );
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cwd = root.join("workspace");
    fs::create_dir(&cwd).unwrap();
    fs::create_dir(cwd.join(".claude")).unwrap();
    fs::write(
        cwd.join(".claude/settings.json"),
        br#"{"permissions":{"defaultMode":"acceptEdits"}}"#,
    )
    .unwrap();
    fs::write(cwd.join("CLAUDE.md"), "synthetic repository marker").unwrap();
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let gateway = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", gateway.local_addr().unwrap());
    let write = Arc::new(cwd.join("native-review.txt"));
    let (observed, mut requests) = mpsc::channel(16);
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
    let with_gateway = || {
        let mut command = server(root, &endpoint);
        command
            .env("ANTHROPIC_BASE_URL", &url)
            .env("ANTHROPIC_MODEL", MODEL)
            .env("HTTP_PROXY", &url)
            .env("HTTPS_PROXY", &url)
            .env("NO_PROXY", "127.0.0.1")
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
        command
    };
    {
        let mut random = [0; 24];
        getrandom::fill(&mut random).unwrap();
        let placeholder: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let mut server_process = with_gateway()
            .env("ANTHROPIC_API_KEY", placeholder)
            .spawn()
            .unwrap();
        let connection = connect(&endpoint, &mut server_process).await;
        let mut client = Client::attach(connection, target(&cwd, executable.into(), None)).await;
        assert!(client.binding.is_none());
        assert!(requests.try_recv().is_err());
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
        let mut observations = Vec::new();
        while let Ok(observation) = requests.try_recv() {
            observations.push(observation);
        }
        assert_eq!(
            observations,
            [(1, false), (2, true), (3, true), (4, true), (5, true)]
        );
        drop(client);
        assert!(timeout(WAIT, server_process.wait())
            .await
            .unwrap()
            .unwrap()
            .success());
    }
    let mut server_process = with_gateway().spawn().unwrap();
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
    assert!(requests.try_recv().is_err());
    drop(client);
    server_process.kill().await.unwrap();
    tasks.shutdown().await;
    println!("Claude Code 2.1.185 + local e-server: loopback context, streaming, native write approval, interruption and isolated no-auth passed");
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
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse::<usize>().unwrap();
            }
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
        1
    } else if text.contains("toolu_e_native") {
        2
    } else if text.contains("loopback keep prior turn") {
        3
    } else if text.contains("loopback interrupt now") {
        4
    } else if text.contains("loopback continue successfully") {
        5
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
    if step == 1 {
        sse(&mut socket, "content_block_start", json!({"index":1,"content_block":{"type":"tool_use","id":"toolu_e_native","name":"Write","input":{}}})).await?;
        let input = json!({"file_path":*path,"content":"synthetic native write"});
        sse(
            &mut socket,
            "content_block_delta",
            json!({"index":1,"delta":{"type":"input_json_delta","partial_json":input.to_string()}}),
        )
        .await?;
        sse(&mut socket, "content_block_stop", json!({"index":1})).await?;
    }
    sse(&mut socket, "message_delta", json!({"delta":{"stop_reason":if step == 1 { "tool_use" } else { "end_turn" },"stop_sequence":null},"usage":{"output_tokens":9}})).await?;
    sse(&mut socket, "message_stop", json!({})).await
}

async fn sse(socket: &mut TcpStream, kind: &str, mut fields: Value) -> std::io::Result<()> {
    fields["type"] = json!(kind);
    socket
        .write_all(format!("event: {kind}\ndata: {fields}\n\n").as_bytes())
        .await
}
