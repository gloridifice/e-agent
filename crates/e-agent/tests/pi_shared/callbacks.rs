use super::*;
use std::collections::BTreeSet;

pub(super) fn payloads(delivery: &Value, tag: &str) -> Vec<Value> {
    let content = delivery["content"].as_str().expect("callback content");
    content
        .split(&format!("\n<{tag}>\n"))
        .skip(1)
        .map(|part| {
            let (payload, _) = part.split_once(&format!("\n</{tag}>")).unwrap();
            serde_json::from_str(payload).unwrap()
        })
        .collect()
}

pub(super) async fn idle_command() {
    tokio::time::timeout(Duration::from_secs(30), async {
        use e_runtime::composer::{ComposerFacts, ComposerMode};
        let root = tempfile::tempdir().unwrap();
        let (_, mut server, mut client, target) = queue_fixture(root.path()).await;
        client
            .send(&ClientMessage::Attach { target })
            .await
            .unwrap();
        let ServerMessage::Attached { control, .. } = next(&mut client).await else {
            panic!("missing attach")
        };
        let mut facts = ComposerFacts::default();
        let mut binding = None;
        let mut task = None;
        let mut echoed = Vec::new();
        let mut entered = false;
        for (id, text) in [(1, "callback-fixture:idle-command"), (2, "continue")] {
            client
                .send(&ClientMessage::Act {
                    generation: control.generation,
                    id,
                    binding,
                    action: submit(text, PromptDelivery::Asap),
                })
                .await
                .unwrap();
            loop {
                match next(&mut client).await {
                    ServerMessage::Reply { error, .. } => assert_eq!(error, None),
                    ServerMessage::Update { update, .. } => match update {
                        Update::Binding(current) => {
                            assert!(binding.is_none());
                            binding = current;
                        }
                        Update::SubmissionEcho { submission, .. } => {
                            echoed.push(submission);
                            assert_eq!(echoed.len(), id as usize);
                            let gate = if id == 1 {
                                "workspace/admitted"
                            } else {
                                "workspace/second-entered"
                            };
                            fs::write(root.path().join(gate), []).unwrap();
                        }
                        Update::ChildTask(row) if row.command => task = Some(row.task),
                        Update::ChildSettled { .. } => assert_eq!(echoed, [1, 2]),
                        Update::CallbackEntered(rows) => {
                            assert!(!entered);
                            assert_eq!(rows.len(), 1);
                            assert_eq!(Some(&rows[0].task), task.as_ref());
                            entered = true;
                        }
                        Update::Agent(event) => {
                            facts.observe_live(&event);
                            if matches!(
                                event,
                                AgentEvent::Session(SessionEvent::Status(
                                    e_runtime::agent::AgentStatus::Idle
                                ))
                            ) && task.is_some()
                                && (id == 1 || entered)
                            {
                                assert_eq!(facts.mode(), ComposerMode::Ordinary);
                                break;
                            }
                        }
                        Update::Failure(error) => panic!("{error}"),
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
        assert_eq!(echoed, [1, 2]);
        assert_eq!(
            fs::read_to_string(root.path().join("workspace/native-wire"))
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            ["start", "callback-fixture:idle-command", "continue"]
        );
        server.kill().await.unwrap();
    })
    .await
    .expect("ordinary input stalled behind a live command or its result");
}

pub(super) async fn check() {
    idle_command().await;
    tokio::time::timeout(Duration::from_secs(55), run())
        .await
        .expect("callback batches timed out");
    tokio::time::timeout(Duration::from_secs(25), grouped())
        .await
        .expect("grouped Pi delegation timed out");
    println!("Pi callback batches: 16+4 commands, 3+1 children across turns, explicit group reattach, byte cutoff, silence and paged replay");
}

async fn run() {
    let root = tempfile::tempdir().unwrap();
    let (endpoint, mut server, mut client, target) = queue_fixture(root.path()).await;
    fs::write(root.path().join("workspace/callback-steering"), []).unwrap();
    client
        .send(&ClientMessage::Attach { target })
        .await
        .unwrap();
    let ServerMessage::Attached {
        conversation,
        control,
        ..
    } = next(&mut client).await
    else {
        panic!()
    };
    let mut binding = None;
    let mut live_batches = Vec::new();
    let mut live_notices = BTreeSet::new();
    for (i, (scenario, sizes, added, removed)) in [
        ("steered", &[1, 1][..], 0, 0),
        ("children-first", &[][..], 0, 0),
        ("children-rest", &[3, 1][..], 0, 0),
        ("silent", &[16, 4][..], 2, 1),
        ("tool", &[16, 4][..], 1, 1),
        ("answer", &[16, 4][..], 1, 1),
        ("bytes", &[7, 1][..], 2, 1),
        ("failed", &[1][..], 0, 0),
        ("aborted", &[1][..], 0, 0),
    ]
    .into_iter()
    .enumerate()
    {
        let admitted = root.path().join("workspace/admitted");
        let _ = fs::remove_file(&admitted);
        client
            .send(&ClientMessage::Act {
                generation: control.generation,
                id: 1 + 2 * i as u64,
                binding,
                action: submit(
                    &format!("callback-fixture:{scenario}"),
                    PromptDelivery::Asap,
                ),
            })
            .await
            .unwrap();
        let (mut groups, mut adds, mut removals, mut finished) = (0, 0, 0, 0);
        let runs = if scenario == "steered" {
            1
        } else {
            sizes.len()
        };
        loop {
            let message = tokio::time::timeout(Duration::from_secs(10), next(&mut client))
                .await
                .unwrap_or_else(|_| panic!("{scenario}: stalled after {groups} callback batches"));
            let ServerMessage::Update { update, .. } = message else {
                continue;
            };
            match update {
                Update::Binding(current) => binding = current,
                Update::SubmissionEcho { .. } => fs::write(&admitted, []).unwrap(),
                Update::CallbackEntered(rows) => {
                    assert_eq!(rows.len(), sizes[groups], "{scenario}");
                    let lead = &rows[0].task;
                    assert!(rows.iter().all(|row| row.batch.as_ref() == Some(lead)));
                    if scenario == "children-rest" {
                        let labels = rows
                            .iter()
                            .map(|row| row.label.as_str())
                            .collect::<Vec<_>>();
                        if groups == 0 {
                            assert_eq!(labels, ["One", "Two", "Three"]);
                            fs::write(root.path().join("workspace/release-child"), []).unwrap();
                        } else {
                            assert_eq!(labels, ["Four"]);
                        }
                    } else {
                        assert!(
                            rows.iter()
                                .all(|row| row.label.starts_with("Probe")
                                    && row.command_log.is_some())
                        );
                    }
                    if scenario == "silent" && groups == 0 {
                        assert!(
                            rows.iter().any(|row| !row.succeeded),
                            "nonzero exit is not silent-callback failure"
                        );
                    }
                    if scenario == "steered" && groups == 0 {
                        fs::write(root.path().join("workspace/first-entered"), []).unwrap();
                    } else if scenario == "steered" {
                        assert_eq!(finished, 0, "both callbacks must enter the same run");
                        assert_eq!(rows[0].label, "Probe01");
                        let tasks = Store::inspect_tasks(
                            Some(endpoint.state_dir().to_owned()),
                            ConversationId::parse(&conversation).unwrap(),
                            None,
                        )
                        .await
                        .unwrap();
                        assert_eq!(tasks.len(), 2);
                        assert!(tasks
                            .iter()
                            .all(|task| task.delivery_state == TaskDeliveryState::Delivered));
                        client
                            .send(&ClientMessage::Act {
                                generation: control.generation,
                                id: 2,
                                binding,
                                action: submit("user after callback", PromptDelivery::Asap),
                            })
                            .await
                            .unwrap();
                    }
                    live_batches.push(rows);
                    groups += 1;
                }
                Update::CallbackSilence { remove, add } => {
                    if let Some(remove) = remove {
                        assert!(live_notices.remove(&remove));
                        removals += 1;
                    }
                    if let Some(add) = add {
                        assert!(live_notices.insert(add));
                        adds += 1;
                    }
                }
                Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
                    if groups > finished && matches!(record.fact, TimelineFact::RunFinished) =>
                {
                    finished += 1
                }
                Update::Agent(AgentEvent::Session(SessionEvent::Status(
                    e_runtime::agent::AgentStatus::Idle,
                ))) if admitted.exists() && finished == runs && groups == sizes.len() => break,
                _ => {}
            }
        }
        assert_eq!((adds, removals), (added, removed), "{scenario}");
    }
    assert_eq!(
        live_notices.len(),
        2,
        "later user turns must not remove sealed notices"
    );
    let tasks = Store::inspect_tasks(
        Some(endpoint.state_dir().to_owned()),
        ConversationId::parse(&conversation).unwrap(),
        None,
    )
    .await
    .unwrap();
    assert!(
        !tasks.is_empty()
            && tasks
                .iter()
                .all(|task| task.delivery_state == TaskDeliveryState::Consumed)
    );
    let mut reopened = endpoint.connect().await.unwrap();
    reopened
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: Some(unretained_cursor()),
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        mode: AttachMode::Snapshot { state_events, .. },
        ..
    } = next(&mut reopened).await
    else {
        panic!("expected replacement history")
    };
    let mut first = true;
    let mut replay = Vec::new();
    let mut replay_notices = BTreeSet::new();
    loop {
        let ServerMessage::History { before, entries } = next(&mut reopened).await else {
            panic!("expected page")
        };
        for entry in entries.into_iter().rev() {
            match entry.fact {
                HistoryFact::CallbackBatch(rows) => replay.push(rows),
                HistoryFact::CallbackSilent => {
                    replay_notices.insert(entry.sequence);
                }
                _ => {}
            }
        }
        if first {
            for _ in 0..state_events {
                next(&mut reopened).await;
            }
            first = false;
        }
        let Some(before) = before else { break };
        reopened
            .send(&ClientMessage::Older { before })
            .await
            .unwrap();
    }
    replay.reverse();
    assert_eq!(replay, live_batches);
    assert_eq!(replay_notices, live_notices);
    server.kill().await.unwrap();

    let store = Store::open(Some(endpoint.state_dir().to_owned()))
        .await
        .unwrap();
    let lease = store
        .acquire(ConversationId::parse(&conversation).unwrap())
        .await
        .unwrap();
    let through = lease.watermark().await.unwrap();
    let mut after = Default::default();
    loop {
        let page = lease.records(through, after).await.unwrap();
        assert!(page.records.iter().all(|(_, record)| !matches!(
            record.content,
            RecordContent::CallbackBatch { .. } | RecordContent::CallbackSilent { .. }
        )));
        let Some(next) = page.next_after else { break };
        after = next;
    }
    let context = lease
        .context_records(Default::default(), through)
        .await
        .unwrap();
    assert!(context.iter().all(
        |record| !record.body.contains("e_command_result") && !record.body.contains("Probe00")
    ));
}

async fn grouped() {
    let root = tempfile::tempdir().unwrap();
    let (endpoint, mut server, mut client, target) = queue_fixture(root.path()).await;
    client
        .send(&ClientMessage::Attach { target })
        .await
        .unwrap();
    let ServerMessage::Attached {
        conversation,
        control,
        ..
    } = next(&mut client).await
    else {
        panic!("missing attachment")
    };
    client
        .send(&ClientMessage::Act {
            generation: control.generation,
            id: 1,
            binding: None,
            action: submit("callback-fixture:grouped", PromptDelivery::Asap),
        })
        .await
        .unwrap();
    let mut members = Vec::new();
    loop {
        let ServerMessage::Update { update, .. } = next(&mut client).await else {
            continue;
        };
        match update {
            Update::SubmissionEcho { .. } => {
                fs::write(root.path().join("workspace/admitted"), []).unwrap()
            }
            Update::ChildTask(row) if !members.contains(&row.task) => {
                members.push(row.task);
                if members.len() == 2 {
                    let (_, snapshot) = e_runtime::session_client::attach(
                        endpoint.connect().await.unwrap(),
                        AttachTarget::Existing {
                            conversation: conversation.clone(),
                            cursor: Some(unretained_cursor()),
                        },
                        e_runtime::session_client::Advertisement::Standard,
                    )
                    .await
                    .unwrap();
                    assert_eq!(
                        snapshot
                            .child_tasks
                            .into_iter()
                            .map(|row| row.task)
                            .collect::<Vec<_>>(),
                        members
                    );
                    fs::write(root.path().join("workspace/group-observed"), []).unwrap();
                }
            }
            Update::CallbackEntered(rows) => {
                assert_eq!(
                    rows.iter()
                        .map(|row| row.label.as_str())
                        .collect::<Vec<_>>(),
                    ["First", "Second"]
                );
                assert!(rows.iter().map(|row| &row.task).eq(&members));
                assert!(rows
                    .iter()
                    .all(|row| row.succeeded && row.batch.as_ref() == Some(&members[0])));
                break;
            }
            Update::Failure(error) => panic!("{error}"),
            _ => {}
        }
    }
    while !matches!(
        next(&mut client).await,
        ServerMessage::Update {
            update: Update::Agent(AgentEvent::Session(SessionEvent::Status(
                e_runtime::agent::AgentStatus::Idle
            ))),
            ..
        }
    ) {}
    let conversation = ConversationId::parse(&conversation).unwrap();
    loop {
        let tasks = Store::read_task_list(endpoint.state_dir().to_owned(), conversation.clone())
            .await
            .unwrap();
        assert_eq!(tasks.len(), 2);
        if tasks
            .iter()
            .all(|row| row.delivery_state == TaskDeliveryState::Consumed)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    server.kill().await.unwrap();
    let store = Store::open(Some(endpoint.state_dir().to_owned()))
        .await
        .unwrap();
    let lease = store.acquire(conversation).await.unwrap();
    let binding = lease
        .bindings()
        .await
        .unwrap()
        .into_iter()
        .find(|b| b.agent_instance == "pi")
        .unwrap();
    assert!(
        lease
            .native_context_seal(binding.id)
            .await
            .unwrap()
            .is_some(),
        "settled delegation must keep native resume available"
    );
}

fn grouped_native(bridge: &TaskBridge) {
    let tools: Vec<Value> =
        serde_json::from_str(&std::env::var("EAGENT_APP_BRIDGE_TOOLS").unwrap()).unwrap();
    let tool = tools
        .iter()
        .find(|tool| tool["name"] == "e_delegate_batch")
        .unwrap();
    assert_eq!(
        tool["parameters"]["properties"]["tasks"]["items"]["required"],
        json!(["agent", "prompt"])
    );
    let accepted = bridge.ok(
        json!({"action":tool["action"], "call_id":"pi-group", "tasks":[
            {"agent":"codex", "prompt":CHILD_BRIEF, "label":"First"},
            {"agent":"codex", "prompt":CHILD_BRIEF, "label":"Second"}
        ]}),
    );
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&bridge.session)
        .unwrap();
    for entry in [
        json!({"type":"message","id":"u1","parentId":null,"message":{"role":"user","content":"callback-fixture:grouped"}}),
        json!({"type":"message","id":"a1","parentId":"u1","message":{"role":"assistant","content":"Accepted grouped delegation"}}),
    ] {
        writeln!(file, "{entry}").unwrap();
    }
    finish_pi_turn("Accepted grouped delegation");
    wait_for_file("group-observed");
    let delivery = bridge.ok(json!({"action":"receive"}));
    let rows = payloads(&delivery, "e_task_result");
    assert_eq!(
        json!(rows.iter().map(|row| &row["task_id"]).collect::<Vec<_>>()),
        accepted["task_ids"]
    );
    callback_start(&delivery);
    TaskBridge::callback_entry(&delivery["task_id"], delivery["receipt"].as_str().unwrap());
    emit(json!({"type":"turn_start"}));
    writeln!(file, "{}", json!({"type":"custom_message","id":"result","parentId":"a1","customType":"pie-app-task-result","details":{"task_id":delivery["task_id"],"receipt":delivery["receipt"],"session":"fixture-id"},"content":delivery["content"]})).unwrap();
    writeln!(
        file,
        "{}",
        json!({"type":"message","id":"a2","parentId":"result","message":{"role":"assistant","content":"Received both children"}})
    )
    .unwrap();
    bridge.ok(
        json!({"action":"receipt", "task_id":delivery["task_id"], "receipt":delivery["receipt"]}),
    );
    finish_pi_turn("Received both children");
}

fn independent_children(bridge: &TaskBridge, first: bool) {
    let launch = |label: &str, prompt: &str| {
        bridge.ok(json!({"action":"delegate", "agent":"codex", "call_id":label, "label":label, "prompt":prompt}))
    };
    let labels: &[&str] = if first { &["One"] } else { &["Two", "Three"] };
    for label in labels {
        let task = launch(label, CHILD_BRIEF);
        while bridge.ok(json!({"action":"status", "task_id":task["task_id"]}))["status"]
            != "completed"
        {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    if first {
        finish_pi_turn("One child finished before a receiver registered");
        return;
    }
    launch("Four", "Wait for queued callbacks");
    wait_for_file("holding-child");
    finish_pi_turn("Waiting for the remaining child");
    for size in [3, 1] {
        let delivery = bridge.ok(json!({"action":"receive"}));
        let rows = payloads(&delivery, "e_task_result");
        assert_eq!(rows.len(), size);
        assert!(rows.iter().all(|row| row["result"] == CHILD_ANSWER));
        callback_start(&delivery);
        TaskBridge::callback_entry(&delivery["task_id"], delivery["receipt"].as_str().unwrap());
        emit(json!({"type":"turn_start"}));
        bridge.ok(json!({"action":"receipt", "task_id":delivery["task_id"], "receipt":delivery["receipt"]}));
        finish_pi_turn("Received results");
    }
}

pub(super) fn native(scenario: &str, bridge: TaskBridge) {
    let scenario = scenario.to_owned();
    std::thread::spawn(move || {
        wait_for_file("admitted");
        if scenario.starts_with("children-") {
            independent_children(&bridge, scenario == "children-first");
            return;
        }
        if scenario == "grouped" {
            grouped_native(&bridge);
            return;
        }
        let sizes: &[usize] = match scenario.as_str() {
            "silent" | "answer" | "tool" => &[16, 4],
            "bytes" => &[7, 1],
            "steered" => &[1, 1],
            "failed" | "aborted" | "idle-command" => &[1],
            _ => panic!("unexpected scenario"),
        };
        let mut expected = std::collections::BTreeMap::new();
        for i in 0..sizes.iter().sum::<usize>() {
            if scenario == "steered" && i == 1 {
                wait_for_file("first-entered");
            }
            let label = format!("Probe{i:02}");
            let task = bridge.ok(
                json!({"action":"command", "call_id":label, "label":label, "command":"fixture"}),
            )["task_id"]
                .as_str()
                .unwrap()
                .to_owned();
            if scenario == "idle-command" {
                finish_pi_turn("Command continues in background");
                wait_for_file("second-entered");
            }
            let output = if scenario == "bytes" {
                "a".repeat(8192)
            } else {
                "</e_command_result>".into()
            };
            bridge.ok(json!({"action":"command_output", "task_id":task, "output":output, "replace":true, "finished":true, "exit_code":if i == 0 { 7 } else { 0 }}));
            while scenario != "idle-command"
                && matches!(
                    bridge.ok(json!({"action":"status", "task_id":task}))["status"].as_str(),
                    Some("queued" | "running")
                )
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            expected.insert(task, label);
        }
        if scenario == "steered" {
            // Only the active steering handler can finish this run.
            return;
        }
        if scenario != "idle-command" {
            finish_pi_turn("Queued all callback fixture commands");
        }
        for (i, &size) in sizes.iter().enumerate() {
            let delivery = bridge.ok(json!({"action":"receive"}));
            callback_start(&delivery);
            TaskBridge::callback_entry(&delivery["task_id"], delivery["receipt"].as_str().unwrap());
            emit(json!({"type":"turn_start"}));
            let content = delivery["content"].as_str().unwrap();
            assert!(content.len() <= 64 * 1024);
            assert_eq!(content.matches("</e_command_result>").count(), size);
            let rows = payloads(&delivery, "e_command_result");
            assert_eq!(rows.len(), size);
            assert_eq!(rows[0]["task_id"], delivery["task_id"]);
            for row in rows {
                assert_eq!(row["agent"], "command");
                assert_eq!(
                    row["label"],
                    expected.remove(row["task_id"].as_str().unwrap()).unwrap()
                );
            }
            let receipt = json!({"action":"receipt", "task_id":delivery["task_id"], "receipt":delivery["receipt"]});
            if i != 0 || sizes.len() == 1 {
                bridge.ok(receipt.clone());
            }
            match (scenario.as_str(), i) {
                ("tool", 1) => {
                    emit(
                        json!({"type":"tool_execution_start","toolCallId":"look","toolName":"read","args":{"path":"marker.txt"}}),
                    );
                    emit(
                        json!({"type":"tool_execution_end","toolCallId":"look","toolName":"read","result":{"content":[{"type":"text","text":"tool result"}]},"isError":false}),
                    );
                    finish_pi_turn("");
                }
                ("answer", 1) => finish_pi_turn("Visible callback answer"),
                ("failed" | "aborted", _) => {
                    let message = json!({"role":"assistant","content":[],"stopReason":if scenario == "failed" { "length" } else { "stop" }});
                    emit(json!({"type":"message_end","message":message}));
                    emit(json!({"type":"turn_end","message":message}));
                    emit(json!({"type":"agent_settled","aborted":scenario == "aborted"}));
                }
                _ => finish_pi_turn(" \t "),
            }
            if i == 0 && sizes.len() > 1 {
                bridge.ok(receipt);
            }
        }
        assert!(expected.is_empty());
    });
}
