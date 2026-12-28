use super::*;
use e_server::storage::{self, BotScope, DeliveryState, TaskId};

async fn interrupted_send(
    store: &Store,
    id: &ConversationId,
    cwd: &std::path::Path,
    route: &Route,
) {
    let target = store
        .create(id.clone(), cwd.into(), "Interrupted".into())
        .await
        .unwrap();
    target
        .save_shared_route(serde_json::to_string(route).unwrap())
        .await
        .unwrap();
    let binding = storage::BindingId::random().unwrap();
    target
        .add_binding(storage::Binding {
            id: binding.clone(),
            agent_instance: "codex".into(),
            compatibility: "prior-worker".into(),
            native: None,
        })
        .await
        .unwrap();
    target
        .activate(None, binding.clone(), storage::RecordId::random().unwrap())
        .await
        .unwrap();
    let operation = storage::OperationId::random().unwrap();
    target
        .prepare_delivery(storage::Delivery {
            operation: operation.clone(),
            binding,
            kind: storage::DeliveryKind::Input {
                run: storage::RunId::random().unwrap(),
            },
            state: DeliveryState::Prepared,
        })
        .await
        .unwrap();
    target
        .transition_delivery(operation, DeliveryState::Prepared, DeliveryState::Uncertain)
        .await
        .unwrap();
}

async fn start_human_work(
    endpoint: &Endpoint,
    cwd: &std::path::Path,
    route: &Route,
) -> (Connection, ConversationId, Control, Binding) {
    let mut human = endpoint.connect().await.unwrap();
    human
        .send(&ClientMessage::Attach {
            target: AttachTarget::NewCodex {
                cwd: Some(cwd.into()),
                executable: Some(std::env::current_exe().unwrap()),
                route: route.model.clone(),
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        conversation,
        control,
        ..
    } = shared_message(&mut human).await
    else {
        panic!()
    };
    assert!(control.controller);
    request(
        &mut human,
        control,
        None,
        1,
        Action::Submit {
            text: "manual work".into(),
            route: route.clone(),
            delivery: PromptDelivery::AfterTurn,
        },
        None,
    )
    .await;
    let binding = shared_routes::binding(&mut human).await;
    loop {
        if let ServerMessage::Update {
            update:
                Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                    expects_run: true,
                    ..
                })),
            ..
        } = shared_message(&mut human).await
        {
            return (
                human,
                ConversationId::parse(&conversation).unwrap(),
                control,
                binding,
            );
        }
    }
}

pub(crate) async fn run() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    fs::create_dir(&cwd).unwrap();
    init_project(&cwd);
    for file in ["managed-fixture", "workspace-bot"] {
        fs::write(cwd.join(file), []).unwrap();
    }
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let store = Store::open(Some(endpoint.state_dir().into()))
        .await
        .unwrap();
    let owner = store
        .bot_request(Request::Create { cwd: cwd.clone() })
        .await
        .unwrap()
        .selected
        .unwrap();
    let mut choice = continuation::choice(BackendId::Codex, "fixture-model", "high");
    choice.route.model.as_mut().unwrap().reasoning_effort = None;
    let route = choice.route.clone();
    store
        .bot_request(Request::Routes {
            routes: vec![choice],
        })
        .await
        .unwrap();
    let lost = ConversationId::random().unwrap();
    let abandoned = Task {
        id: TaskId::random().unwrap().as_str().into(),
        owner: owner.clone(),
        target: lost.as_str().into(),
        title: "lost".into(),
        cwd: cwd.clone(),
        route: route.clone(),
        state: TaskState::Running,
        work: Some("review".into()),
        role: None,
        delivered: false,
        user_cancelled: false,
        summary: String::new(),
    };
    assert!(store
        .reserve_bot_task(abandoned.clone(), BotScope::random().unwrap())
        .await
        .unwrap());
    interrupted_send(&store, &lost, &cwd, &route).await;
    let other = temp.path().join("other");
    fs::create_dir(&other).unwrap();
    init_project(&other);
    let foreign = ConversationId::random().unwrap();
    store
        .create(foreign.clone(), other, "Foreign".into())
        .await
        .unwrap()
        .save_shared_route(serde_json::to_string(&route).unwrap())
        .await
        .unwrap();
    let log = temp.path().join("server.log");
    let (mut server, mut client) = start_shared_server(&endpoint, &log).await;
    let (mut human, user, old, binding) = start_human_work(&endpoint, &cwd, &route).await;
    let attach = |id: &str| ClientMessage::Attach {
        target: AttachTarget::Existing {
            conversation: id.into(),
            cursor: None,
        },
    };
    client.send(&attach(&owner)).await.unwrap();
    let ServerMessage::Attached { control, .. } = shared_message(&mut client).await else {
        panic!()
    };
    request(
        &mut client,
        control,
        None,
        1,
        submit("take over and recover", PromptDelivery::AfterTurn),
        None,
    )
    .await;
    admitted(&mut client).await;
    let bridge: Value =
        serde_json::from_slice(&fs::read(cwd.join("managed-endpoint.json")).unwrap()).unwrap();
    let bot = |id, args| tool(&bridge, id, "e_bot", args);
    let take = json!({"operation":"takeover", "conversation":user, "user_confirmed":true});
    let (ok, refusal) = bot(98, take.clone());
    assert!(
        !ok && refusal.as_str().unwrap().contains("safe idle"),
        "{refusal}"
    );
    request(&mut human, old, Some(binding), 2, Action::StopMain, None).await;
    settled(&mut human).await;
    eprintln!("Human-created session: refused takeover during manual work; original controller could still stop it");
    for (index, bad) in [
        json!({"operation":"takeover", "conversation":user}),
        json!({"operation":"takeover", "conversation":user, "user_confirmed":false}),
        json!({"operation":"takeover", "conversation":user, "user_confirmed":true, "prompt":"never send"}),
        json!({"operation":"takeover", "conversation":owner, "user_confirmed":true}),
        json!({"operation":"takeover", "conversation":foreign, "user_confirmed":true}),
        json!({"operation":"recover", "conversation":user, "user_confirmed":true}),
        json!({"operation":"takeover", "conversation":lost, "task_id":abandoned.id, "user_confirmed":true}),
        json!({"operation":"recover", "conversation":lost, "task_id":user, "user_confirmed":true}),
        json!({"operation":"follow_up", "task_id":abandoned.id, "prompt":"never replay"}),
    ].into_iter().enumerate() {
        assert!(!bot(100 + index as u32, bad).0, "accepted invalid management request {index}");
    }
    for (id, pending) in [(3, true), (4, false)] {
        human
            .send(&ClientMessage::AssignmentInput {
                generation: old.generation,
                pending,
            })
            .await
            .unwrap();
        request(
            &mut human,
            old,
            Some(binding),
            id,
            Action::Rename {
                title: Some("Human title".into()),
            },
            None,
        )
        .await;
        if pending {
            let (ok, error) = bot(110, take.clone());
            assert!(
                !ok && error.as_str().unwrap().contains("pending local input"),
                "{error}"
            );
        }
    }
    let (ok, managed) = bot(111, take.clone());
    assert!(
        ok && managed["queued"] == false && managed["management_id"].is_string(),
        "{managed}"
    );
    assert!(!bot(111, take.clone()).0, "duplicated takeover");
    let (ok, listed) = bot(114, json!({"operation":"status"}));
    assert!(
        ok && listed["managed"][0]["management_id"] == managed["management_id"],
        "{listed}"
    );
    assert!(!bot(115, json!({"operation":"follow_up", "management_id":managed["management_id"], "task_id":abandoned.id, "prompt":"ambiguous"})).0);
    request(
        &mut human,
        old,
        Some(binding),
        5,
        Action::StopMain,
        Some("Stale control generation"),
    )
    .await;
    assert!(store.bot_task_for(user.clone()).await.unwrap().is_none());
    human
        .send(&ClientMessage::TakeControl {
            id: 6,
            generation: old.generation + 1,
        })
        .await
        .unwrap();
    loop {
        if let ServerMessage::Reply { id: 6, error } = shared_message(&mut human).await {
            assert!(error.is_none(), "{error:?}");
            break;
        }
    }
    assert!(!bot(116, json!({"operation":"follow_up", "management_id":managed["management_id"], "prompt":"stale"})).0);
    let (ok, managed) = bot(117, take.clone());
    assert!(ok && managed["management_id"].is_string(), "{managed}");
    eprintln!("Takeover: refused missing consent, foreign project, private input, old generation and revoked handle");
    let pending = || Store::inspect_pending(Some(endpoint.state_dir().into()), lost.clone(), None);
    assert!(
        matches!(pending().await.unwrap().as_slice(), [delivery] if delivery.state == DeliveryState::Uncertain)
    );
    let (ok, recovered) = bot(
        112,
        json!({"operation":"recover", "user_confirmed":true, "conversation":lost,"task_id":abandoned.id}),
    );
    assert!(
        ok && recovered["queued"] == false && recovered["management_id"].is_string(),
        "{recovered}"
    );
    let original = store.bot_task_for(lost.clone()).await.unwrap().unwrap();
    assert!(original.state == TaskState::Uncertain && !original.delivered);
    assert!(pending().await.unwrap().is_empty());
    assert_eq!(
        fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter(|line| *line == "spawned")
            .count(),
        2,
        "management launched an extra worker"
    );
    eprintln!("Recovery: retired stale delivery fence without starting work or rewriting the uncertain assignment");
    assert!(
        !bot(
            113,
            json!({"operation":"follow_up", "task_id":abandoned.id,"prompt":"never replay"})
        )
        .0
    );
    for (base, target, receipt) in [(120, &user, managed), (140, &lost, recovered)] {
        let (ok, status) = bot(base, json!({"operation":"status", "conversation":target}));
        assert!(
            ok && status["management_id"] == receipt["management_id"],
            "{status}"
        );
        let brief = json!({"operation":"follow_up", "management_id":receipt["management_id"], "prompt":"continue working"});
        let mut forbidden = brief.clone();
        forbidden["agent"] = json!("codex");
        forbidden["provider"] = json!("test");
        forbidden["model"] = json!("disabled");
        assert!(!bot(base + 1, forbidden).0);
        let (ok, job) = bot(base + 2, brief.clone());
        assert!(
            ok && job["conversation"] == target.as_str() && job["queued"] == true,
            "{job}"
        );
        dispatch(&mut client, &owner, target.as_str()).await;
        assert!(!bot(base + 3, brief).0, "reused management handle");
        wait_running(&bridge, base + 4, &job).await;
        if target == &user {
            let mut local = endpoint.connect().await.unwrap();
            local.send(&attach(user.as_str())).await.unwrap();
            let ServerMessage::Attached { control, .. } = shared_message(&mut local).await else {
                panic!()
            };
            local
                .send(&ClientMessage::TakeControl {
                    id: 1,
                    generation: control.generation,
                })
                .await
                .unwrap();
            loop {
                if let ServerMessage::Reply { id: 1, error } = shared_message(&mut local).await {
                    assert!(error.is_none());
                    break;
                }
            }
            assert!(
                !bot(
                    base + 5,
                    json!({"operation":"stop","task_id":job["task_id"]})
                )
                .0
            );
            let mut renew = take.clone();
            renew["task_id"] = job["task_id"].clone();
            renew["dispatch_id"] = json!(user);
            assert!(!bot(base + 6, renew.clone()).0);
            renew["dispatch_id"] = job["dispatch_id"].clone();
            let (ok, renewed) = bot(base + 7, renew);
            assert!(
                ok && renewed["task_id"] == job["task_id"] && renewed["queued"] == false,
                "{renewed}"
            );
        }
        let (ok, stop) = bot(
            base + 8,
            json!({"operation":"stop","task_id":job["task_id"]}),
        );
        assert!(ok && stop["stop_requested"] == true, "{stop}");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let task = store.bot_task_for(target.clone()).await.unwrap().unwrap();
                if task.state != TaskState::Running {
                    assert!(task.state == TaskState::Stopped && !task.user_cancelled);
                    if target == &lost {
                        assert_eq!(task.work.as_deref(), Some("review"));
                    }
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }
    assert_eq!(
        store
            .owned_bot_task(
                ConversationId::parse(&owner).unwrap(),
                TaskId::parse(&abandoned.id).unwrap()
            )
            .await
            .unwrap(),
        Some(original)
    );
    eprintln!("Both targets: enabled new briefs admitted and stopped; stale dispatch denied and original outcome preserved");
    server.kill().await.unwrap();
}
