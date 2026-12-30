use super::*;

pub(super) const REVIEW: i32 = 107;
const INITIAL: &str = "queue-initial";
const FIRST: &str = "queue-first";
const SECOND: &str = "queue-second";
const UNKNOWN: &str = "queue-unknown";
const HELD: &str = "queue-held";
const REVIEW_GATE: &str = "queue-review";
const AFTER_UNRELATED: &str = "foreign completion observed";

pub(super) async fn after_turn() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join("queue-fixture"), []).unwrap();
    let log = temp.path().join("fixture.log");
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let (mut server, mut controller) = start_shared_server(&endpoint, &log).await;
    controller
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
        stream,
        ..
    } = shared_message(&mut controller).await
    else {
        panic!("expected a new Codex attachment");
    };
    controller
        .send(&ClientMessage::Act {
            generation: control.generation,
            id: 1,
            binding: None,
            action: submit(INITIAL, PromptDelivery::Asap),
        })
        .await
        .unwrap();
    let binding = loop {
        if let ServerMessage::Update {
            update: Update::Binding(Some(binding)),
            ..
        } = shared_message(&mut controller).await
        {
            break binding;
        }
    };
    wait_chunk(&mut controller, INITIAL).await;

    let generation = control.generation;
    let queue = |text: &str| submit(text, PromptDelivery::AfterTurn);
    act(
        &mut controller,
        generation - 1,
        2,
        binding,
        queue("stale queue insertion"),
        Some("Stale control generation"),
    )
    .await;
    let original = "second before edit";
    for (id, text) in (3..).zip([FIRST, original, "discard", UNKNOWN]) {
        act(&mut controller, generation, id, binding, queue(text), None).await;
    }
    let edit = |text: &str| Action::EditQueuedPrompt {
        submission: 3,
        expected: original.into(),
        text: text.into(),
    };
    act(&mut controller, generation, 7, binding, edit(SECOND), None).await;
    act(
        &mut controller,
        generation,
        8,
        binding,
        edit("stale replacement"),
        Some("Message changed or no longer waiting. Edit not applied."),
    )
    .await;
    let remove = |submission, expected: &str| Action::RemoveQueuedPrompt {
        submission,
        expected: expected.into(),
    };
    act(
        &mut controller,
        generation,
        9,
        binding,
        remove(3, original),
        Some("Message changed or no longer waiting. Not removed."),
    )
    .await;
    act(
        &mut controller,
        generation,
        10,
        binding,
        remove(4, "discard"),
        None,
    )
    .await;
    act(&mut controller, generation, 11, binding, queue(HELD), None).await;
    let mut observer = attach(&endpoint, &conversation, None).await;
    assert!(matches!(shared_message(&mut observer).await,
        ServerMessage::Attached { control, .. } if !control.controller && control.generation == generation));
    act(
        &mut observer,
        generation,
        1,
        binding,
        Action::CancelQueuedPrompt { submission: 6 },
        Some("Observer cannot modify this conversation"),
    )
    .await;
    drop(observer);

    let sql = rusqlite::Connection::open_with_flags(
        endpoint.state_dir().join("history.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let states = || {
        let mut query = sql
            .prepare("SELECT state FROM deliveries WHERE conversation = ? AND run IS NOT NULL ORDER BY rowid")
            .unwrap();
        query
            .query_map([&conversation], |row| row.get::<_, i64>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    let accepted = DeliveryState::Accepted as i64;
    let settled = DeliveryState::Settled as i64;
    fs::write(cwd.join(REVIEW_GATE), []).unwrap();
    let approval = loop {
        if let ServerMessage::Update {
            update:
                Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                    review: Some(review),
                    ..
                })),
            ..
        } = shared_message(&mut controller).await
        {
            break review.key;
        }
    };
    // This owned chunk follows the foreign completion on the same JSONL stream.
    wait_chunk(&mut controller, AFTER_UNRELATED).await;
    assert_eq!(
        states(),
        [accepted],
        "dispatch while Codex approval pending"
    );
    act(
        &mut controller,
        generation,
        12,
        binding,
        Action::DecideApproval {
            key: approval,
            decision: ApprovalDecision::Approve,
        },
        None,
    )
    .await;
    wait_chunk(&mut controller, "approval answered").await;
    assert_eq!(
        states(),
        [accepted],
        "approval answer is not turn settlement"
    );

    finish(&cwd, INITIAL);
    loop {
        if matches!(shared_message(&mut controller).await, ServerMessage::Update {
            update: Update::Submissions(entries), ..
        } if entries.first().is_some_and(|entry| entry.id == 2 && entry.phase == SubmissionPhase::Dispatched))
        {
            break;
        }
    }
    // The edit still matches the body, but the native dispatch already owns it.
    act(
        &mut controller,
        generation,
        13,
        binding,
        Action::EditQueuedPrompt {
            submission: 2,
            expected: FIRST.into(),
            text: "too late".into(),
        },
        Some("Message changed or no longer waiting. Edit not applied."),
    )
    .await;
    fs::write(cwd.join("admit-first"), []).unwrap();
    // FIRST's owned chunk follows a duplicate completion of INITIAL.
    let sequence = wait_chunk(&mut controller, FIRST).await;
    assert_eq!(
        states(),
        [settled, accepted],
        "retired turn released the next entry"
    );
    controller.send(&ClientMessage::Detach).await.unwrap();
    drop(controller);
    wait_for_detach(&endpoint, &conversation).await;
    finish(&cwd, FIRST);
    while states() != [settled, settled, accepted] {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    finish(&cwd, SECOND);
    let final_states = [settled, settled, settled, DeliveryState::Uncertain as i64];
    // The uncertain row is written before dispatch; also require a native receipt.
    while states() != final_states
        || !fs::read_to_string(&log)
            .unwrap()
            .lines()
            .any(|line| line == UNKNOWN)
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let mut rejoined = attach(
        &endpoint,
        &conversation,
        Some(Cursor {
            stream,
            sequence,
            before: None,
        }),
    )
    .await;
    assert!(matches!(
        shared_message(&mut rejoined).await,
        ServerMessage::Attached {
            mode: AttachMode::Resume,
            ..
        }
    ));
    let mut retained = Vec::new();
    let mut disconnected = false;
    loop {
        match shared_frame(&mut rejoined).await {
            ServerMessage::Update {
                update: Update::Submissions(entries),
                ..
            } => retained = entries,
            ServerMessage::Update {
                update: Update::Failure(message),
                ..
            } => {
                disconnected |= message == e_runtime::shared_session::RecoveryState::DISCONNECTED;
            }
            ServerMessage::Update {
                update: Update::Binding(None),
                ..
            } => break,
            _ => {}
        }
    }
    assert!(
        disconnected,
        "binding retired without reporting the lost start reply"
    );
    assert_eq!(
        retained
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>(),
        [UNKNOWN, HELD]
    );
    assert_eq!(retained[0].phase, SubmissionPhase::Uncertain);
    assert_eq!(states(), final_states);
    assert_eq!(
        fs::read_to_string(log).unwrap().lines().collect::<Vec<_>>(),
        ["spawned", INITIAL, FIRST, SECOND, UNKNOWN],
        "native dispatch repeated or overtook a blocked entry"
    );
    server.kill().await.unwrap();
    println!("Shared Codex: matched turn completions advance the queue, ambiguity holds it");
}

async fn attach(endpoint: &Endpoint, conversation: &str, cursor: Option<Cursor>) -> Connection {
    let mut client = endpoint.connect().await.unwrap();
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.into(),
                cursor,
            },
        })
        .await
        .unwrap();
    client
}

async fn act(
    client: &mut Connection,
    generation: u64,
    id: u64,
    binding: Binding,
    action: Action,
    expected: Option<&str>,
) {
    client
        .send(&ClientMessage::Act {
            generation,
            id,
            binding: Some(binding),
            action,
        })
        .await
        .unwrap();
    loop {
        match shared_frame(client).await {
            ServerMessage::Reply { id: actual, error } => {
                assert_eq!((actual, error.as_deref()), (id, expected));
                return;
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

async fn wait_chunk(client: &mut Connection, marker: &str) -> u64 {
    loop {
        if let ServerMessage::Update {
            update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
            sequence,
        } = shared_message(client).await
        {
            if matches!(record.fact, TimelineFact::AssistantChunk { text, .. } if text == marker) {
                return sequence;
            }
        }
    }
}

fn finish_gate(prompt: &str) -> String {
    format!("finish-{prompt}")
}

fn finish(cwd: &std::path::Path, prompt: &str) {
    fs::write(cwd.join(finish_gate(prompt)), []).unwrap();
}

pub(super) fn native_turn(rpc: &Value, thread: &str, prompt: &str) {
    mark(prompt);
    let turn = |id, status| json!({"id":id,"status":status,"items":[]});
    if prompt == UNKNOWN {
        // Neither early notice can substitute for the missing turn/start reply.
        notify(
            "turn/started",
            json!({"threadId":thread,"turn":turn(prompt,"inProgress")}),
        );
        completed(thread, prompt);
        std::process::exit(2);
    }
    if prompt == FIRST {
        wait_for_gate("admit-first");
        notify(
            "turn/started",
            json!({"threadId":thread,"turn":turn("foreign-early-turn","inProgress")}),
        );
    }
    reply(rpc, json!({"turn":turn(prompt,"inProgress")}));
    if prompt == FIRST {
        completed(thread, INITIAL);
    }
    chunk(thread, prompt, prompt);
    match prompt {
        INITIAL => {
            wait_for_gate(REVIEW_GATE);
            let cwd = std::env::current_dir().unwrap();
            emit(
                json!({"id":REVIEW,"method":"item/commandExecution/requestApproval","params":{"threadId":thread,"turnId":INITIAL,"itemId":"review","cwd":cwd,"command":"echo queue review","reason":"Fixture only; no command executes"}}),
            );
            completed("unrelated-thread", INITIAL);
            chunk(thread, INITIAL, AFTER_UNRELATED);
        }
        FIRST | SECOND => {
            wait_for_gate(&finish_gate(prompt));
            completed(thread, prompt);
        }
        _ => panic!("unexpected queued native prompt {prompt}"),
    }
}

pub(super) fn native_decision(thread: &str, result: &Value) {
    assert_eq!(result["decision"], "accept");
    chunk(thread, INITIAL, "approval answered");
    wait_for_gate(&finish_gate(INITIAL));
    completed(thread, INITIAL);
}

fn completed(thread: &str, turn: &str) {
    notify(
        "turn/completed",
        json!({"threadId":thread,"turn":{"id":turn,"status":"completed","items":[]}}),
    );
}

fn chunk(thread: &str, turn: &str, text: &str) {
    notify(
        "item/agentMessage/delta",
        json!({"threadId":thread,"turnId":turn,"itemId":"agent-message","delta":text}),
    );
}
