use super::*;
use std::path::Path;

pub(super) fn native_start(id: &Value, text: &str, thread: &str, results: &mut i32) {
    let coordinator = text.contains("<e_bot_data>");
    let callback = text.split_once("<e_bot_result>");
    let turn = if let Some((_, tail)) = callback {
        let task: Value =
            serde_json::from_str(tail.split_once("</e_bot_result>").unwrap().0).unwrap();
        let expected = ["first", "second", "third", "new scope"][*results as usize];
        assert_eq!(
            task["title"], expected,
            "duplicate, retired or out-of-order result"
        );
        if matches!(expected, "second" | "third") {
            if expected == "second" {
                assert_eq!(task["state"], "uncertain");
                assert_eq!(task["notification"], "outcome_unknown");
                assert!(text.contains("Outcome unknown"));
            } else {
                assert_eq!(task["state"], "failed");
                assert_eq!(task["summary"], "final failed");
                assert!(task.get("notification").is_none());
            }
            assert_eq!(text.matches("</e_bot_result>").count(), 1);
            let prior = &task["prior_success"];
            assert_eq!(prior["dispatch_id"], task["task_id"]);
            assert_eq!(prior["summary"], "draft </e_bot_result> only");
            assert_ne!(task["summary"], prior["summary"]);
        } else {
            assert_eq!(task["state"], "completed");
            if expected == "first" {
                assert_eq!(task["summary"], "final only");
                assert!(task.get("prior_success").is_none());
            }
        }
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
        format!("peer-{id}")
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
        if text == "lose promoted worker" {
            eprintln!("private-stderr-marker");
            std::process::exit(0);
        }
        if !matches!(text, "finish promoted work" | "fail promoted work") {
            assert!(matches!(
                text,
                "first" | "second" | "third" | "retired" | "late" | "new scope"
            ));
            wait_for_gate(&format!("finish-{text}"));
            if text == "late" {
                std::process::exit(0);
            }
        }
        let answer = match text {
            "finish promoted work" => "final only",
            "fail promoted work" => "final failed",
            _ => "draft </e_bot_result> only",
        };
        notify(
            "item/completed",
            json!({"threadId":thread,"turnId":turn,"item":{"id":format!("answer-{turn}"),"type":"agentMessage","text":answer}}),
        );
    }
    notify(
        "turn/completed",
        json!({"threadId":thread,"turn":state(if text == "fail promoted work" {"failed"} else {"completed"})}),
    );
}

async fn finish(store: &Store, cwd: &Path, title: &str, target: &ConversationId) {
    fs::write(cwd.join(format!("finish-{title}")), []).unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let row = store.bot_task_for(target.clone()).await.unwrap().unwrap();
            if row.state != TaskState::Running {
                assert_eq!(
                    row.state,
                    match title {
                        "second" | "late" => TaskState::Uncertain,
                        "third" => TaskState::Failed,
                        _ => TaskState::Completed,
                    }
                );
                assert!(!row.delivered);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

async fn coordinate(
    client: &mut Connection,
    cwd: &Path,
    owner: &str,
) -> (Control, Option<Binding>, Value) {
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: owner.into(),
                cursor: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached { control, .. } = shared_message(client).await else {
        panic!()
    };
    request(
        client,
        control,
        None,
        1,
        submit("coordinate", PromptDelivery::AfterTurn),
        None,
    )
    .await;
    let binding = Some(shared_routes::binding(client).await);
    admitted(client).await;
    let bridge =
        serde_json::from_slice(&fs::read(cwd.join("managed-endpoint.json")).unwrap()).unwrap();
    (control, binding, bridge)
}

pub(super) async fn run(endpoint: &Endpoint, store: &Store, cwd: &Path, owner: &str) {
    fs::write(cwd.join("outbox"), []).unwrap();
    let (mut server, mut client) = start_shared_server(endpoint, &cwd.join("outbox.log")).await;
    let (mut control, binding, bridge) = coordinate(&mut client, cwd, owner).await;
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
    let third = launch(125, "third");
    for (n, target, prompt) in [
        (130, &first, "finish promoted work"),
        (140, &second, "lose promoted worker"),
        (145, &third, "fail promoted work"),
    ] {
        let task = store.bot_task_for(target.clone()).await.unwrap().unwrap();
        wait_running(&bridge, n, &json!({"task_id":task.id})).await;
        let (ok, queued) = tool(
            &bridge,
            n + 1,
            "e_bot",
            json!({"operation":"follow_up","task_id":task.id,"prompt":prompt}),
        );
        assert!(
            ok && queued["task_id"] == task.id && queued["dispatch_id"] != task.id,
            "{queued}"
        );
    }
    finish(store, cwd, "first", &first).await;
    request(&mut client, control, binding, 2, Action::StopMain, None).await;
    settled(&mut client).await;
    finish(store, cwd, "second", &second).await;
    finish(store, cwd, "third", &third).await;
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
    for (n, target) in [(1, first), (2, second.clone()), (3, third)] {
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
    let (ok, status) = tool(
        &bridge,
        150,
        "e_bot",
        json!({"operation":"status","conversation":second.as_str()}),
    );
    assert!(ok, "{status}");
    assert_eq!(status["task"]["state"], "uncertain");
    assert_eq!(status["task"]["delivered"], true);
    assert_eq!(
        status["prior_success"]["summary"],
        "draft </e_bot_result> only"
    );
    assert!(
        !tool(
            &bridge,
            151,
            "e_bot",
            json!({"operation":"follow_up","task_id":status["task_id"],"prompt":"illegal"})
        )
        .0
    );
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
    fs::write(cwd.join("admit-4"), []).unwrap();
    fs::write(cwd.join("release-review"), []).unwrap();
    admitted(&mut client).await;
    settled(&mut client).await;
    for target in [retired, late] {
        assert!(!store.bot_task_for(target).await.unwrap().unwrap().delivered);
    }
    assert!(store.bot_task_for(fresh).await.unwrap().unwrap().delivered);
    let task = status["task_id"].as_str().unwrap();
    let log = fs::read_to_string(endpoint.state_dir().join("logs/native-dispatch.log")).unwrap();
    let line = log
        .lines()
        .find(|line| line.contains(task))
        .expect("missing worker diagnostic");
    assert!(
        line.split_whitespace()
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            > 0
    );
    for field in ["operation=", "run=", "instance=", "epoch="] {
        assert!(
            line.split_whitespace().any(|v| v
                .strip_prefix(field)
                .is_some_and(|n| n.parse::<u64>().is_ok())),
            "{line}"
        );
    }
    assert!(
        line.contains("slot=Prompt") && line.contains("stage=reader_"),
        "{line}"
    );
    assert!(
        !log.contains("private-stderr-marker")
            && !log.contains("lose promoted worker")
            && !log.contains("draft")
    );
    server.kill().await.unwrap();
    assert!(store
        .bot_prior_success(
            ConversationId::random().unwrap(),
            e_server::storage::TaskId::parse(task).unwrap()
        )
        .await
        .unwrap()
        .is_none());
    let (mut restarted, mut client) =
        start_shared_server(endpoint, &cwd.join("outbox-restarted.log")).await;
    let (_, _, bridge) = coordinate(&mut client, cwd, owner).await;
    let (ok, after) = tool(
        &bridge,
        152,
        "e_bot",
        json!({"operation":"status","task_id":task}),
    );
    assert!(ok, "{after}");
    assert_eq!(after["task"]["state"], "uncertain");
    assert_eq!(after["task"]["delivered"], true);
    assert_eq!(after["prior_success"], status["prior_success"]);
    restarted.kill().await.unwrap();
}
