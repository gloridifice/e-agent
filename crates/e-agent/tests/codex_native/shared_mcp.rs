use super::*;
use e_runtime::mcp::{McpEvent, McpRequest};

async fn attach(temp: &tempfile::TempDir) -> (tokio::process::Child, Connection, Control) {
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let log = temp.path().join("fixture.log");
    let (server, mut client) = start_shared_server(&endpoint, &log).await;
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::NewCodex {
                cwd: Some(temp.path().to_owned()),
                executable: Some(std::env::current_exe().unwrap()),
                route: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached { control, .. } = shared_message(&mut client).await else {
        panic!("expected attached frontend");
    };
    (server, client, control)
}

pub(super) async fn app_reviews() {
    use PermissionLevel::*;
    for level in [Full, Manual, Automatic] {
        let temp = tempfile::tempdir().unwrap();
        let (mut server, mut client, control) = attach(&temp).await;
        shared_children::request(
            &mut client,
            control,
            None,
            1,
            Action::SetSessionPermission { level: Some(level) },
            None,
        )
        .await;
        let (prompt, decision) = if level == Full {
            ("fixture-app-deny", ApprovalDecision::Deny)
        } else {
            ("fixture-app-allow", ApprovalDecision::Approve)
        };
        client
            .send(&ClientMessage::Act {
                generation: control.generation,
                id: 2,
                binding: None,
                action: submit(prompt, PromptDelivery::Asap),
            })
            .await
            .unwrap();
        let mut running = false;
        let mut decided = false;
        loop {
            let ServerMessage::Update { update, .. } = shared_message(&mut client).await else {
                continue;
            };
            match update {
                Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                    review: Some(review),
                    ..
                })) => {
                    assert!(!decided, "unexpected second application review: {review:?}");
                    assert_eq!(review.action, ApprovalAction::Permission);
                    assert_eq!(review.scope, ApprovalScope::Once);
                    assert_eq!(
                        review.reason.as_deref(),
                        Some("Allow Computer Use to access 64?")
                    );
                    assert!(review.fields.iter().any(|field| field.value == "64.exe"));
                    client
                        .send(&ClientMessage::Act {
                            generation: control.generation,
                            id: 3,
                            binding: Some(review.key.binding),
                            action: Action::DecideApproval {
                                key: review.key,
                                decision,
                            },
                        })
                        .await
                        .unwrap();
                    decided = true;
                }
                Update::Notice(message) if !decided && message.contains("declined") => {
                    panic!("{level:?}: {message}")
                }
                Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Running))) => {
                    running = true
                }
                Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)))
                    if running =>
                {
                    assert!(
                        decided,
                        "{level:?}: app request completed without a controller decision"
                    );
                    let log = fs::read_to_string(temp.path().join("fixture.log")).unwrap();
                    assert!(
                        log.lines().any(|line| line == "app-replies-checked"),
                        "{level:?}: {log}"
                    );
                    break;
                }
                _ => {}
            }
        }
        server.kill().await.unwrap();
    }
}

fn repl(thread: &str, id: &str, status: &str) {
    let method = if status == "inProgress" {
        "item/started"
    } else {
        "item/completed"
    };
    notify(
        method,
        json!({"threadId":thread,"turnId":"turn","item":{
            "type":"mcpToolCall","id":id,"status":status,"server":"cua_repl",
            "tool":"js","environmentId":"local","arguments":{"code":"captureWindow()"}
        }}),
    );
}

fn app_params(thread: &str) -> Value {
    json!({
        "threadId":thread,"turnId":"turn","serverName":"cua_repl","environmentId":"local",
        "mode":"form","message":"Allow Computer Use to access 64?",
        "requestedSchema":{"type":"object","properties":{}},
        "_meta":{"codex_approval_kind":"mcp_tool_call","connector_id":"computer-use",
            "connector_name":"Computer Use","tool_params":{"app":"64.exe"},"riskLevel":"low"}
    })
}

fn elicit(id: u64, params: Value) {
    emit(json!({"id":id,"method":"mcpServer/elicitation/request","params":params}));
}

pub(super) fn request_app(thread: &str, deny: bool) {
    repl(thread, "repl", "inProgress");
    elicit(if deny { 301 } else { 302 }, app_params(thread));
}

pub(super) fn invalid_apps(thread: &str) {
    let params = app_params(thread);
    elicit(303, params.clone()); // Already answered on this live call.
    repl(thread, "repl", "completed");
    repl(thread, "ended", "inProgress");
    repl(thread, "ended", "completed");
    elicit(304, params.clone());

    repl(thread, "current", "inProgress");
    let mut wrong_item = params.clone();
    wrong_item["itemId"] = json!("ended");
    elicit(305, wrong_item);
    let mut remote = params.clone();
    remote["environmentId"] = json!("remote");
    elicit(306, remote);
    let mut extra_target = params.clone();
    extra_target["_meta"]["tool_params"]["other"] = json!("second.exe");
    elicit(307, extra_target);
    let mut question = params.clone();
    question["requestedSchema"]["properties"]["answer"] = json!({"type":"string"});
    elicit(308, question);
    repl(thread, "concurrent", "inProgress");
    elicit(309, params);
}

pub(super) async fn run() {
    let temp = tempfile::tempdir().unwrap();
    let (mut server, mut client, control) = attach(&temp).await;
    let act = |id, binding, action| ClientMessage::Act {
        generation: control.generation,
        id,
        binding,
        action,
    };
    client
        .send(&act(1, None, submit("fixture-mcp", PromptDelivery::Asap)))
        .await
        .unwrap();
    let mut binding = None;
    loop {
        match shared_message(&mut client).await {
            ServerMessage::Update {
                update: Update::Binding(attached),
                ..
            } => binding = attached,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))),
                ..
            } if binding.is_some() => break,
            _ => (),
        }
    }
    for (index, request) in [
        McpRequest::Get { id: "one".into() },
        McpRequest::Reload { id: "two".into() },
    ]
    .into_iter()
    .enumerate()
    {
        let local_id = request.id().to_owned();
        client
            .send(&act(index as u64 + 2, binding, Action::Mcp { request }))
            .await
            .unwrap();
        let mut inspected = false;
        loop {
            match shared_message(&mut client).await {
                ServerMessage::Mcp {
                    binding: owner,
                    event: McpEvent::Snapshot { id, snapshot },
                } => {
                    assert_eq!(Some(owner), binding);
                    assert_eq!(id, local_id);
                    assert_eq!(snapshot.servers.len(), 1);
                    let native = &snapshot.servers[0];
                    assert_eq!(native.name, "fixture");
                    assert_eq!(
                        native.runtime_status.as_deref(),
                        Some(if index == 0 { "unknown" } else { "connected" })
                    );
                    assert_eq!(native.auth_status.as_deref(), Some("OAuth"));
                    assert!(!native.writable);
                    assert_eq!(native.tools[0].name, "inspect");
                    assert!(!serde_json::to_string(&snapshot)
                        .unwrap()
                        .contains("private-marker"));
                    inspected = true;
                }
                ServerMessage::Mcp {
                    event: McpEvent::Finished { id, error },
                    ..
                } => {
                    assert_eq!(id, local_id);
                    assert!(error.is_none(), "MCP failed: {error:?}");
                    assert!(inspected);
                    break;
                }
                ServerMessage::Update {
                    update: Update::Agent(AgentEvent::Mcp(_)),
                    ..
                } => panic!("MCP reply entered conversation replay"),
                _ => (),
            }
        }
        loop {
            if matches!(
                shared_message(&mut client).await,
                ServerMessage::Update {
                    update: Update::Agent(AgentEvent::Session(SessionEvent::ControlPending(false))),
                    ..
                }
            ) {
                break;
            }
        }
    }
    server.kill().await.unwrap();
}
