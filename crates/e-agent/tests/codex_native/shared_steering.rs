use super::*;

#[path = "steering_reuse.rs"]
mod steering_reuse;

const INITIAL: &str = "steering initial";
const STEER: &str = "owned steering text";
const UNKNOWN: &str = "unconfirmed steering text";
const REJECTED: &str = "rejected steering text";
const AFTER: &str = "after both operations";

pub(super) async fn controller_steering(echo_first: bool) {
    if let Some(root) = std::env::var_os("E_TEST_CODEX_STEERING_ROOT") {
        if !echo_first {
            steering_reuse::run(root.into()).await;
        }
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join("steering-fixture"), []).unwrap();
    if echo_first {
        fs::write(cwd.join("steer-echo-first"), []).unwrap();
    }
    let log = temp.path().join("fixture.log");
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let (mut server, mut a) = start_shared_server(&endpoint, &log).await;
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
        conversation,
        control,
        ..
    } = shared_message(&mut a).await
    else {
        panic!("missing new attachment");
    };
    let generation = control.generation;
    act(
        &mut a,
        generation,
        1,
        None,
        submit(INITIAL, PromptDelivery::Asap),
    )
    .await;
    wait_reply(&mut a, 1, None).await;
    let binding = loop {
        if let ServerMessage::Update {
            update: Update::Binding(Some(binding)),
            ..
        } = shared_message(&mut a).await
        {
            break binding;
        }
    };
    wait_chunk(&mut a, "initial turn active").await;
    act(
        &mut a,
        generation,
        2,
        Some(binding),
        submit(AFTER, PromptDelivery::AfterTurn),
    )
    .await;
    wait_reply(&mut a, 2, None).await;

    let (mut b, role) = attach_snapshot(&endpoint, &conversation, binding, None, &[INITIAL]).await;
    assert!(!role.controller);
    act(&mut b, generation, 1, Some(binding), steer("observer")).await;
    wait_reply(&mut b, 1, Some("Observer cannot modify")).await;
    let wrong = Binding {
        epoch: binding.epoch + 1,
        ..binding
    };
    act(&mut a, generation, 3, Some(wrong), steer("wrong binding")).await;
    wait_reply(&mut a, 3, Some("Stale native binding")).await;
    act(&mut a, generation, 4, Some(binding), steer(STEER)).await;
    wait_reply(&mut a, 4, None).await;
    // Neither native signal confirms consumption on its own.
    wait_chunk(&mut a, "one steering signal received").await;
    act(&mut a, generation, 4, Some(binding), steer("duplicate")).await;
    wait_reply(&mut a, 4, Some("Stale or duplicate request ID")).await;
    b.send(&ClientMessage::TakeControl { generation, id: 2 })
        .await
        .unwrap();
    wait_reply(&mut b, 2, None).await;
    act(
        &mut a,
        generation,
        5,
        Some(binding),
        steer("stale controller"),
    )
    .await;
    wait_reply(&mut a, 5, Some("Stale control generation")).await;
    act(
        &mut b,
        generation + 1,
        3,
        Some(binding),
        steer("do not overwrite"),
    )
    .await;
    wait_reply(&mut b, 3, None).await;
    act(
        &mut b,
        generation + 1,
        4,
        Some(binding),
        Action::CancelQueuedPrompt { submission: 3 },
    )
    .await;
    wait_reply(&mut b, 4, Some("No matching cancellable submission")).await;
    act(
        &mut b,
        generation + 1,
        5,
        Some(binding),
        Action::CancelQueuedPrompt { submission: 4 },
    )
    .await;
    wait_reply(&mut b, 5, None).await;
    act(
        &mut b,
        generation + 1,
        6,
        Some(binding),
        Action::WithdrawAsap {
            submission: 3,
            confirmation: None,
        },
    )
    .await;
    wait_reply(&mut b, 6, Some("does not support")).await;
    drop((a, b));
    wait_for_detach(&endpoint, &conversation).await;

    let sql = rusqlite::Connection::open_with_flags(
        endpoint.state_dir().join("history.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let states = || {
        let mut query = sql.prepare("SELECT state FROM deliveries WHERE conversation = ? AND run IS NOT NULL ORDER BY rowid").unwrap();
        query
            .query_map([&conversation], |row| row.get::<_, i64>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    let [accepted, uncertain, settled] = [
        DeliveryState::Accepted,
        DeliveryState::Uncertain,
        DeliveryState::Settled,
    ]
    .map(|state| state as i64);
    assert_eq!(states(), [accepted, uncertain]);
    let (mut c, role) = attach_snapshot(
        &endpoint,
        &conversation,
        binding,
        Some((STEER, SubmissionPhase::Dispatched)),
        &[INITIAL],
    )
    .await;
    assert!(role.controller);
    fs::write(cwd.join("consume-steering"), []).unwrap();
    loop {
        if let ServerMessage::Update {
            update: Update::SubmissionEcho { record, .. },
            ..
        } = shared_message(&mut c).await
        {
            if matches!(record.fact, TimelineFact::UserMessage { text, .. } if text == STEER) {
                break;
            }
        }
    }
    assert_eq!(
        states(),
        [accepted, accepted],
        "consumption is not run settlement"
    );

    let (_observer, observed) =
        attach_snapshot(&endpoint, &conversation, binding, None, &[INITIAL, STEER]).await;
    assert!(!observed.controller);
    let (text, outcome, expected_states) = if echo_first {
        (
            REJECTED,
            SubmissionPhase::Failed,
            [accepted, accepted, DeliveryState::Rejected as i64],
        )
    } else {
        (
            UNKNOWN,
            SubmissionPhase::Uncertain,
            [settled, settled, uncertain],
        )
    };
    act(&mut c, role.generation, 1, Some(binding), steer(text)).await;
    let mut observed_outcome = false;
    let mut checked_snapshot = false;
    while !observed_outcome || !checked_snapshot {
        let check_snapshot = match shared_frame(&mut c).await {
            ServerMessage::Update {
                update: Update::Submissions(entries),
                ..
            } => {
                observed_outcome |= entries
                    .iter()
                    .any(|entry| entry.text == text && entry.phase == outcome);
                echo_first && observed_outcome
            }
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    })),
                ..
            } => {
                assert!(!echo_first, "a steering rejection is not a turn end");
                true
            }
            ServerMessage::Update {
                update: Update::Binding(None),
                ..
            } => panic!("missing steering consumption must not retire a healthy binding"),
            _ => false,
        };
        if check_snapshot {
            assert_eq!(states(), expected_states);
            attach_snapshot(
                &endpoint,
                &conversation,
                binding,
                Some((text, outcome)),
                &[INITIAL, STEER],
            )
            .await;
            checked_snapshot = true;
        }
    }
    assert_eq!(
        fs::read_to_string(&log)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["spawned", INITIAL, STEER, text]
    );
    server.kill().await.unwrap();
    println!("Shared Codex: owned steering, takeover fences, detach/snapshot, and {outcome:?} consumption passed");
}

fn steer(text: &str) -> Action {
    submit(text, PromptDelivery::Asap)
}

async fn attach_snapshot(
    endpoint: &Endpoint,
    conversation: &str,
    binding: Binding,
    steering: Option<(&str, SubmissionPhase)>,
    expected_users: &[&str],
) -> (Connection, Control) {
    let mut client = endpoint.connect().await.unwrap();
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.into(),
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
        control,
        mode: AttachMode::Snapshot { state_events, .. },
        binding: Some(actual),
        ..
    } = shared_message(&mut client).await
    else {
        panic!("missing snapshot");
    };
    assert_eq!(actual, binding);
    let ServerMessage::History { entries, .. } = shared_message(&mut client).await else {
        panic!("missing history");
    };
    let users: Vec<_> = entries
        .into_iter()
        .filter_map(|entry| match entry.fact {
            HistoryFact::User(text) => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(
        users, expected_users,
        "only consumed inputs appear once in durable history"
    );
    let mut queued = Vec::new();
    for _ in 0..state_events {
        if let ServerMessage::SnapshotSubmissions { entries } = shared_message(&mut client).await {
            queued = entries;
        }
    }
    assert!(queued
        .iter()
        .any(|entry| entry.text == AFTER && entry.delivery == PromptDelivery::AfterTurn));
    assert_eq!(
        queued
            .iter()
            .filter(|entry| entry.delivery == PromptDelivery::Asap)
            .map(|entry| (entry.text.as_str(), entry.phase))
            .collect::<Vec<_>>(),
        steering.as_slice()
    );
    (client, control)
}

async fn act(
    client: &mut Connection,
    generation: u64,
    id: u64,
    binding: Option<Binding>,
    action: Action,
) {
    client
        .send(&ClientMessage::Act {
            generation,
            id,
            binding,
            action,
        })
        .await
        .unwrap();
}

async fn wait_reply(client: &mut Connection, id: u64, expected: Option<&str>) -> Option<String> {
    loop {
        match shared_frame(client).await {
            ServerMessage::Reply { id: actual, error } => {
                assert_eq!(actual, id);
                assert!(
                    match (&error, expected) {
                        (None, None) => true,
                        (Some(error), Some(expected)) => error.contains(expected),
                        _ => false,
                    },
                    "unexpected reply: {error:?}, expected {expected:?}"
                );
                return error;
            }
            ServerMessage::Error { message }
            | ServerMessage::Update {
                update: Update::Failure(message),
                ..
            } => panic!("{message}"),
            _ => {}
        }
    }
}

async fn wait_chunk(client: &mut Connection, expected: &str) {
    loop {
        match shared_message(client).await {
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                ..
            } => {
                if matches!(record.fact, TimelineFact::AssistantChunk { text, .. } if text == expected)
                {
                    break;
                }
            }
            ServerMessage::Reply { id, .. } => panic!("premature reply for {id}"),
            _ => {}
        }
    }
}

pub(super) fn native_start(id: &Value, params: &Value, thread: &str) {
    let text = params["input"][0]["text"].as_str().unwrap();
    mark(text);
    assert_eq!(
        text, INITIAL,
        "a separate turn must not stand in for steering"
    );
    reply(id, json!({"turn":turn("inProgress")}));
    let client = params["clientUserMessageId"]
        .as_str()
        .expect("unqualified native client identity");
    user_item("completed", thread, "turn", "initial-user", client, text);
    chunk(thread, "initial turn active");
}

pub(super) fn native_steer(id: &Value, params: &Value, thread: &str) {
    assert_eq!(params["threadId"], thread);
    assert_eq!(params["expectedTurnId"], "turn");
    let client = params["clientUserMessageId"]
        .as_str()
        .expect("missing steer identity");
    let text = params["input"][0]["text"].as_str().unwrap();
    mark(text);
    match text {
        STEER => {
            let echo_first = std::path::Path::new("steer-echo-first").exists();
            if !echo_first {
                reply(id, json!({"turnId":"turn"}));
            }
            user_item(
                "completed",
                "foreign-thread",
                "turn",
                "foreign-user",
                client,
                text,
            );
            user_item(
                "completed",
                thread,
                "foreign-turn",
                "foreign-user",
                client,
                text,
            );
            user_item("started", thread, "turn", "steered-user", client, text);
            if echo_first {
                user_item("completed", thread, "turn", "steered-user", client, text);
            }
            chunk(thread, "one steering signal received");
            wait_for_gate("consume-steering");
            if echo_first {
                reply(id, json!({"turnId":"turn"}));
            } else {
                user_item("completed", thread, "turn", "steered-user", client, text);
            }
            user_item("completed", thread, "turn", "steered-user", client, text);
        }
        UNKNOWN => {
            reply(id, json!({"turnId":"turn"}));
            notify("turn/completed", scoped(thread, "completed"));
        }
        REJECTED => {
            emit(json!({"id":id,"error":{"code":-32602,"message":"fixture rejected steering"}}))
        }
        _ => panic!("unexpected steer or replay: {text}"),
    }
}

fn user_item(phase: &str, thread: &str, turn: &str, item: &str, client: &str, text: &str) {
    notify(
        &format!("item/{phase}"),
        json!({"threadId":thread,"turnId":turn,"item":{
            "id":item,"type":"userMessage","clientId":client,
            "content":[{"type":"text","text":text}]
        }}),
    );
}

fn chunk(thread: &str, text: &str) {
    notify(
        "item/agentMessage/delta",
        json!({"threadId":thread,"turnId":"turn","itemId":"assistant","delta":text}),
    );
}
