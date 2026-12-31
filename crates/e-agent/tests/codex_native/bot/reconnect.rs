use super::*;
use e_runtime::{
    prompt::{Frontend, Section},
    session_client::{self, Advertisement, Intent, SessionClient},
};

fn desktop() -> Advertisement {
    Advertisement::Prompts(Frontend::Desktop, |settings| {
        let mut sections = vec![Section {
            id: "desktop.image".into(),
            text: "fixture".into(),
        }];
        if settings.chart {
            sections.push(Section {
                id: "desktop.chart".into(),
                text: "fixture".into(),
            });
        }
        Ok(sections)
    })
}

async fn drain_to(client: &mut SessionClient, done: impl Fn(&ServerMessage) -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let item = client.next().await.unwrap();
            let end = done(&item.message);
            client.commit(item.token).unwrap();
            if end {
                break;
            }
        }
    })
    .await
    .expect("missing fixture update");
}

fn lose_response(bridge: &Value, id: u32, args: &Value) {
    use std::io::Read;
    let address = bridge["url"]
        .as_str()
        .unwrap()
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix("/mcp")
        .unwrap();
    let mut socket = std::net::TcpStream::connect(address).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let auth = bridge["http_headers"]["Authorization"].as_str().unwrap();
    let body = json!({"jsonrpc":"2.0", "id":id, "method":"tools/call", "params":{"name":"e_bot","arguments":args}}).to_string();
    write!(socket, "POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: {auth}\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
    // The server has replied, but the caller never sees the business result.
    socket.read_exact(&mut [0]).unwrap();
}

async fn wait_marker(path: std::path::PathBuf) {
    tokio::task::spawn_blocking(move || wait_for_gate(path.to_str().unwrap()))
        .await
        .unwrap();
}

async fn logged(endpoint: &Endpoint, reason: &str) {
    let path = endpoint.state_dir().join("logs/bot-coordination.log");
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let log = fs::read_to_string(&path).unwrap_or_default();
            if log.contains(reason) {
                for private in [
                    "first-note",
                    "commit-once",
                    "expire-without-commit",
                    "pi-second",
                    "workspace",
                    "Bearer",
                ] {
                    assert!(!log.contains(private));
                }
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing Bot diagnostic: {reason}"));
}

pub(crate) async fn run() {
    scenario(BackendId::Codex).await;
    scenario(BackendId::Pi).await;
}

async fn scenario(backend: BackendId) {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    init_project(&cwd);
    for file in ["managed-fixture", "workspace-bot", "hold-admission"] {
        fs::write(cwd.join(file), []).unwrap();
    }
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let store = Store::open(Some(endpoint.state_dir().into()))
        .await
        .unwrap();
    let id = store
        .bot_request(Request::Create { cwd: cwd.clone() })
        .await
        .unwrap()
        .selected
        .unwrap();
    use e_runtime::project_memory::{
        Operation as MemoryOp, Request as MemoryRequest, Target as MemoryTarget,
    };
    let memory = |operation| MemoryRequest {
        target: MemoryTarget::Bot(id.clone()),
        operation,
    };
    store
        .project_memory(memory(Some(MemoryOp::Remember {
            text: "first-note".into(),
            pinned: true,
        })))
        .await
        .unwrap();
    store
        .bot_request(Request::Routes {
            routes: vec![Choice {
                route: Route {
                    backend: BackendId::Codex,
                    model: Some(ModelSelection {
                        provider: "test".into(),
                        model: "fixture-model".into(),
                        reasoning_effort: None,
                    }),
                },
                bot_decides: false,
                enabled: true,
                note: "fixture".into(),
            }],
        })
        .await
        .unwrap();
    let (mut server, ipc) = start_shared_server(&endpoint, &temp.path().join("service.log")).await;
    let target = || AttachTarget::Existing {
        conversation: id.clone(),
        cursor: None,
    };
    let (mut client, _) = session_client::attach(ipc, target(), desktop())
        .await
        .unwrap();
    if backend == BackendId::Pi {
        fs::write(cwd.join("bot-pi"), []).unwrap();
        client
            .request(Intent::Act(Action::Submit {
                text: "control reconnect".into(),
                route: Route {
                    backend,
                    model: None,
                },
                delivery: PromptDelivery::AfterTurn,
            }))
            .await
            .unwrap();
        wait_marker(cwd.join("disconnect-ready")).await;
        let (mut observer, attached) =
            session_client::attach(endpoint.connect().await.unwrap(), target(), desktop())
                .await
                .unwrap();
        assert!(!attached.control.controller);
        let point = client.resume_point();
        drop(client);
        logged(&endpoint, "controller_disconnected").await;
        fs::write(cwd.join("disconnect"), []).unwrap();
        logged(&endpoint, "bot_reconnecting").await;
        let (_resumed, attached) = point
            .reconnect(endpoint.connect().await.unwrap(), desktop())
            .await
            .unwrap();
        assert!(attached.control.controller);
        wait_marker(cwd.join("takeover-ready")).await;
        drain_to(&mut observer, |msg| {
            matches!(msg, ServerMessage::Update { update: Update::Control(c), .. }
                if !c.controller && c.generation == attached.control.generation)
        })
        .await;
        observer.request(Intent::TakeControl).await.unwrap();
        drain_to(
            &mut observer,
            |m| matches!(m, ServerMessage::Update {update:Update::Control(c), ..} if c.controller),
        )
        .await;
        fs::write(cwd.join("takeover"), []).unwrap();
        wait_marker(cwd.join("takeover-denied")).await;
        let facts = store.project_memory(memory(None)).await.unwrap();
        for (text, count) in [("pi-first", 1), ("pi-second", 1), ("pi-forbidden", 0)] {
            assert_eq!(facts.iter().filter(|fact| fact.text == text).count(), count);
        }
        logged(&endpoint, "bot_grant_revoked").await;
        server.kill().await.unwrap();
        println!("Pi companion: same-turn resume and explicit takeover denial passed");
        return;
    }
    client
        .request(Intent::Act(submit("coordinate", PromptDelivery::AfterTurn)))
        .await
        .unwrap();
    wait_marker(cwd.join("awaiting-admission")).await;
    let bridge: Value =
        serde_json::from_slice(&fs::read(cwd.join("managed-endpoint.json")).unwrap()).unwrap();
    let read = |n| {
        let bridge = bridge.clone();
        tokio::task::spawn_blocking(move || {
            tool(
                &bridge,
                n,
                "e_memory",
                json!({"operation":"recall","query":"first-note"}),
            )
        })
    };
    let expired = tool(
        &bridge,
        30,
        "e_memory",
        json!({"operation":"remember","text":"expire-without-commit"}),
    );
    assert!(
        !expired.0 && expired.1.to_string().contains("bot_admission_pending"),
        "{expired:?}"
    );
    let before = read(31);
    logged(&endpoint, "bot_admission_pending").await;
    tokio::time::sleep(Duration::from_millis(650)).await;
    assert!(!before.is_finished(), "exposed pre-admission refusal");
    fs::write(cwd.join("admit-bot"), []).unwrap();
    let (ok, result) = before.await.unwrap();
    assert!(ok && result["facts"][0]["text"] == "first-note", "{result}");
    drain_to(&mut client, |msg| {
        matches!(
            msg,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptAdmission { .. }
                )),
                ..
            }
        )
    })
    .await;
    let args = json!({"operation":"launch", "work":"commit-once", "agent":"codex",
        "provider":"test", "model":"fixture-model", "title":"Lost result", "prompt":"continue working"});
    lose_response(&bridge, 32, &args);
    let point = client.resume_point();
    drop(client);
    logged(&endpoint, "controller_disconnected").await;
    let paused = read(33);
    logged(&endpoint, "bot_reconnecting").await;
    assert!(!paused.is_finished(), "call did not wait for control");
    let (mut client, attached) = point
        .reconnect(endpoint.connect().await.unwrap(), desktop())
        .await
        .unwrap();
    assert!(attached.control.controller);
    let (ok, result) = paused.await.unwrap();
    assert!(ok, "{result}");
    let (ok, result) = tool(&bridge, 32, "e_bot", args);
    assert!(!ok && result.to_string().contains("Repeated"), "{result}");
    let snapshot = store
        .bot_request(Request::Get { id: id.clone() })
        .await
        .unwrap();
    assert!(!store
        .project_memory(memory(None))
        .await
        .unwrap()
        .iter()
        .any(|fact| fact.text == "expire-without-commit"));
    assert_eq!(snapshot.tasks.len(), 1);
    let task = &snapshot.tasks[0];
    assert_eq!(task.work.as_deref(), Some("commit-once"));
    assert_eq!(task.state, TaskState::Running);
    wait_running(&bridge, 37, &json!({"task_id": task.id})).await;
    let (ok, status) = tool(
        &bridge,
        36,
        "e_bot",
        json!({"operation":"status", "task_id": task.id}),
    );
    assert!(ok && status["live"]["main_run"] == true, "{status}");
    assert_eq!(status["live"]["pending_submissions"], 0);
    while client.synchronized_stream().is_none() {
        drain_to(&mut client, |_| true).await;
    }
    let mut replacement = client.resume_point();
    replacement.require_snapshot();
    drop(client);
    let (client, attached) = replacement
        .reconnect(endpoint.connect().await.unwrap(), desktop())
        .await
        .unwrap();
    assert!(attached.control.controller && attached.page.is_some());
    assert!(read(34).await.unwrap().0);
    // An older point still has a valid replay cursor but no current controller proof.
    drop(client);
    let (_other, attached) = point
        .reconnect(endpoint.connect().await.unwrap(), desktop())
        .await
        .unwrap();
    assert!(attached.control.controller);
    let (ok, reason) = read(35).await.unwrap();
    assert!(
        !ok && reason.to_string().contains("bot_grant_revoked"),
        "{reason}"
    );
    logged(&endpoint, "bot_grant_revoked").await;
    logged(&endpoint, "Repeated or excessive Bot operation").await;
    fs::write(cwd.join("release-owner"), []).unwrap();
    server.kill().await.unwrap();
    println!("Bot: delayed admission, same-turn resume, lost reply dedupe, snapshot renewal and stale proof denial passed");
}
