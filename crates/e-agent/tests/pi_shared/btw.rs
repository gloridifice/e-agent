use super::*;
use e_runtime::shared_session::BtwState;

pub(super) async fn check() {
    tokio::time::timeout(Duration::from_secs(30), run())
        .await
        .expect("side questions timed out");
}

async fn run() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    let (_, mut server, mut client, target) = queue_fixture(temp.path()).await;
    fs::write(cwd.join("btw-fixture"), []).unwrap();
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
        panic!("attachment")
    };
    let generation = control.generation;
    client
        .send(&ClientMessage::Act {
            generation,
            id: 1,
            binding: None,
            action: submit("initial", PromptDelivery::Asap),
        })
        .await
        .unwrap();
    let mut binding = None;
    loop {
        match next(&mut client).await {
            ServerMessage::Reply { error, .. } => assert_eq!(error, None),
            ServerMessage::Update {
                update: Update::Binding(value),
                ..
            } => binding = value,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                ..
            } if matches!(record.fact, TimelineFact::AutoCompactionStarted { .. }) => break,
            _ => {}
        }
    }
    let question = |n| Action::Btw {
        question: format!("private-marker-{n}"),
    };
    let mut positions = Vec::new();
    for id in 2..=4 {
        client
            .send(&ClientMessage::Act {
                generation,
                id,
                binding,
                action: question(id),
            })
            .await
            .unwrap();
        loop {
            match next(&mut client).await {
                ServerMessage::Update {
                    update: Update::Btw { sequence, exchange },
                    ..
                } => {
                    assert_eq!(exchange.state, BtwState::Pending);
                    assert_eq!(exchange.question, format!("private-marker-{id}"));
                    positions.push(sequence);
                }
                ServerMessage::Reply { error, .. } => {
                    assert_eq!(error, None);
                    break;
                }
                _ => {}
            }
        }
    }
    assert_eq!(positions.len(), 3);
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert_rejected(
        &mut client,
        generation,
        5,
        binding.unwrap(),
        question(5),
        "Three",
    )
    .await;
    fs::write(cwd.join("release-compaction"), []).unwrap();
    fs::write(cwd.join("release-initial"), []).unwrap();
    loop {
        if let ServerMessage::Update {
            update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
            ..
        } = next(&mut client).await
        {
            if let TimelineFact::AssistantMessage { text, .. } = record.fact {
                assert_eq!(text, "queue fixture finished");
                break;
            }
        }
    }
    for id in (2..=4).rev() {
        fs::write(cwd.join(format!("release-{id}")), []).unwrap();
        loop {
            match next(&mut client).await {
                ServerMessage::Update {
                    update: Update::Btw { sequence, exchange },
                    ..
                } => {
                    assert_eq!(sequence, positions[id - 2]);
                    assert_eq!(
                        exchange.state,
                        BtwState::Answered(format!("private-answer-{id}"))
                    );
                    break;
                }
                ServerMessage::Update {
                    update: Update::ChildTask(_) | Update::ChildSettled { .. },
                    ..
                } => panic!("side question created a task"),
                _ => {}
            }
        }
    }
    let binding = binding.unwrap();
    assert_eq!(
        act(&mut client, generation, 6, binding, question(6)).await,
        None
    );
    let failed = loop {
        if let ServerMessage::Update {
            update: Update::Btw { sequence, exchange },
            ..
        } = next(&mut client).await
        {
            assert_eq!(exchange.question, "private-marker-6");
            assert_eq!(exchange.state, BtwState::Failed("SYNTHETIC-FAILURE".into()));
            positions.push(sequence);
            break exchange.state;
        }
    };
    assert_eq!(
        act(&mut client, generation, 7, binding, question(7)).await,
        None
    );
    server.kill().await.unwrap();
    drop(client);
    let (_, mut server, mut observer) = start_queue_server(temp.path()).await;
    observer
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation,
                cursor: Some(unretained_cursor()),
            },
        })
        .await
        .unwrap();
    let mut expected = vec![
        (2, BtwState::Answered("private-answer-2".into())),
        (3, BtwState::Answered("private-answer-3".into())),
        (4, BtwState::Answered("private-answer-4".into())),
        (6, failed),
        (7, BtwState::Interrupted),
    ];
    while !expected.is_empty() {
        if let ServerMessage::History { before, entries } = next(&mut observer).await {
            for entry in entries.into_iter().rev() {
                if let HistoryFact::Btw(exchange) = entry.fact {
                    let (id, state) = expected.pop().unwrap();
                    assert_eq!(exchange.question, format!("private-marker-{id}"));
                    assert_eq!(exchange.state, state);
                    if id == 7 {
                        assert!(entry.sequence > *positions.last().unwrap());
                    } else {
                        assert_eq!(Some(entry.sequence), positions.pop());
                    }
                }
            }
            if !expected.is_empty() {
                observer
                    .send(&ClientMessage::Older {
                        before: before.unwrap(),
                    })
                    .await
                    .unwrap();
            }
        }
    }
    server.kill().await.unwrap();
}

pub(super) fn native(request: &Value) {
    let text = request["message"].as_str().unwrap();
    assert!(text.contains("initial"));
    assert!(
        text.contains("Inspect only")
            && text.contains("state-changing")
            && text.contains("delegate")
    );
    assert!(!text.contains("private-answer-"));
    assert_eq!(text.matches("private-marker-").count(), 1);
    let id = text
        .split_once("private-marker-")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    emit(json!({"type":"agent_start"}));
    emit(json!({"type":"message_end","message":{"role":"user","content":text}}));
    emit(json!({"type":"turn_start"}));
    if matches!(id, "6" | "7") {
        assert!(text.contains("queue fixture finished"));
        if id == "6" {
            let message = json!({"role":"assistant","content":[],"stopReason":"error","errorMessage":"SYNTHETIC-FAILURE"});
            emit(json!({"type":"message_end","message":message}));
            emit(json!({"type":"turn_end","message":message}));
            emit(json!({"type":"agent_settled"}));
        }
        return;
    }
    assert!(!text.contains("queue fixture finished"));
    emit(
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"looking up"}],"stopReason":"toolUse"}}),
    );
    wait_for_file(&format!("release-{id}"));
    finish_pi_turn(&format!("private-answer-{id}"));
}
