use super::*;
use e_runtime::shared_session::{ChildDecision, ChildResponse, ChildReview};
use e_server::storage::{
    LocalRecord, Record, RecordContent, TaskChildState, TaskDeliveryState, TaskId,
};
use std::{io::Read, net::TcpStream};

pub(super) async fn request(
    client: &mut Connection,
    control: Control,
    binding: Option<Binding>,
    id: u64,
    action: Action,
    error: Option<&str>,
) -> Vec<ChildDecision> {
    client
        .send(&ClientMessage::Act {
            generation: control.generation,
            id,
            binding,
            action,
        })
        .await
        .unwrap();
    let mut children = Vec::new();
    loop {
        let frame: ServerMessage = tokio::time::timeout(Duration::from_secs(8), client.recv())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match frame {
            ServerMessage::Reply {
                id: actual,
                error: result,
            } => {
                assert_eq!(actual, id);
                match error {
                    Some(expected) => assert!(
                        result
                            .as_deref()
                            .is_some_and(|message| message.contains(expected)),
                        "{result:?} must mention {expected}"
                    ),
                    None => assert!(result.is_none(), "{result:?}"),
                }
                return children;
            }
            ServerMessage::Update {
                update: Update::ChildDecisions(decisions),
                ..
            } => children = decisions,
            ServerMessage::Update {
                update: Update::Failure(message),
                ..
            } => panic!("{message}"),
            _ => {}
        }
    }
}

pub(super) fn approval(child: &ChildDecision, key: &ApprovalKey) -> Action {
    Action::RespondToChild {
        task: child.task.clone(),
        response: ChildResponse::Approval {
            key: key.clone(),
            decision: ApprovalDecision::Deny,
        },
    }
}

pub(super) fn mcp(
    endpoint: &Value,
    id: u32,
    method: &str,
    params: Value,
) -> io::Result<(u16, Value)> {
    let url = endpoint["url"].as_str().unwrap();
    let address = url
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix("/mcp")
        .unwrap();
    let auth = endpoint["http_headers"]["Authorization"].as_str().unwrap();
    let body = json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params});
    post(address, "mcp", auth, body)
}

pub(super) fn pi_request(session: &std::path::Path, mut body: Value) -> Value {
    let url = std::env::var("EAGENT_APP_BRIDGE_URL").unwrap();
    let address = url
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix("/tasks")
        .unwrap();
    let auth = format!(
        "Bearer {}",
        std::env::var("EAGENT_APP_BRIDGE_TOKEN").unwrap()
    );
    body["session_id"] = json!(session);
    let (code, response) = post(address, "tasks", &auth, body).unwrap();
    assert_eq!(code, 200, "{response}");
    response
}

fn post(address: &str, path: &str, auth: &str, body: Value) -> io::Result<(u16, Value)> {
    let mut socket = TcpStream::connect_timeout(&address.parse().unwrap(), Duration::from_secs(3))?;
    socket.set_read_timeout(Some(Duration::from_secs(4)))?;
    socket.set_write_timeout(Some(Duration::from_secs(4)))?;
    let body = body.to_string();
    let request = format!("POST /{path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: {auth}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    socket.write_all(request.as_bytes())?;
    let mut response = io::BufReader::new(socket);
    let mut line = String::new();
    if response.read_line(&mut line)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "MCP endpoint closed",
        ));
    }
    let code = line.split_whitespace().nth(1).unwrap().parse().unwrap();
    let mut length = None;
    loop {
        line.clear();
        assert_ne!(response.read_line(&mut line)?, 0);
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = Some(value.trim().parse().unwrap());
        }
    }
    let mut body = vec![0; length.expect("HTTP content length")];
    response.read_exact(&mut body)?;
    Ok((code, serde_json::from_slice(&body).unwrap()))
}

pub(super) fn tool(endpoint: &Value, id: u32, name: &str, arguments: Value) -> (bool, Value) {
    let (code, reply) = mcp(
        endpoint,
        id,
        "tools/call",
        json!({"name":name, "arguments":arguments}),
    )
    .unwrap();
    assert_eq!(code, 200);
    assert_eq!(reply["id"], id);
    let result = &reply["result"];
    assert_eq!(result["content"].as_array().unwrap().len(), 1);
    let text = result["content"][0]["text"].as_str().unwrap();
    if result["isError"] == true {
        (false, json!(text))
    } else {
        (true, serde_json::from_str(text).unwrap())
    }
}

pub(super) fn delegate_from_native(endpoint: &Value) {
    let (code, list) = mcp(endpoint, 1, "tools/list", json!({})).unwrap();
    assert_eq!(code, 200);
    let spec = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "e_delegate")
        .unwrap();
    let properties = &spec["inputSchema"]["properties"];
    assert_eq!(
        properties["agent"]["enum"],
        json!(["codex", "pi", "antigravity", "dsh"])
    );
    assert_eq!(
        properties["execution"]["enum"],
        json!(["read_only", "workspace_write"])
    );
    assert!(properties.get("cwd").is_some() && properties.get("worktree").is_some());
    assert!(properties["execution"].get("description").is_none());
    let help = |args| tool(endpoint, 41, "e_tool_help", args);
    let (ok, reference) = help(json!({"name":"e_delegate"}));
    assert!(ok, "{reference}");
    let fields = &reference["fields"];
    assert_eq!(fields["agent"]["required"], true);
    assert_eq!(fields["label"]["required"], false);
    assert_eq!(fields["execution"]["enum"], properties["execution"]["enum"]);
    assert!(fields["execution"]["description"]
        .as_str()
        .unwrap()
        .contains("Omit"));
    let (ok, nested) = help(json!({"name":"e_session_read"}));
    assert!(ok && nested["fields"]["read"]["fields"]["id"]["required"] == true);
    assert!(!help(json!({"name":"e_command"})).0);
    assert!(!help(json!({"name":"e_delegate","operation":"launch"})).0);
    let (ok, config) = tool(endpoint, 42, "e_workspace_config_help", json!({}));
    assert!(ok && config["path"] == ".eagent/actions.toml", "{config}");
    assert!(config["reference"]
        .as_str()
        .unwrap()
        .contains("[[actions]]"));
    assert!(
        !tool(
            endpoint,
            43,
            "e_workspace_config_help",
            json!({"command":"echo fixture"})
        )
        .0
    );
    let (ok, batch) = help(
        json!({"tools":[{"name":"e_delegate"},{"name":"e_command"},{"name":"e_delegate","operation":"launch"},{"name":"e_delegate"},{"name":"unknown"},{"name":"e_session_read"}]}),
    );
    assert!(ok, "{batch}");
    let rows = batch["results"].as_array().unwrap();
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0], json!({"name":"e_delegate","help":reference}));
    assert_eq!(rows[3], rows[0]);
    assert_eq!(rows[5]["help"], nested);
    assert_eq!(rows[2]["operation"], "launch");
    for i in [1, 2, 4] {
        assert!(rows[i]["error"].is_string() && rows[i].get("help").is_none());
    }
    for invalid in [
        json!({}),
        json!({"tools":[]}),
        json!({"tools":{}}),
        json!({"tools":[{}]}),
        json!({"tools":[["e_delegate"]]}),
        json!({"tools":[{"name":"e_delegate","operation":null}]}),
        json!({"tools":[{"name":"e_delegate","other":true}]}),
        json!({"name":"e_delegate","tools":[{"name":"e_delegate"}]}),
        json!({"operation":"launch","tools":[{"name":"e_delegate"}]}),
    ] {
        assert!(!help(invalid.clone()).0, "{invalid}");
    }
    assert_eq!(reference["targets"][0]["available"], true);
    let (ok, _) = tool(endpoint, 29, "e_command", json!({"command":"echo fixture"}));
    assert!(!ok, "manual Codex must not launch a server shell");
    let targets: Vec<_> = reference["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| &t["agent"])
        .collect();
    assert_eq!(json!(targets), properties["agent"]["enum"]);
    let args = json!({"agent":"codex","prompt":"fixture-scoped-second","label":"Managed","model":"test/fixture-model","reasoning_effort":"high"});
    let mut invalid = args.clone();
    invalid["execution"] = Value::Null;
    let (ok, error) = tool(endpoint, 32, "e_delegate", invalid);
    assert!(
        !ok && error.as_str().unwrap().contains("execution"),
        "{error}"
    );
    let mut invalid = args.clone();
    invalid["execution"] = json!("read_only");
    invalid["worktree"] = json!("another");
    let (ok, error) = tool(endpoint, 3, "e_delegate", invalid);
    assert!(
        !ok && error
            .as_str()
            .unwrap()
            .contains("requires a saved Git project")
    );
    let mut invalid = args.clone();
    invalid["agent"] = json!("dsh");
    let (ok, error) = tool(endpoint, 4, "e_delegate", invalid);
    assert!(
        !ok && error.as_str().unwrap().contains("native default model"),
        "{error}"
    );
    let (ok, reason) = tool(
        endpoint,
        30,
        "e_delegate",
        json!({
            "agent":"antigravity", "execution":"read_only", "prompt":"Must not launch unbounded"
        }),
    );
    assert!(
        !ok && reason.as_str().unwrap().contains("read_only"),
        "{reason}"
    );
    let mut conflict = args;
    conflict["profile"] = json!("work");
    let (ok, reason) = tool(endpoint, 33, "e_delegate", conflict);
    assert!(
        !ok && reason.as_str().unwrap().contains("profile"),
        "{reason}"
    );
    let args = json!({"agent":"codex","prompt":"fixture-scoped-second","label":"Managed","profile":"work"});
    let mut invalid = args.clone();
    invalid["profile"] = json!("../work");
    let (ok, reason) = tool(endpoint, 34, "e_delegate", invalid);
    assert!(
        !ok && reason.as_str().unwrap().contains("profile"),
        "{reason}"
    );
    let (ok, result) = tool(endpoint, 5, "e_delegate", args.clone());
    assert!(ok && result["next"].is_string(), "{result}");
    let (ok, repeated) = tool(endpoint, 5, "e_delegate", args);
    assert!(ok, "{repeated}");
    let task = &result["task_id"];
    assert!(task.is_string());
    assert_eq!(&repeated["task_id"], task);
    let (ok, status) = tool(endpoint, 6, "e_task_status", json!({"task_id":task}));
    assert!(ok && status["task_id"] == *task);
    fs::write("managed-task", task.as_str().unwrap()).unwrap();
}

pub(super) const GROUPED_PARENT: &str = "fixture-grouped-parent";

pub(super) fn launch_group(endpoint: &Value) {
    let (ok, help) = tool(
        endpoint,
        10,
        "e_tool_help",
        json!({"name":"e_delegate_batch"}),
    );
    assert!(ok && help["fields"]["tasks"]["fields"]["prompt"]["required"] == true);
    assert_eq!(
        help["delegate_batch_limit"],
        help["fields"]["tasks"]["maxItems"]
    );
    assert!(help["active_tasks"].is_number() && help["max_active_tasks"].is_number());
    let args = json!({"tasks":[
        {"agent":"codex","prompt":"hold grouped child","label":"Slow"},
        {"agent":"codex","prompt":"finish grouped child","label":"Fast"},
        {"agent":"codex","prompt":"must not reach the child","label":"Startup","model":"test/mismatched"}
    ]});
    let mut invalid = args.clone();
    invalid["tasks"][1]["execution"] = json!("native");
    assert!(!tool(endpoint, 11, "e_delegate_batch", invalid).0);
    let (ok, group) = tool(endpoint, 12, "e_delegate_batch", args.clone());
    assert!(ok, "{group}");
    assert_eq!(
        tool(endpoint, 12, "e_delegate_batch", args.clone()),
        (true, group.clone())
    );
    let mut changed = args;
    changed["tasks"][0]["profile"] = json!("other");
    let (ok, reason) = tool(endpoint, 12, "e_delegate_batch", changed);
    assert!(
        !ok && reason.as_str().unwrap().contains("another batch"),
        "{reason}"
    );
    let large = json!({"tasks":vec![json!({"agent":"codex", "prompt":"<".repeat(16384)}); 8]});
    let (ok, reason) = tool(endpoint, 12, "e_delegate_batch", large);
    assert!(
        !ok && reason.as_str().unwrap().contains("another batch"),
        "{reason}"
    );
    let (ok, single) = tool(
        endpoint,
        13,
        "e_delegate",
        json!({"agent":"codex","prompt":"finish independent child","label":"Independent"}),
    );
    assert!(ok, "{single}");
    fs::write(
        "group-ids.json",
        json!({"group":group["task_ids"],"single":single["task_id"]}).to_string(),
    )
    .unwrap();
}

pub(super) async fn grouped_delegation() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    for marker in ["managed-fixture", "grouped-fixture"] {
        fs::write(cwd.join(marker), []).unwrap();
    }
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let log = temp.path().join("server.log");
    let (mut server, mut client) = start_shared_server(&endpoint, &log).await;
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::NewCodex {
                cwd: Some(cwd.clone()),
                executable: Some(std::env::current_exe().unwrap()),
                route: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        conversation,
        control,
        ..
    } = shared_message(&mut client).await
    else {
        panic!("missing attachment")
    };
    request(
        &mut client,
        control,
        None,
        1,
        submit(GROUPED_PARENT, PromptDelivery::Asap),
        None,
    )
    .await;
    let binding = shared_routes::binding(&mut client).await;
    let conversation = ConversationId::parse(&conversation).unwrap();
    let mut ids = None;
    loop {
        let ServerMessage::Update { update, .. } = shared_message(&mut client).await else {
            continue;
        };
        match update {
            Update::SubmissionEcho { record, .. } if matches!(record.fact, TimelineFact::UserMessage { ref text, .. } if text == GROUPED_PARENT) =>
            {
                fs::write(cwd.join("ordinary-admitted"), []).unwrap();
            }
            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                confirmed: true,
                ..
            })) => {
                fs::write(cwd.join("group-ordinary-settled"), []).unwrap();
            }
            Update::CallbackEntered(rows) => {
                if let Some(group) = ids.take() {
                    assert_eq!(
                        json!(rows.iter().map(|row| &row.task).collect::<Vec<_>>()),
                        group
                    );
                    assert_eq!(
                        rows.iter().map(|row| row.succeeded).collect::<Vec<_>>(),
                        [false, true, false]
                    );
                    break;
                }
                let launched: Value =
                    serde_json::from_slice(&fs::read(cwd.join("group-ids.json")).unwrap()).unwrap();
                assert_eq!(
                    rows.len(),
                    1,
                    "expected standalone callback before group: {:?}; wire: {}",
                    Store::read_task_list(endpoint.state_dir().to_owned(), conversation.clone())
                        .await
                        .unwrap(),
                    fs::read_to_string(&log).unwrap()
                );
                assert_eq!(rows[0].task, launched["single"].as_str().unwrap());
                let slow = launched["group"][0].as_str().unwrap();
                tokio::time::timeout(Duration::from_secs(8), async {
                    while !cwd.join("group-slow-started").is_file() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                request(
                    &mut client,
                    control,
                    Some(binding),
                    2,
                    Action::CancelChild { task: slow.into() },
                    None,
                )
                .await;
                ids = Some(launched["group"].clone());
            }
            _ => {}
        }
    }
    let tasks = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let tasks =
                Store::read_task_list(endpoint.state_dir().to_owned(), conversation.clone())
                    .await
                    .unwrap();
            assert_eq!(
                tasks.len(),
                4,
                "duplicate and invalid calls must not add tasks"
            );
            if tasks
                .iter()
                .all(|task| task.delivery_state == TaskDeliveryState::Consumed)
            {
                break tasks;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(tasks
        .iter()
        .any(|task| task.child_state == TaskChildState::Cancelled));
    assert!(tasks
        .iter()
        .any(|task| task.child_state == TaskChildState::Failed
            && task.prompt_summary == "must not reach the child"));
    let wire = fs::read_to_string(&log).unwrap();
    assert_eq!(
        wire.lines()
            .filter(|line| line.starts_with("grouped-callback:"))
            .collect::<Vec<_>>(),
        [
            "grouped-callback:Independent",
            "grouped-callback:Slow,Fast,Startup"
        ]
    );
    server.kill().await.unwrap();
}

fn callback_args() -> Value {
    json!({"agent":"codex","prompt":"fixture-callback-child","label":"Verify"})
}

pub(super) fn callback_delegate(bridge: &Value) -> String {
    let (ok, result) = tool(bridge, 5, "e_delegate", callback_args());
    assert!(ok, "{result}");
    let task = result["task_id"].as_str().unwrap();
    let (ok, repeated) = tool(bridge, 5, "e_delegate", callback_args());
    assert!(ok && repeated["task_id"] == task, "{repeated}");
    task.to_owned()
}

pub(super) fn callback_denied(bridge: &Value) {
    let (ok, reason) = tool(bridge, 5, "e_delegate", callback_args());
    assert!(
        !ok && reason.as_str().unwrap().contains("active parent run"),
        "{reason}"
    );
}

pub(super) fn callback_entered(bridge: &Value, task: &Value) {
    let (ok, status) = tool(bridge, 6, "e_task_status", json!({"task_id":task}));
    assert!(ok && status["task_id"] == *task, "{status}");
    let (ok, reason) = tool(
        bridge,
        7,
        "e_spawn_session",
        json!({"workspace":".",
        "agent":"codex", "model":"test/fixture-model", "prompt":"fixture-mcp"}),
    );
    assert!(
        !ok && reason.as_str().unwrap().contains("active parent run"),
        "{reason}"
    );
}

pub(super) const AFTER_UNCONFIRMED: &str = "ordinary send after unconfirmed callback";

pub(super) async fn callback_delegation() {
    for omit_echo in [false, true] {
        callback_delivery(omit_echo).await;
    }
}

async fn callback_delivery(omit_echo: bool) {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    for name in ["managed-fixture", "callback-fixture"] {
        fs::write(cwd.join(name), []).unwrap();
    }
    if omit_echo {
        fs::write(cwd.join("omit-callback-echo"), []).unwrap();
    }
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let log = temp.path().join("server.log");
    let (mut server, mut client) = start_shared_server(&endpoint, &log).await;
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::NewCodex {
                cwd: Some(cwd.clone()),
                executable: Some(std::env::current_exe().unwrap()),
                route: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        control,
        conversation,
        ..
    } = shared_message(&mut client).await
    else {
        panic!("missing parent attachment");
    };
    request(
        &mut client,
        control,
        None,
        1,
        submit("fixture-callback-parent", PromptDelivery::Asap),
        None,
    )
    .await;
    let binding = shared_routes::binding(&mut client).await;
    let mut returned = Vec::new();
    let (mut settled, mut unconfirmed) = (false, false);
    while returned.len() < 2 && !(settled && unconfirmed) {
        let frame = if omit_echo {
            shared_frame(&mut client).await
        } else {
            shared_message(&mut client).await
        };
        let ServerMessage::Update { update, .. } = frame else {
            continue;
        };
        match update {
            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                ..
            })) if returned.is_empty() => {
                fs::write(cwd.join("ordinary-admitted"), []).unwrap();
            }
            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                confirmed: true,
                ..
            })) => settled = true,
            Update::Failure(_) => unconfirmed = true,
            Update::CallbackEntered(rows) => {
                assert!(!omit_echo, "an ACK alone cannot admit a callback");
                let [row] = rows.as_slice() else {
                    panic!("expected one child result");
                };
                assert!(row.succeeded && row.first_line.as_deref() == Some("child answer"));
                assert!(!returned.contains(&row.task));
                returned.push(row.task.clone());
                fs::write(
                    cwd.join(format!("callback-{}-admitted", returned.len())),
                    [],
                )
                .unwrap();
            }
            _ => {}
        }
    }
    let conversation = ConversationId::parse(&conversation).unwrap();
    if omit_echo {
        request(
            &mut client,
            control,
            Some(binding),
            2,
            submit(AFTER_UNCONFIRMED, PromptDelivery::Asap),
            None,
        )
        .await;
        loop {
            let ServerMessage::Update { update, .. } = shared_message(&mut client).await else {
                continue;
            };
            match update {
                Update::Binding(_) | Update::CallbackEntered(_) => {
                    panic!("unexpected binding replacement or callback replay")
                }
                Update::Submissions(entries) => assert!(
                    !entries.iter().any(|s| matches!(
                        s.phase,
                        SubmissionPhase::Failed | SubmissionPhase::Uncertain
                    )),
                    "next send blocked: {entries:?}"
                ),
                Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                    confirmed: true,
                    ..
                })) => break,
                _ => {}
            }
        }
        let tasks = Store::read_task_list(endpoint.state_dir().to_owned(), conversation)
            .await
            .unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].child_state, TaskChildState::Completed);
        assert_eq!(tasks[0].delivery_state, TaskDeliveryState::Unreconciled);
        assert_eq!(
            fs::read_to_string(&log)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            ["spawned", "spawned", "callback-steer", AFTER_UNCONFIRMED]
        );
        server.kill().await.unwrap();
        return;
    }
    let tasks = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let tasks =
                Store::read_task_list(endpoint.state_dir().to_owned(), conversation.clone())
                    .await
                    .unwrap();
            assert_eq!(tasks.len(), 2, "duplicate request must not add a task");
            if tasks
                .iter()
                .all(|task| task.delivery_state == TaskDeliveryState::Consumed)
            {
                break tasks;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(tasks
        .iter()
        .all(|task| task.child_state == TaskChildState::Completed
            && returned.iter().any(|id| id == task.id.as_str())));
    assert_eq!(tasks[0].parent_binding, tasks[1].parent_binding);
    assert_eq!(tasks[0].parent_epoch, tasks[1].parent_epoch);
    let bridge =
        serde_json::from_slice(&fs::read(cwd.join("managed-endpoint.json")).unwrap()).unwrap();
    callback_denied(&bridge);
    server.kill().await.unwrap();
}

pub(super) fn mcp_reviews(thread: &str) {
    let start = |id| {
        notify(
            "item/started",
            json!({"threadId":thread,"turnId":"turn","item":{
                "type":"mcpToolCall", "id":id, "server":"fixture", "tool":"opaque", "status":"inProgress",
                "arguments":{"target":"exact"},"environmentId":null
            }}),
        )
    };
    let request = |id, params| {
        emit(json!({"id":id,"method":"mcpServer/elicitation/request","params":params}))
    };
    let params = json!({"threadId":thread,"turnId":"turn","serverName":"fixture","environmentId":null,
        "mode":"form","message":"Approve?","future_hint":true,"requestedSchema":{"type":"object","properties":{}},
        "_meta":{"codex_approval_kind":"mcp_tool_call","tool_name":"opaque","tool_params":{"target":"exact"},
            "future_extension":{"display":"opaque"}}});
    request(211, params.clone());
    start("mcp-1");
    let mut different = params.clone();
    different["_meta"]["tool_params"]["target"] = json!("other");
    request(212, different);
    let mut question = params.clone();
    question["requestedSchema"]["properties"]["answer"] = json!({"type":"string"});
    request(213, question);
    let mut standalone = params.clone();
    standalone["turnId"] = Value::Null;
    request(214, standalone);
    start("mcp-2");
    request(215, params.clone());
    notify(
        "item/completed",
        json!({"threadId":thread,"turnId":"turn","item":{
            "type":"mcpToolCall","id":"mcp-2","server":"fixture","tool":"opaque","status":"failed"
        }}),
    );
    request(210, params.clone());
    request(216, params);
}

pub(super) fn unattended_child(bridge: &Value) {
    let (ok, result) = tool(
        bridge,
        31,
        "e_delegate",
        json!({"agent":"codex","prompt":"fixture-unattended-child","label":"Offline"}),
    );
    assert!(ok, "{result}");
}

pub(super) async fn unattended() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join("managed-fixture"), "").unwrap();
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    fs::create_dir_all(endpoint.state_dir()).unwrap();
    fs::write(endpoint.state_dir().join("unattended"), []).unwrap();
    let log = temp.path().join("server.log");
    let (mut server, mut client) = start_shared_server(&endpoint, &log).await;
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::NewCodex {
                cwd: Some(cwd.clone()),
                executable: Some(std::env::current_exe().unwrap()),
                route: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        control,
        conversation,
        stream,
        sequence,
        ..
    } = shared_message(&mut client).await
    else {
        panic!()
    };
    request(
        &mut client,
        control,
        None,
        1,
        submit("fixture-unattended", PromptDelivery::Asap),
        None,
    )
    .await;
    loop {
        match shared_message(&mut client).await {
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Running))),
                ..
            } => break,
            ServerMessage::Update {
                update: Update::Failure(reason),
                ..
            } => panic!("{reason}"),
            _ => {}
        }
    }
    client.send(&ClientMessage::Detach).await.unwrap();
    drop(client);
    wait_for_detach(&endpoint, &conversation).await;
    fs::write(cwd.join("detached"), []).unwrap();
    tokio::time::timeout(Duration::from_secs(12), async {
        while !cwd.join("answered-child").exists() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("No unattended child answer: {:?}", fs::read_to_string(&log)));
    assert!(cwd.join("answered-parent").exists());
    let mut client = endpoint.connect().await.unwrap();
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation,
                cursor: Some(Cursor {
                    stream,
                    sequence,
                    before: None,
                }),
            },
        })
        .await
        .unwrap();
    loop {
        match shared_message(&mut client).await {
            ServerMessage::Update {
                update: Update::Notice(message),
                ..
            } if message.contains("Child ") && message.contains("unsupported Codex action") => {
                assert!(!message.contains("PRIVATE_NO_CWD"));
                break;
            }
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval { .. })),
                ..
            } => panic!("automatic action reached the client"),
            _ => {}
        }
    }
    server.kill().await.unwrap();
}

pub(super) async fn background() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    fs::create_dir(cwd.join("other")).unwrap();
    fs::write(cwd.join("managed-fixture"), "").unwrap();
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    fs::create_dir_all(endpoint.state_dir().join("config")).unwrap();
    fs::write(
        endpoint.state_dir().join("config/config.toml"),
        "permissions.level = 'full'\n[[runtime_models]]\nbackend = 'codex'\nmodel_marks = [{ letter = 'q', provider = 'test', model = 'fixture-model' }]\n",
    )
    .unwrap();
    let (mut server, mut a) = start_shared_server(&endpoint, &temp.path().join("server.log")).await;
    a.send(&ClientMessage::Attach {
        target: AttachTarget::NewCodex {
            cwd: Some(cwd.clone()),
            executable: Some(std::env::current_exe().unwrap()),
            route: None,
        },
    })
    .await
    .unwrap();
    let ServerMessage::Attached {
        control,
        conversation,
        ..
    } = shared_message(&mut a).await
    else {
        panic!()
    };
    request(
        &mut a,
        control,
        None,
        1,
        submit("fixture-background", PromptDelivery::Asap),
        None,
    )
    .await;
    let mut binding = None;
    let bridge = loop {
        let frame = shared_message(&mut a).await;
        if let ServerMessage::Update {
            update: Update::Binding(current),
            ..
        } = &frame
        {
            binding = *current;
        }
        if matches!(
            frame,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Session(SessionEvent::Status(
                    AgentStatus::Running
                ))),
                ..
            }
        ) {
            break serde_json::from_slice::<Value>(
                &fs::read(cwd.join("managed-endpoint.json")).unwrap(),
            )
            .unwrap();
        }
    };
    let mut observer = endpoint.connect().await.unwrap();
    observer
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        control: observed, ..
    } = shared_message(&mut observer).await
    else {
        panic!()
    };
    assert!(binding.is_some());
    let config = endpoint.state_dir().join("config/config.toml");
    request(
        &mut observer,
        observed,
        binding,
        1,
        Action::SetPermissionLevel {
            level: e_runtime::PermissionLevel::Manual,
        },
        Some("Observer"),
    )
    .await;
    assert!(fs::read_to_string(&config).unwrap().contains("full"));
    a.send(&ClientMessage::SvgPalette {
        palette: e_runtime::shared_session::SvgPalette {
            light: true,
            colors: [("accent".into(), 0x0123ab)].into(),
        },
    })
    .await
    .unwrap();
    request(
        &mut a,
        control,
        binding,
        2,
        Action::SetPermissionLevel {
            level: e_runtime::PermissionLevel::Manual,
        },
        None,
    )
    .await;
    assert!(fs::read_to_string(&config).unwrap().contains("manual"));
    assert_eq!(
        e_runtime::session_client::permission_level(&endpoint)
            .await
            .unwrap(),
        e_runtime::PermissionLevel::Manual
    );
    let (ok, guide) = tool(&bridge, 18, "e_svg", json!({}));
    assert!(ok && guide["theme"] == "light", "{guide}");
    assert_eq!(guide["colors"]["accent"], "#0123AB");
    assert!(guide["example"]
        .as_str()
        .unwrap()
        .starts_with("```svg graph\n"));
    assert!(!tool(&bridge, 19, "e_svg", json!({"source":"<svg/>"})).0);
    assert!(!tool(&bridge, 20, "e_command", json!({"command":"echo disabled"})).0);
    request(
        &mut a,
        control,
        binding,
        3,
        Action::SetPermissionLevel {
            level: e_runtime::PermissionLevel::Full,
        },
        None,
    )
    .await;
    drop(observer);
    assert_eq!(
        e_runtime::session_client::permission_level(&endpoint)
            .await
            .unwrap(),
        e_runtime::PermissionLevel::Full
    );
    assert!(!tool(&bridge, 21, "e_tool_help", json!({"name":"e_command"})).0);
    let (_, list) = mcp(&bridge, 23, "tools/list", json!({})).unwrap();
    assert!(list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .all(|tool| !tool["name"].as_str().unwrap().starts_with("e_command")));
    assert!(
        !tool(
            &bridge,
            24,
            "e_command",
            json!({"command":"echo disallowed"})
        )
        .0
    );
    assert_eq!(
        tool(&bridge, 25, "resolve_model_alias", json!({"letter":"q"})),
        (
            true,
            json!({"agent":"codex","model":"test/fixture-model","thinking":null})
        )
    );
    let spawn = json!({"workspace":"other","title":"Independent","prompt":"fixture-mcp","agent":"codex","model":"test/fixture-model"});
    let (ok, other) = tool(&bridge, 22, "e_spawn_session", spawn.clone());
    assert!(
        ok && other["submitted"] == true && other["conversation"] != conversation,
        "{other}"
    );
    assert_eq!(
        tool(&bridge, 22, "e_spawn_session", spawn),
        (true, other.clone())
    );
    let mut independent = endpoint.connect().await.unwrap();
    independent
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: other["conversation"].as_str().unwrap().into(),
                cursor: None,
            },
        })
        .await
        .unwrap();
    assert!(
        matches!(shared_message(&mut independent).await, ServerMessage::Attached { control, .. } if control.controller),
        "the launching parent must not own control"
    );
    independent.send(&ClientMessage::Detach).await.unwrap();
    fs::write(cwd.join("release-background"), "").unwrap();
    assert!(Store::read_task_list(
        endpoint.state_dir().to_owned(),
        ConversationId::parse(&conversation).unwrap()
    )
    .await
    .unwrap()
    .is_empty());
    server.kill().await.unwrap();
}

pub(super) async fn scoped_handoff() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join("managed-fixture"), "").unwrap();
    let log = temp.path().join("scoped.log");
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    fs::create_dir_all(temp.path().join("config")).unwrap();
    fs::write(
        temp.path().join("config/config.toml"),
        "permissions.auto_approve = false",
    )
    .unwrap();
    fs::write(
        temp.path().join("work.config.toml"),
        r#"
model_provider = "test"
model = "fixture-model"
model_reasoning_effort = "high"
sandbox_mode = "danger-full-access"
approval_policy = "never"
"#,
    )
    .unwrap();
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
        .env("CODEX_HOME", temp.path())
        .env("EAGENT_CONFIG_DIR", temp.path().join("config"))
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .env("EAGENT_WAVE2_SMOKE_LOG", &log)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut a = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Ok(client) = endpoint.connect().await {
                break client;
            }
            assert!(server.try_wait().unwrap().is_none());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    a.send(&ClientMessage::Attach {
        target: AttachTarget::NewCodex {
            cwd: Some(cwd.canonicalize().unwrap()),
            executable: Some(std::env::current_exe().unwrap()),
            route: None,
        },
    })
    .await
    .unwrap();
    let ServerMessage::Attached {
        conversation,
        control,
        sequence,
        stream,
        ..
    } = shared_message(&mut a).await
    else {
        panic!("expected attached actor")
    };
    request(
        &mut a,
        control,
        None,
        1,
        submit("fixture-scoped-parent", PromptDelivery::Asap),
        None,
    )
    .await;
    let parent = loop {
        if let ServerMessage::Update {
            update:
                Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                    review: Some(review),
                    ..
                })),
            ..
        } = shared_message(&mut a).await
        {
            break review.key;
        }
    };
    let binding = Some(parent.binding);
    request(
        &mut a,
        control,
        binding,
        2,
        Action::DelegateCodex {
            brief: "fixture-scoped-first".into(),
        },
        None,
    )
    .await;
    fs::write(cwd.join("start-mcp"), "").unwrap();
    tokio::time::timeout(Duration::from_secs(7), async {
        loop {
            if matches!(shared_message(&mut a).await, ServerMessage::Update { update: Update::ChildDecisions(children), .. } if children.len() == 2) {
                break;
            }
        }
        while fs::read_to_string(cwd.join("managed-task")).map_or(true, |id| id.len() != 32) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap_or_else(|error| panic!("{error}: {:?}", fs::read_to_string(&log)));
    drop(a);
    wait_for_detach(&endpoint, &conversation).await;
    let mut b = endpoint.connect().await.unwrap();
    b.send(&ClientMessage::Attach {
        target: AttachTarget::Existing {
            conversation: conversation.clone(),
            cursor: Some(Cursor {
                stream: "expired".into(),
                sequence: 0,
                before: None,
            }),
        },
    })
    .await
    .unwrap();
    let ServerMessage::Attached {
        mode: AttachMode::Snapshot { state_events, .. },
        control: successor,
        binding: reported,
        ..
    } = shared_message(&mut b).await
    else {
        panic!("expected replacement snapshot")
    };
    assert!(successor.controller);
    assert_eq!(reported, binding);
    assert!(matches!(
        shared_message(&mut b).await,
        ServerMessage::History { .. }
    ));
    let mut snapshot_parent = false;
    let mut children = None;
    let mut snapshot_tasks = None;
    for _ in 0..state_events {
        match shared_message(&mut b).await {
            ServerMessage::SnapshotEvent {
                event:
                    AgentEvent::Interaction(InteractionEvent::Approval {
                        review: Some(review),
                        ..
                    }),
            } => {
                assert_eq!(review.key, parent);
                snapshot_parent = true;
            }
            ServerMessage::SnapshotChildDecisions { decisions } => children = Some(decisions),
            ServerMessage::SnapshotChildTasks { tasks, .. } => snapshot_tasks = Some(tasks),
            _ => {}
        }
    }
    assert!(snapshot_parent);
    let children = children.expect("pending child snapshot");
    assert_eq!(children.len(), 2);
    let snapshot_tasks = snapshot_tasks.expect("missing live child tasks in replacement snapshot");
    assert_eq!(snapshot_tasks.len(), 2);
    assert!(snapshot_tasks.iter().all(|entry| !entry.retrying
        && entry.backend == e_runtime::BackendId::Codex
        && entry.model.as_deref() == Some("fixture-model")
        && entry.started_unix_ms > 0));
    assert!(children
        .iter()
        .all(|child| snapshot_tasks.iter().any(|entry| entry.task == child.task)));
    let mut observer = endpoint.connect().await.unwrap();
    observer
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: Some(Cursor {
                    stream: stream.clone(),
                    sequence,
                    before: None,
                }),
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        shared_message(&mut observer).await,
        ServerMessage::Attached {
            mode: AttachMode::Resume,
            control: Control {
                controller: false,
                ..
            },
            ..
        }
    ));
    let mut next = sequence + 1;
    let mut replayed_tasks: Vec<e_runtime::shared_session::ChildTaskStatus> = Vec::new();
    loop {
        let ServerMessage::Update { sequence, update } = shared_message(&mut observer).await else {
            panic!("expected the contiguous replay suffix");
        };
        assert_eq!(sequence, next);
        next += 1;
        match update {
            Update::ChildTask(entry) => {
                if let Some(old) = replayed_tasks.iter_mut().find(|old| old.task == entry.task) {
                    assert_eq!(entry.started_unix_ms, old.started_unix_ms);
                    *old = entry;
                } else {
                    replayed_tasks.push(entry);
                }
            }
            Update::ChildDecisions(replayed) if replayed.len() == 2 => {
                assert!(replayed == children);
                break;
            }
            _ => {}
        }
    }
    assert_eq!(replayed_tasks, snapshot_tasks);
    let parent_id = ConversationId::parse(&conversation).unwrap();
    let state = endpoint.state_dir().to_owned();
    let live_task = TaskId::parse(&children[0].task).unwrap();
    let (listed, shown) = tokio::join!(
        Store::read_task_list(state.clone(), parent_id.clone()),
        Store::read_task_details(state.clone(), parent_id.clone(), live_task.clone()),
    );
    let listed = listed.unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed
        .iter()
        .all(|task| task.child_state == TaskChildState::Running
            && task.delivery_state == TaskDeliveryState::Pending));
    let shown = shown.unwrap().unwrap();
    let child_id = shown.task.child_conversation.unwrap();
    assert!(shown
        .history
        .unwrap()
        .unwrap()
        .entries
        .iter()
        .any(|(_, entry)| matches!(
            entry,
            LocalRecord::Captured(Record { content: RecordContent::User { text }, .. })
                if text.starts_with("fixture-scoped-")
        )));
    assert!(
        Store::read_task_details(state, child_id, live_task)
            .await
            .unwrap()
            .is_none(),
        "task details must not escape their owning parent ID"
    );
    request(
        &mut observer,
        successor,
        binding,
        1,
        Action::DismissTask {
            task: children[0].task.clone(),
        },
        Some("Observer"),
    )
    .await;
    drop(observer);
    let review = |name: &str| {
        children
            .iter()
            .find_map(|child| match &child.review {
                ChildReview::Approval { label, review, .. }
                    if label.contains(name)
                        || review.fields.iter().any(|field| field.value.contains(name)) =>
                {
                    Some((child, review.key.clone()))
                }
                _ => None,
            })
            .expect("named child review")
    };
    let (first, first_key) = review("first");
    let (second, second_key) = review("second");
    assert_eq!(
        fs::read_to_string(cwd.join("managed-task")).unwrap(),
        second.task
    );
    assert_eq!(first_key.request_id, parent.request_id);
    assert_eq!(second_key.request_id, parent.request_id);
    assert_ne!(first_key.binding, second_key.binding);
    request(
        &mut b,
        control,
        binding,
        1,
        approval(first, &first_key),
        Some("Stale control generation"),
    )
    .await;
    request(
        &mut b,
        successor,
        Some(first_key.binding),
        2,
        approval(first, &first_key),
        Some("Stale native binding"),
    )
    .await;
    request(
        &mut b,
        successor,
        binding,
        3,
        approval(second, &first_key),
        Some("Decision is no longer pending"),
    )
    .await;
    request(
        &mut b,
        successor,
        binding,
        4,
        approval(first, &parent),
        Some("Decision is no longer pending"),
    )
    .await;
    request(
        &mut b,
        successor,
        binding,
        5,
        Action::DecideApproval {
            key: first_key.clone(),
            decision: ApprovalDecision::Approve,
        },
        Some("Approval is no longer pending on this binding"),
    )
    .await;
    let remaining = request(
        &mut b,
        successor,
        binding,
        6,
        approval(first, &first_key),
        None,
    )
    .await;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].task, second.task);
    let pending = request(
        &mut b,
        successor,
        binding,
        7,
        approval(first, &first_key),
        Some("Decision is no longer pending"),
    )
    .await;
    let mut questions = request(
        &mut b,
        successor,
        binding,
        8,
        Action::SetSessionPermission {
            level: Some(e_runtime::PermissionLevel::Full),
        },
        None,
    )
    .await;
    if questions.is_empty() {
        questions = pending;
    }
    while questions.len() != 2
        || questions
            .iter()
            .any(|child| !matches!(child.review, ChildReview::Questions { .. }))
    {
        if let ServerMessage::Update {
            update: Update::ChildDecisions(children),
            ..
        } = shared_message(&mut b).await
        {
            questions = children;
        }
    }
    let question_id = |task: &str| {
        questions
            .iter()
            .find_map(|child| match &child.review {
                ChildReview::Questions { request_id, .. } if child.task == task => {
                    Some(request_id.clone())
                }
                _ => None,
            })
            .unwrap()
    };
    let answer = |task: &str, request_id: String, text: &str| Action::RespondToChild {
        task: task.into(),
        response: ChildResponse::Answers {
            request_id,
            answers: vec![QuestionAnswer {
                id: "q".into(),
                selected: vec![],
                custom: Some(text.into()),
            }],
        },
    };
    request(
        &mut b,
        successor,
        binding,
        9,
        answer(&second.task, question_id(&first.task), "first"),
        Some("Decision is no longer pending"),
    )
    .await;
    request(
        &mut b,
        successor,
        binding,
        10,
        answer(&first.task, question_id(&first.task), "first"),
        None,
    )
    .await;
    request(
        &mut b,
        successor,
        binding,
        11,
        answer(&second.task, question_id(&second.task), "second"),
        None,
    )
    .await;
    for (gate, retrying) in [("start-child-retry", true), ("resume-child-retry", false)] {
        fs::write(cwd.join(gate), "").unwrap();
        loop {
            if let ServerMessage::Update {
                update: Update::ChildTask(entry),
                ..
            } = shared_message(&mut b).await
            {
                assert_eq!(entry.task, first.task);
                assert_eq!(entry.retrying, retrying);
                break;
            }
        }
    }
    request(
        &mut b,
        successor,
        binding,
        12,
        Action::DecideApproval {
            key: parent,
            decision: ApprovalDecision::Approve,
        },
        Some("Approval is no longer pending"),
    )
    .await;
    request(
        &mut b,
        successor,
        binding,
        13,
        Action::SetSessionPermission {
            level: Some(e_runtime::PermissionLevel::Manual),
        },
        None,
    )
    .await;
    fs::write(cwd.join("downgraded"), []).unwrap();
    let decision = loop {
        if let ServerMessage::Update {
            update: Update::ChildDecisions(rows),
            ..
        } = shared_message(&mut b).await
        {
            if let [child] = rows.as_slice() {
                if let ChildReview::Approval { review, .. } = &child.review {
                    assert_eq!(child.task, first.task);
                    assert_ne!(review.key, first_key);
                    assert_eq!(
                        review.policy_reason,
                        Some(e_runtime::ApprovalReason::ManualPolicy)
                    );
                    break approval(child, &review.key);
                }
            }
        }
    };
    request(&mut b, successor, binding, 14, decision, None).await;
    tokio::time::timeout(Duration::from_secs(8), async {
        while !fs::read_to_string(&log)
            .unwrap()
            .contains("child-denied-after-downgrade")
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("missing native child denial");
    request(
        &mut b,
        successor,
        binding,
        15,
        Action::SetSessionPermission { level: None },
        None,
    )
    .await;
    drop(b);
    wait_for_detach(&endpoint, &conversation).await;
    let mut activity = endpoint.connect().await.unwrap();
    activity.send(&ClientMessage::WatchActivity).await.unwrap();
    fs::write(cwd.join("finish-parent"), "").unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        use e_runtime::session_activity::{Activity, Frame};
        loop {
            let frame = activity.recv::<Frame>().await.unwrap().unwrap();
            assert!(frame.changes.iter().all(|(key, _)| key.conversation == conversation), "child leaked into activity");
            if matches!(frame.changes.as_slice(), [(_, Some(value))] if value.state == Activity::Background) {
                break;
            }
        }
    }).await.expect("unattended parent must still show child work");
    drop(activity);
    fs::write(cwd.join("finish-children"), "").unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        let id = ConversationId::parse(&conversation).unwrap();
        loop {
            let tasks =
                Store::inspect_tasks(Some(endpoint.state_dir().to_owned()), id.clone(), None)
                    .await
                    .unwrap();
            if tasks.len() == 2
                && tasks.iter().all(|task| {
                    task.child_state == TaskChildState::Completed
                        && task.delivery_state == TaskDeliveryState::Consumed
                })
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|error| panic!("{error}: {:?}", fs::read_to_string(&log)));
    let transcript = fs::read_to_string(&log).unwrap();
    for marker in [
        "parent-answered",
        "reviewed-first",
        "reviewed-second",
        "managed-child-launch",
        "question-first",
        "question-second",
        "child-denied-after-downgrade",
    ] {
        assert_eq!(
            transcript.lines().filter(|line| *line == marker).count(),
            1,
            "{transcript}"
        );
    }
    assert_eq!(
        transcript
            .lines()
            .filter(|line| line.starts_with("received-child-result:"))
            .count(),
        2
    );
    for task in [&first.task, &second.task] {
        assert_eq!(
            transcript
                .lines()
                .filter(|line| *line == format!("received-child-result:{task}"))
                .count(),
            1
        );
    }
    let native_endpoint: Value =
        serde_json::from_slice(&fs::read(cwd.join("managed-endpoint.json")).unwrap()).unwrap();
    let args = json!({"agent":"codex", "prompt":"must not be admitted idle or retired"});
    let (ok, reason) = tool(&native_endpoint, 7, "e_delegate", args.clone());
    assert!(!ok && reason.as_str().unwrap().contains("active parent run"));
    let mut c = endpoint.connect().await.unwrap();
    c.send(&ClientMessage::Attach {
        target: AttachTarget::Existing {
            conversation: conversation.clone(),
            cursor: Some(Cursor {
                stream,
                sequence,
                before: None,
            }),
        },
    })
    .await
    .unwrap();
    let ServerMessage::Attached {
        mode: AttachMode::Resume,
        binding: current,
        control,
        ..
    } = shared_message(&mut c).await
    else {
        panic!("expected to resume before native retirement");
    };
    assert!(control.controller);
    assert_eq!(current, None);
    fs::write(cwd.join("retire-mcp"), "").unwrap();
    let mut replayed_binding = None;
    let mut returned = std::collections::HashMap::new();
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let ServerMessage::Update { update, .. } =
                c.recv::<ServerMessage>().await.unwrap().unwrap()
            else {
                panic!("expected a replay or retirement update");
            };
            match update {
                Update::ChildDecisions(decisions) => {
                    assert!(decisions.is_empty(), "retired child review was replayed")
                }
                Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval { .. })) => {
                    panic!("retired parent review was replayed")
                }
                Update::ChildSettled {
                    task,
                    label,
                    succeeded,
                    first_line,
                    ..
                } => {
                    assert!(succeeded);
                    assert_eq!(first_line.as_deref(), Some("child answer"));
                    assert!(
                        returned.insert(task, label).is_none(),
                        "duplicate result preview"
                    );
                }
                Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
                    if matches!(record.fact, TimelineFact::UserMessage { .. }) =>
                {
                    panic!("callback echoed as user input in the live stream")
                }
                Update::Binding(Some(binding)) => replayed_binding = Some(binding),
                Update::Binding(None) => break,
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(replayed_binding, binding);
    assert_eq!(
        returned,
        std::collections::HashMap::from([
            (first.task.clone(), format!("task-{}", &first.task[..4])),
            (second.task.clone(), "Managed".into()),
        ])
    );
    let mut viewer = endpoint.connect().await.unwrap();
    viewer
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation,
                cursor: Some(Cursor {
                    stream: "expired".into(),
                    sequence: 0,
                    before: None,
                }),
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        shared_message(&mut viewer).await,
        ServerMessage::Attached {
            mode: AttachMode::Snapshot { .. },
            ..
        }
    ));
    let mut users = Vec::new();
    loop {
        let ServerMessage::History { entries, before } = shared_message(&mut viewer).await else {
            continue;
        };
        users.extend(entries.into_iter().filter_map(|entry| match entry.fact {
            HistoryFact::User(text) => Some(text),
            _ => None,
        }));
        let Some(before) = before else { break };
        viewer.send(&ClientMessage::Older { before }).await.unwrap();
    }
    assert_eq!(users, ["fixture-scoped-parent"]);
    drop(viewer);
    let stale = mcp(
        &native_endpoint,
        7,
        "tools/call",
        json!({"name":"e_delegate", "arguments":args}),
    );
    assert!(
        matches!(stale, Err(error) if matches!(error.kind(), io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted | io::ErrorKind::UnexpectedEof)),
        "retired MCP endpoint must close, not leave a request waiting"
    );
    request(
        &mut c,
        control,
        None,
        1,
        submit("fixture-replacement-parent", PromptDelivery::Asap),
        None,
    )
    .await;
    loop {
        if matches!(
            shared_message(&mut c).await,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptAdmission { .. }
                )),
                ..
            }
        ) {
            break;
        }
    }
    let fresh: Value =
        serde_json::from_slice(&fs::read(cwd.join("managed-endpoint.json")).unwrap()).unwrap();
    let mut expired = fresh.clone();
    expired["http_headers"] = native_endpoint["http_headers"].clone();
    assert_eq!(
        mcp(
            &expired,
            7,
            "tools/call",
            json!({"name":"e_delegate", "arguments":args})
        )
        .unwrap()
        .0,
        401
    );
    let (ok, reason) = tool(&fresh, 8, "e_task_status", json!({"task_id":second.task}));
    assert!(
        !ok && reason
            .as_str()
            .unwrap()
            .contains("different parent binding")
    );
    fs::write(cwd.join("finish-replacement"), "").unwrap();
    while !matches!(
        shared_message(&mut c).await,
        ServerMessage::Update {
            update: Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))),
            ..
        }
    ) {}
    server.kill().await.unwrap();
}
