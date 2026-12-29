use super::*;

pub(super) fn choice(backend: BackendId, model: &str, effort: &str) -> Choice {
    Choice {
        bot_decides: false,
        route: Route {
            backend,
            model: Some(ModelSelection {
                provider: "test".into(),
                model: model.into(),
                reasoning_effort: Some(effort.into()),
            }),
        },
        note: String::new(),
        enabled: true,
    }
}

pub(super) async fn run(
    endpoint: &Endpoint,
    store: &Store,
    cwd: &std::path::Path,
    owner: &str,
    previous: &Value,
) {
    let target = previous["conversation"].as_str().unwrap();
    let mut routes = store.bot_request(Request::List).await.unwrap().routes;
    routes.push(choice(BackendId::Codex, "fixture-switch", "persistent"));
    let mut dynamic = choice(BackendId::Codex, "fixture-switch", "high");
    dynamic.route.model.as_mut().unwrap().reasoning_effort = None;
    dynamic.bot_decides = true;
    dynamic.note = "Escalate for review".into();
    routes.push(dynamic);
    let models = serde_json::from_value::<Vec<_>>(json!([{"id":"test","name":"Test","models":[
        {"id":"fixture-model","name":"Original","reasoning":{"efforts":[{"id":"high","name":"High"}]}},
        {"id":"fixture-switch","name":"Switch","reasoning":{"efforts":[{"id":"persistent","name":"Persistent"},{"id":"high","name":"High"}]}}
    ]}])).unwrap();
    store
        .save_detached_model_catalog(BackendId::Codex, &models)
        .await
        .unwrap();
    store
        .bot_request(Request::Routes {
            routes: routes.clone(),
        })
        .await
        .unwrap();
    for marker in ["continuation", "bot-pi"] {
        fs::write(cwd.join(marker), []).unwrap();
    }
    let log = cwd.join("continuation.log");
    let (mut server, mut client) = start_shared_server(endpoint, &log).await;
    let attach = |id: &str| ClientMessage::Attach {
        target: AttachTarget::Existing {
            conversation: id.into(),
            cursor: None,
        },
    };
    client.send(&attach(owner)).await.unwrap();
    let ServerMessage::Attached { control, .. } = shared_message(&mut client).await else {
        panic!()
    };
    assert!(!log.exists(), "startup must not launch either worker");
    request(
        &mut client,
        control,
        None,
        1,
        submit("coordinate next", PromptDelivery::AfterTurn),
        None,
    )
    .await;
    admitted(&mut client).await;
    let bridge: Value =
        serde_json::from_slice(&fs::read(cwd.join("managed-endpoint.json")).unwrap()).unwrap();
    let bot = |id, args| tool(&bridge, id, "e_bot", args);
    let (ok, result) = bot(
        60,
        json!({"operation":"status","work":"parser","role":"implementation"}),
    );
    assert!(ok, "{result}");
    let dynamic = result["enabled_routes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["note"] == "Escalate for review")
        .unwrap();
    assert_eq!(dynamic["effort_policy"], "bot_decides");
    assert_eq!(
        dynamic["supported_reasoning_efforts"],
        json!(["persistent", "high"])
    );
    let rows = result["tasks"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["task_id"], previous["task_id"]);
    assert_eq!(rows[0]["conversation"], target);
    assert!(!bot(61, json!({"operation":"status","conversation":owner})).0);
    let mut last = previous["task_id"].clone();
    let follow =
        |id: &Value, prompt: &str| json!({"operation":"follow_up","task_id":id,"prompt":prompt});
    let config = endpoint.state_dir().join("config/config.toml");
    let original = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("[agents]\ndisabled=['codex']\n{original}")).unwrap();
    let (ok, disabled) = bot(108, json!({"operation":"status"}));
    assert!(
        ok && disabled["enabled_routes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["agent"] != "codex")
    );
    assert!(!bot(109, follow(&last, "illegal")).0);
    fs::write(config, original).unwrap();
    let invalid_routes = [
        json!({"provider":"test"}),
        json!({"reasoning_effort":"high"}),
        json!({"agent":"codex","provider":"test","model":"fixture-model","reasoning_effort":"high"}),
        json!({"model":null}),
        json!({"agent":"codex","provider":"test","model":"fixture-switch"}),
        json!({"agent":"codex","provider":"test","model":"fixture-switch","reasoning_effort":"ultra"}),
    ];
    for (n, fields) in invalid_routes.into_iter().enumerate() {
        let mut bad = follow(&last, "illegal");
        bad.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        assert!(!bot(90 + n as u32, bad).0);
    }
    let mut native = choice(BackendId::Codex, "fixture-switch", "high");
    native.route.model.as_mut().unwrap().reasoning_effort = None;
    routes.push(native.clone());
    store
        .bot_request(Request::Routes {
            routes: routes.clone(),
        })
        .await
        .unwrap();
    let mut controller = endpoint.connect().await.unwrap();
    let mut local = None;
    let mut sequences = Vec::new();
    for (i, (prompt, replacement)) in [
        ("cold follow", None),
        (
            "switch model",
            Some(("codex", "fixture-switch", "persistent")),
        ),
        ("inherit route", None),
        ("change effort", Some(("codex", "fixture-switch", "high"))),
        ("model default", Some(("codex", "fixture-switch", ""))),
        ("switch to Pi", Some(("pi", "pi-fixture", "off"))),
        ("back to Codex", Some(("codex", "fixture-model", ""))),
        (
            "must not dispatch",
            Some(("codex", "fixture-model", "high")),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        if i == 1 {
            controller.send(&attach(target)).await.unwrap();
            let ServerMessage::Attached {
                control, binding, ..
            } = shared_message(&mut controller).await
            else {
                panic!()
            };
            assert!(control.controller);
            let binding = match binding {
                Some(b) => b,
                None => shared_routes::binding(&mut controller).await,
            };
            for (n, pending) in [true, false].into_iter().enumerate() {
                controller
                    .send(&ClientMessage::AssignmentInput {
                        generation: control.generation,
                        pending,
                    })
                    .await
                    .unwrap();
                request(
                    &mut controller,
                    control,
                    Some(binding),
                    n as u64 + 1,
                    Action::Rename {
                        title: Some("renamed".into()),
                    },
                    None,
                )
                .await;
                if pending {
                    assert!(!bot(66, follow(&last, "illegal")).0);
                }
            }
            assert!(!bot(65, follow(&previous["task_id"], "illegal")).0);
            local = Some((control, binding));
        }
        if prompt == "model default" {
            store
                .bot_request(Request::Routes {
                    routes: vec![native.clone()],
                })
                .await
                .unwrap();
            let (ok, error) = bot(110, follow(&last, "illegal"));
            assert!(
                !ok && error.as_str().unwrap().contains("not authorized"),
                "{error}"
            );
        }
        if matches!(prompt, "switch to Pi" | "must not dispatch") {
            if prompt == "must not dispatch" {
                routes.iter_mut().for_each(|c| c.enabled = true);
            }
            store
                .bot_request(Request::Routes {
                    routes: routes.clone(),
                })
                .await
                .unwrap();
        }
        let mut args = follow(&last, prompt);
        if let Some((agent, model, effort)) = replacement {
            args["agent"] = json!(agent);
            args["provider"] = json!("test");
            args["model"] = json!(model);
            if !effort.is_empty() {
                args["reasoning_effort"] = json!(effort);
            }
        }
        let (ok, job) = bot(70 + i as u32, args);
        assert!(ok, "{prompt}: {job}");
        assert_eq!(job["conversation"], target);
        assert_ne!(job["task_id"], last);
        last = job["task_id"].clone();
        sequences.push(dispatch(&mut client, owner, target).await);
        if i == 0 {
            drop(client);
            let _watch = wait_for_detach(endpoint, owner).await;
            fs::write(cwd.join("complete-detached"), []).unwrap();
            let peer = ConversationId::parse(target).unwrap();
            tokio::time::timeout(Duration::from_secs(7), async {
                loop {
                    let task = store.bot_task_for(peer.clone()).await.unwrap().unwrap();
                    if task.state != TaskState::Running {
                        assert!(task.state == TaskState::Completed && !task.delivered);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            client = endpoint.connect().await.unwrap();
            client.send(&attach(owner)).await.unwrap();
            let ServerMessage::Attached {
                control, binding, ..
            } = shared_message(&mut client).await
            else {
                panic!()
            };
            assert!(control.controller);
            let binding = match binding {
                Some(b) => Some(b),
                None => Some(shared_routes::binding(&mut client).await),
            };
            request(
                &mut client,
                control,
                binding,
                1,
                submit("human handover", PromptDelivery::AfterTurn),
                None,
            )
            .await;
            fs::write(cwd.join("resume-0"), []).unwrap();
            admitted(&mut client).await;
            fs::write(cwd.join("priority"), []).unwrap();
            settled(&mut client).await;
        }
        if i == 2 {
            wait_running(&bridge, 100, &job).await;
            let (control, binding) = local.unwrap();
            request(
                &mut controller,
                control,
                Some(binding),
                3,
                Action::Submit {
                    text: "human handover".into(),
                    route: choice(BackendId::Codex, "fixture-switch", "persistent").route,
                    delivery: PromptDelivery::AfterTurn,
                },
                None,
            )
            .await;
            assert!(!bot(101, json!({"operation":"stop","task_id":last})).0);
            assert!(!bot(102, follow(&last, "illegal")).0);
            fs::write(cwd.join("handover"), []).unwrap();
            admitted(&mut controller).await;
            settled(&mut controller).await;
        }
        if prompt == "change effort" {
            wait_running(&bridge, 111, &job).await;
            let (ok, error) = bot(
                112,
                json!({"operation":"follow_up","task_id":last,"prompt":"illegal",
                    "agent":"codex","provider":"test","model":"fixture-switch"}),
            );
            assert!(
                !ok && error.as_str().unwrap().contains("safe idle"),
                "{error}"
            );
            fs::write(cwd.join("release-high"), []).unwrap();
        }
        if prompt == "must not dispatch" {
            let target = ConversationId::parse(target).unwrap();
            tokio::time::timeout(Duration::from_secs(7), async {
                loop {
                    let task = store.bot_task_for(target.clone()).await.unwrap().unwrap();
                    if task.state != TaskState::Running {
                        assert_eq!(task.state, TaskState::Uncertain);
                        assert!(
                            !task.delivered && task.summary.contains("confirm"),
                            "{task:?}"
                        );
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
            })
            .await
            .unwrap();
            assert!(!bot(88, follow(&last, "illegal")).0);
            break;
        }
        fs::write(cwd.join(format!("resume-{i}")), []).unwrap();
        tokio::time::timeout(Duration::from_secs(6), admitted(&mut client))
            .await
            .unwrap_or_else(|_| panic!("missing callback {i} after owner settled"));
        let (ok, status) = bot(
            80 + i as u32,
            json!({"operation":"status","conversation":target}),
        );
        assert!(ok, "{status}");
        assert_eq!(status["task_id"], last);
        let task = &status["task"];
        assert_eq!(task["role"], "implementation");
        assert_eq!(task["delivered"], true, "{status}");
        assert_eq!(task["state"], "completed", "{status}");
        if i == 3 {
            assert_eq!(task["route"]["model"]["reasoning_effort"], "high");
            assert_eq!(task["route"], job["route"]);
        }
        if prompt == "model default" {
            assert_eq!(task["route"], json!(native.route));
            let read = e_server::storage::Inspection::new(Some(endpoint.state_dir().to_owned()));
            assert_eq!(
                read.bot_index().await.unwrap().routes[target],
                choice(BackendId::Codex, "fixture-switch", "persistent").route,
                "model default must not reuse the revoked high effort"
            );
        }
        if i == 1 || i == 2 {
            assert_eq!(
                task["route"],
                json!(choice(BackendId::Codex, "fixture-switch", "persistent").route)
            );
        }
    }
    assert!(sequences.windows(2).all(|s| s[0] < s[1]));
    fs::write(cwd.join("resume-7"), []).unwrap();
    settled(&mut client).await;
    admitted(&mut client).await;
    fs::write(cwd.join("resume-8"), []).unwrap();
    settled(&mut client).await;
    server.kill().await.unwrap();
}
