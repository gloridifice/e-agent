use super::*;
use std::path::Path;

pub(super) fn native_start(id: &Value, text: &str, thread: &str, results: &mut i32) {
    let coordinator = text.contains("<e_bot_data>");
    let callback = text.split_once("<e_bot_result>");
    let turn = if let Some((_, tail)) = callback {
        let task: Value =
            serde_json::from_str(tail.split_once("</e_bot_result>").unwrap().0).unwrap();
        let expected = ["first", "second", "new scope"][*results as usize];
        assert_eq!(
            task["title"], expected,
            "duplicate, retired or out-of-order result"
        );
        *results += 1;
        fs::write(format!("attempt-{results}"), []).unwrap();
        wait_for_gate(&format!("admit-{results}"));
        format!("wake-{results}")
    } else if coordinator {
        if text.ends_with("coordinate next") {
            "turn"
        } else if text.ends_with("resume review") {
            "review"
        } else {
            "manual"
        }
        .into()
    } else {
        "peer".into()
    };
    let state = |status: &str| json!({"id":turn,"status":status,"items":[]});
    reply(id, json!({"turn":state("inProgress")}));
    notify(
        "turn/started",
        json!({"threadId":thread,"turn":state("inProgress")}),
    );
    if coordinator && callback.is_none() {
        if !text.ends_with("resume review") {
            return;
        }
        wait_for_gate("release-review");
    } else if !coordinator {
        assert!(matches!(
            text,
            "first" | "second" | "retired" | "late" | "new scope"
        ));
        wait_for_gate(&format!("finish-{text}"));
    }
    notify(
        "turn/completed",
        json!({"threadId":thread,"turn":state("completed")}),
    );
}

async fn finish(store: &Store, cwd: &Path, title: &str, target: &ConversationId) {
    fs::write(cwd.join(format!("finish-{title}")), []).unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let row = store.bot_task_for(target.clone()).await.unwrap().unwrap();
            if row.state != TaskState::Running {
                assert_eq!(row.state, TaskState::Completed);
                assert!(!row.delivered);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

pub(super) async fn run(endpoint: &Endpoint, store: &Store, cwd: &Path, owner: &str) {
    fs::write(cwd.join("outbox"), []).unwrap();
    let (mut server, mut client) = start_shared_server(endpoint, &cwd.join("outbox.log")).await;
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: owner.into(),
                cursor: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached { mut control, .. } = shared_message(&mut client).await else {
        panic!()
    };
    request(
        &mut client,
        control,
        None,
        1,
        submit("coordinate", PromptDelivery::AfterTurn),
        None,
    )
    .await;
    let binding = Some(shared_routes::binding(&mut client).await);
    admitted(&mut client).await;
    let bridge: Value =
        serde_json::from_slice(&fs::read(cwd.join("managed-endpoint.json")).unwrap()).unwrap();
    let launch = |n, title: &str| {
        let (ok, task) = tool(
            &bridge,
            n,
            "e_bot",
            json!({"operation":"launch","agent":"codex","provider":"test","model":"fixture-model","title":title,"prompt":title}),
        );
        assert!(ok, "{task}");
        ConversationId::parse(task["conversation"].as_str().unwrap()).unwrap()
    };
    let first = launch(120, "first");
    let second = launch(121, "second");
    finish(store, cwd, "first", &first).await;
    request(&mut client, control, binding, 2, Action::StopMain, None).await;
    settled(&mut client).await;
    finish(store, cwd, "second", &second).await;
    assert!(!cwd.join("attempt-1").exists(), "offered while paused");
    request(
        &mut client,
        control,
        binding,
        3,
        Action::ResumeCallbacks,
        None,
    )
    .await;
    for (n, target) in [(1, first), (2, second)] {
        tokio::time::timeout(Duration::from_secs(8), async {
            while !cwd.join(format!("attempt-{n}")).exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            !store
                .bot_task_for(target.clone())
                .await
                .unwrap()
                .unwrap()
                .delivered
        );
        if n == 1 {
            // The native peer has the input but has not yet acknowledged it.
            drop(client);
            let _watch = wait_for_detach(endpoint, owner).await;
            client = endpoint.connect().await.unwrap();
            client
                .send(&ClientMessage::Attach {
                    target: AttachTarget::Existing {
                        conversation: owner.into(),
                        cursor: None,
                    },
                })
                .await
                .unwrap();
            let ServerMessage::Attached {
                control: next,
                binding: mut current,
                mut sequence,
                replay_through,
                ..
            } = shared_message(&mut client).await
            else {
                panic!()
            };
            assert!(next.controller && next.generation > control.generation);
            control = next;
            while sequence < replay_through {
                if let ServerMessage::Update {
                    sequence: next,
                    update,
                } = shared_message(&mut client).await
                {
                    if let Update::Binding(value) = update {
                        current = value;
                    }
                    sequence = next;
                }
            }
            assert_eq!(current, binding);
        }
        fs::write(cwd.join(format!("admit-{n}")), []).unwrap();
        admitted(&mut client).await;
        settled(&mut client).await;
        assert!(store.bot_task_for(target).await.unwrap().unwrap().delivered);
    }
    request(
        &mut client,
        control,
        binding,
        4,
        submit("coordinate next", PromptDelivery::AfterTurn),
        None,
    )
    .await;
    admitted(&mut client).await;
    let retired = launch(122, "retired");
    let late = launch(123, "late");
    finish(store, cwd, "retired", &retired).await;
    request(&mut client, control, binding, 5, Action::StopAll, None).await;
    settled(&mut client).await;
    request(
        &mut client,
        control,
        binding,
        6,
        submit("resume review", PromptDelivery::AfterTurn),
        None,
    )
    .await;
    admitted(&mut client).await;
    finish(store, cwd, "late", &late).await;
    let fresh = launch(124, "new scope");
    finish(store, cwd, "new scope", &fresh).await;
    fs::write(cwd.join("admit-3"), []).unwrap();
    fs::write(cwd.join("release-review"), []).unwrap();
    admitted(&mut client).await;
    settled(&mut client).await;
    for target in [retired, late] {
        assert!(!store.bot_task_for(target).await.unwrap().unwrap().delivered);
    }
    assert!(store.bot_task_for(fresh).await.unwrap().unwrap().delivered);
    server.kill().await.unwrap();
}
