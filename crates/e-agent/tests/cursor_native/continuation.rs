use super::*;
use anyhow::Context as _;
use std::{io::Read, net::TcpStream};

const FIRST: &str = "cursor native first: remember cedar-14927";
const SECOND: &str = "cursor native second: repeat the stored code";
const THIRD: &str = "cursor native third: inspect the new context";
const ANSWER: &str = "stored cedar-14927";
const SID: &str = "2e74f510-5622-49d1-ae4e-8cc4cd96d667";
const FRESH: &str = "f777fa8a-e70c-4d1d-bf1a-eb6cd7583c0e";

pub(super) async fn service() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let cwd = root.join("cursor-reuse-workspace");
    fs::create_dir(&cwd)?;
    fs::write(cwd.join("cursor-native-reuse"), [])?;
    let executable = std::env::current_exe()?;
    let mut server = Service::start(root, &executable)?;
    let config = root.join("CURSOR_CONFIG_DIR/cli-config.json");
    fs::write(&config, NATIVE_CONFIG)?;
    let mut peer = server
        .connect(AttachTarget::NewCursor {
            cwd: Some(cwd.clone()),
            executable: None,
            route: effort_route("medium").model,
        })
        .await?;
    let conversation = peer.conversation.clone();
    send(&mut peer, &cwd, FIRST, ANSWER).await;
    stop(peer, &mut server)
        .await
        .context("retire first Cursor binding")?;
    assert_eq!(calls(&cwd), [format!("new {SID}"), format!("verify {SID}")]);

    let mut server = Service::start(root, &executable)?;
    let mut peer = server.connect(existing(&conversation)).await?;
    peer.until(|m| matches!(m, ServerMessage::History { .. }))
        .await;
    assert_eq!(calls(&cwd).len(), 2, "history browse contacted Cursor");
    send(&mut peer, &cwd, SECOND, "read from native store").await;
    stop(peer, &mut server)
        .await
        .context("retire resumed Cursor binding")?;
    let wire = receipts(&cwd);
    assert_eq!(wire.len(), 2);
    assert_eq!(wire[0]["session"], SID);
    assert_eq!(wire[0]["input"].as_str().unwrap().matches(FIRST).count(), 1);
    assert_eq!(wire[1], json!({"session":SID,"input":SECOND}));
    let authority = fs::read_to_string(cwd.join("authority"))?;
    let [old, new]: [&str; 2] = authority.lines().collect::<Vec<_>>().try_into().unwrap();
    assert_ne!(old, new, "restored Cursor used the old MCP bearer");
    assert_eq!(
        calls(&cwd),
        [
            format!("new {SID}"),
            format!("verify {SID}"),
            format!("load {SID}"),
            format!("verify {SID}")
        ]
    );

    // An exact ID and a successful load reply do not prove full history.
    fs::write(cwd.join("truncate-replay"), [])?;
    let mut server = Service::start(root, &executable)?;
    let mut peer = server.connect(existing(&conversation)).await?;
    send(
        &mut peer,
        &cwd,
        THIRD,
        "fresh handoff after incomplete replay",
    )
    .await;
    stop(peer, &mut server)
        .await
        .context("retire fallback Cursor binding")?;
    let wire = receipts(&cwd);
    assert_eq!(wire.len(), 3, "a stale restore dispatched input");
    assert_eq!(wire[2]["session"], FRESH);
    let input = wire[2]["input"].as_str().unwrap();
    for marker in [FIRST, ANSWER, SECOND, THIRD, "<historical-reference>"] {
        assert_eq!(
            input.matches(marker).count(),
            1,
            "unexpected handoff coverage for {marker}"
        );
    }
    assert_eq!(
        calls(&cwd)[4..],
        [
            format!("load {SID}"),
            format!("new {FRESH}"),
            format!("verify {FRESH}")
        ]
    );
    assert_eq!(fs::read_to_string(config)?, NATIVE_CONFIG);
    for profile in fs::read_to_string(cwd.join("profiles"))?.lines() {
        assert!(
            !Path::new(profile).exists(),
            "process-local profile survived teardown"
        );
    }

    fs::write(cwd.join("reverse-load"), [])?;
    let mut server = Service::start(root, &executable)?;
    let mut peer = server.connect(existing(&conversation)).await?;
    let request = peer
        .submit_effort("must not dispatch after a reverse load request", "medium")
        .await;
    peer.ack(request, true).await;
    peer.until(|m| {
        assert!(!matches!(m, ServerMessage::WorkspaceTrustRequired { .. }));
        matches!(m, ServerMessage::Update { update: Update::Failure(text), .. } if text.contains("could not verify"))
    }).await;
    assert!(
        peer.binding.is_none(),
        "uncertain candidate became an active binding"
    );
    assert_eq!(receipts(&cwd), wire, "uncertain load caused a resend");
    assert_eq!(calls(&cwd).last().unwrap(), &format!("load {FRESH}"));
    server.process.kill().await?;
    println!("ok: Cursor exact-ID cold reuse and fresh MCP; truncated replay fell back once, uncertain reverse load held");
    Ok(())
}

async fn stop(mut peer: Peer, server: &mut Service) -> anyhow::Result<()> {
    peer.connection.send(&ClientMessage::Detach).await?;
    drop(peer);
    assert!(tokio::time::timeout(WAIT, server.process.wait())
        .await??
        .success());
    Ok(())
}

async fn send(peer: &mut Peer, cwd: &Path, input: &str, answer: &str) {
    let request = peer.submit_effort(input, "medium").await;
    peer.ack(request, true).await;
    let mut text = String::new();
    let mut settled = false;
    loop {
        match peer.next().await {
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                ..
            } => {
                if let TimelineFact::AssistantChunk { text: chunk, .. } = record.fact {
                    text.push_str(&chunk);
                }
            }
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    })),
                ..
            } => settled = true,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))),
                ..
            } => break,
            ServerMessage::Update {
                update: Update::Failure(text),
                ..
            } => panic!(
                "{input}: {text}; methods: {:?}; peer: {}",
                calls(cwd),
                fs::read_to_string(cwd.join("native-peer-error")).unwrap_or_default()
            ),
            _ => (),
        }
    }
    assert!(settled);
    assert_eq!(text, answer, "private replay escaped as live output");
}

fn calls(cwd: &Path) -> Vec<String> {
    fs::read_to_string(cwd.join("native-methods"))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn receipts(cwd: &Path) -> Vec<Value> {
    fs::read_to_string(cwd.join("native-receipts"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

pub(super) fn fixture() {
    std::panic::set_hook(Box::new(|panic| {
        let _ = fs::write("native-peer-error", panic.to_string());
    }));
    let cwd = std::env::current_dir().unwrap();
    let profile = PathBuf::from(std::env::var_os("CURSOR_CONFIG_DIR").unwrap());
    assert_eq!(
        fs::read_to_string(profile.join("cli-config.json")).unwrap(),
        NATIVE_CONFIG
    );
    fs::write(
        profile.join("cli-config.json"),
        "native preferences changed here only",
    )
    .unwrap();
    append(&cwd.join("profiles"), profile.to_str().unwrap());
    let stores = profile.join("acp-sessions");
    let mut conversation = None;
    for line in io::stdin().lock().lines() {
        let packet: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &packet["id"];
        let p = &packet["params"];
        let config = || json!({"configOptions":catalog(MODEL, "medium")});
        match packet["method"].as_str() {
            Some("initialize") => result(
                id,
                json!({"protocolVersion":1,"agentCapabilities":{
                "loadSession":true, "sessionCapabilities":{"list":{}}, "mcpCapabilities":{"http":true}
            },"authMethods":[{"id":"cursor_login"}]}),
            ),
            Some("cursor/list_available_models") => result(id, model_metadata()),
            Some("session/list") => {
                let mut sessions = vec![];
                for entry in fs::read_dir(&stores).into_iter().flatten() {
                    let entry = entry.unwrap();
                    let native_id = entry.file_name();
                    let native_id = native_id.to_str().unwrap();
                    let meta: Value =
                        serde_json::from_slice(&fs::read(entry.path().join("meta.json")).unwrap())
                            .unwrap();
                    assert_eq!(p["cwd"], meta["cwd"]);
                    sessions.push(json!({"sessionId":native_id,"cwd":meta["cwd"]}));
                }
                result(id, json!({"sessions":sessions}));
            }
            Some("session/new") => {
                assert!(conversation.is_none());
                let native_id = if cwd.join("native-methods").exists() {
                    FRESH
                } else {
                    SID
                };
                let path = stores.join(native_id);
                fs::create_dir_all(&path).unwrap();
                fs::write(
                    path.join("meta.json"),
                    json!({"cwd":p["cwd"],"schemaVersion":1}).to_string(),
                )
                .unwrap();
                append(&cwd.join("native-methods"), &format!("new {native_id}"));
                list_mcp(&cwd, &p["mcpServers"][0]);
                conversation = Some((native_id.to_string(), Vec::<(String, String)>::new(), true));
                let mut output = config();
                output["sessionId"] = json!(native_id);
                result(id, output);
            }
            Some("session/load") => {
                assert!(conversation.is_none());
                let native_id = p["sessionId"].as_str().unwrap();
                let managed = p["mcpServers"].as_array().is_some_and(|a| !a.is_empty());
                let method = if managed { "load" } else { "verify" };
                append(
                    &cwd.join("native-methods"),
                    &format!("{method} {native_id}"),
                );
                let content = fs::read(stores.join(native_id).join("store.db")).unwrap();
                let turns: Vec<(String, String)> = serde_json::from_slice(&content).unwrap();
                if managed {
                    list_mcp(&cwd, &p["mcpServers"][0]);
                    if cwd.join("reverse-load").exists() {
                        event(
                            json!({"id":"stale-review","method":"session/request_permission","params":{"sessionId":native_id}}),
                        );
                        continue;
                    }
                }
                for (index, (user, assistant)) in turns.iter().enumerate() {
                    if managed && cwd.join("truncate-replay").exists() && index == 0 {
                        continue;
                    }
                    message(native_id, "user_message_chunk", user);
                    message(native_id, "agent_message_chunk", assistant);
                }
                conversation = Some((native_id.into(), turns, managed));
                result(id, config()); // Stock Cursor does not echo the target ID in the load response.
            }
            Some("session/prompt") => {
                let (native_id, turns, managed) = conversation.as_mut().unwrap();
                assert!(
                    *managed,
                    "the private verification process attempted inference"
                );
                assert_eq!(p["sessionId"], *native_id);
                let input = p["prompt"][0]["text"].as_str().unwrap();
                append(
                    &cwd.join("native-receipts"),
                    &json!({"session":native_id,"input":input}).to_string(),
                );
                let answer = match (native_id.as_str(), turns.as_slice()) {
                    (SID, []) if input.contains(FIRST) => ANSWER,
                    (SID, [(_, previous)]) if previous == ANSWER && input == SECOND => {
                        "read from native store"
                    }
                    (FRESH, []) if input.contains(THIRD) => "fresh handoff after incomplete replay",
                    _ => panic!("unexpected native prompt"),
                };
                turns.push((input.into(), answer.into()));
                fs::write(
                    stores.join(&*native_id).join("store.db"),
                    serde_json::to_vec(&turns).unwrap(),
                )
                .unwrap();
                let split = answer.find(' ').unwrap();
                message(native_id, "agent_message_chunk", &answer[..split]);
                message(native_id, "agent_message_chunk", &answer[split..]);
                end(id, "end_turn");
            }
            None if id == "stale-review" => {
                assert_eq!(packet["result"]["outcome"]["outcome"], "cancelled");
                append(&cwd.join("refused-reverse"), "cancelled");
            }
            _ => panic!("unexpected Cursor continuation wire method"),
        }
    }
}

fn message(session: &str, kind: &str, text: &str) {
    event(
        json!({"method":"session/update","params":{"sessionId":session,"update":{
            "sessionUpdate":kind,"content":{"type":"text","text":text}
        }}}),
    );
}

fn list_mcp(cwd: &Path, server: &Value) {
    assert_eq!(server["type"], "http");
    assert_eq!(server["name"], "e-agent");
    let address = server["url"]
        .as_str()
        .unwrap()
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix("/mcp")
        .unwrap();
    let address: std::net::SocketAddr = address.parse().unwrap();
    assert!(address.ip().is_loopback());
    let auth = server["headers"][0]["value"].as_str().unwrap();
    let rpc = |id, method, params: Value| {
        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let body = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string();
        write!(stream, "POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: {auth}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200"));
        let json: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
        json["result"].clone()
    };
    assert_eq!(
        rpc(1, "initialize", json!({"protocolVersion":"2025-03-26"}))["protocolVersion"],
        "2025-03-26"
    );
    assert!(!rpc(2, "tools/list", json!({}))["tools"]
        .as_array()
        .unwrap()
        .is_empty());
    let fingerprint = e_runtime::ParentContinuity::digest(auth.as_bytes());
    append(&cwd.join("authority"), &format!("{fingerprint:02x?}"));
}
