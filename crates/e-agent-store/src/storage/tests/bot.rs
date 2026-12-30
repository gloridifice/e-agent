use super::*;
use e_runtime::{
    agent::ModelSelection,
    bot::{Choice, Request, Shape, Task, TaskState::*, Tone},
    shared_session::Route,
};

fn choice() -> Choice {
    Choice {
        bot_decides: false,
        route: Route {
            backend: BackendId::Codex,
            model: Some(ModelSelection {
                provider: "local".into(),
                model: "family/model".into(),
                reasoning_effort: Some("high".into()),
            }),
        },
        note: "审阅".into(),
        enabled: true,
    }
}

// A temporary directory inside a build tree otherwise inherits the source checkout's Bot.
fn isolate_project(path: &Path) {
    if path.ancestors().skip(1).any(|p| p.join(".git").exists()) {
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(path)
            .status()
            .unwrap()
            .success());
    }
}

async fn create(store: &Store, cwd: &Path) -> Result<String> {
    Ok(store
        .bot_request(Request::Create {
            cwd: cwd.to_owned(),
        })
        .await?
        .selected
        .unwrap())
}

#[tokio::test]
async fn v25_migrates_on_write_and_protects_the_saved_bot_from_offline_deletion() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    isolate_project(tmp.path());
    let cwd = match crate::worktrees::checkout(tmp.path()).await.unwrap() {
        Some((root, _)) => root,
        None => tmp.path().canonicalize()?,
    };
    assert_eq!(cwd.canonicalize()?, tmp.path().canonicalize()?);
    let prior = ConversationId::random()?;
    let store = Store::open(Some(state.clone())).await?;
    store
        .create(prior.clone(), cwd.clone(), "Earlier".into())
        .await?;
    drop(store);
    let sql = rusqlite::Connection::open(state.join("history.sqlite3"))?;
    remove_bot_tables(&sql)?;
    sql.pragma_update(None, "user_version", 25)?;
    let inspection = Inspection::new(Some(state.clone()));
    assert_eq!(inspection.recent().await?[0].id, prior);
    assert_eq!(
        sql.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?,
        25
    );
    drop(sql);
    let store = Store::open(Some(state.clone())).await?;
    let id = ConversationId::parse(&create(&store, &cwd).await?)?;
    assert_eq!(create(&store, &cwd.join(".")).await?, id.as_str());
    let ordinary = inspection.recent().await?;
    assert_eq!(ordinary.len(), 1);
    assert_eq!(ordinary[0].id, prior);
    let lease = store.acquire(id.clone()).await?;
    let route: Route = serde_json::from_str(&lease.shared_route().await?.unwrap())?;
    assert_eq!(route.backend, BackendId::Pi);
    assert!(lease.bindings().await?.is_empty());
    assert!(lease.is_recoverable().await?);
    assert!(matches!(
        store.acquire(id.clone()).await,
        Err(Error::Locked)
    ));
    drop(lease);
    let maintenance = WorkspaceMaintenance::new(Some(state.clone()));
    assert!(matches!(
        maintenance.delete_project(cwd.clone()).await,
        Err(Error::Maintenance(ConflictReason::WorkspaceOwnership, _))
    ));
    assert!(maintenance
        .delete_session(cwd.clone(), id.clone())
        .await
        .is_err());
    assert!(store.delete(id.clone()).await.is_err());
    let earlier = store.acquire(prior.clone()).await?;
    assert_eq!(earlier.info().await?.title, "Earlier");
    earlier.save_title("Changed".into(), true).await?;
    drop(earlier);
    maintenance.delete_session(cwd, prior).await?;
    let reopened = Store::open(Some(state)).await?;
    assert_eq!(reopened.acquire(id.clone()).await?.id(), &id);
    Ok(())
}

#[tokio::test]
async fn concurrent_linked_checkouts_register_only_one_main_conversation() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let main = tmp.path().join("main");
    let linked = tmp.path().join("linked");
    fs::create_dir(&main)?;
    let git = |args: &[&str]| -> anyhow::Result<()> {
        let output = std::process::Command::new("git")
            .current_dir(&main)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", tmp.path().join("no-global-config"))
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .output()?;
        anyhow::ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    };
    git(&["init"])?;
    git(&["commit", "--allow-empty", "-m", "init"])?;
    git(&["worktree", "add", "--detach", linked.to_str().unwrap()])?;
    let nested = linked.join("nested");
    fs::create_dir(&nested)?;
    let a = Store::open(Some(state.clone())).await?;
    let b = Store::open(Some(state.clone())).await?;
    let (first, second) = tokio::join!(
        a.bot_request(Request::Create { cwd: nested }),
        b.bot_request(Request::Create {
            cwd: linked.clone()
        })
    );
    let (first, second) = (first?, second?);
    assert_ne!(first.created, second.created);
    assert_eq!(first.profiles, second.profiles);
    assert_eq!(
        first.profiles[0].name,
        if first.created { "nested" } else { "linked" }
    );
    let reopened = Store::open(Some(state.clone()))
        .await?
        .bot_request(Request::Create { cwd: main.clone() })
        .await?;
    assert!(!reopened.created);
    assert_eq!(reopened.profiles, first.profiles);
    let first = first.selected.unwrap();
    assert_eq!(Some(&first), second.selected.as_ref());
    assert_eq!(create(&a, &main).await?, first);
    let owner = ConversationId::parse(&first)?;
    let info = a.acquire(owner.clone()).await?.info().await?;
    assert_eq!(info.workspace.canonicalize()?, main.canonicalize()?);
    assert_eq!(
        info.checkout.unwrap().project.common_dir.canonicalize()?,
        main.join(".git").canonicalize()?
    );
    let (db, _) = Database::open_read_only(Some(state))?;
    assert_eq!(
        db.sql
            .query_row("SELECT count(*) FROM recoverable_conversations", [], |r| {
                r.get::<_, i64>(0)
            })?,
        1
    );
    assert!(
        b.bot_same_project(owner.clone(), linked.canonicalize()?)
            .await?
    );
    assert!(!b.bot_same_project(owner, tmp.path().into()).await?);
    Ok(())
}

#[tokio::test]
async fn invalid_roots_scratch_and_temporary_descendants_do_not_register() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    let scratch = store.create_scratch_workspace().await?;
    let (_, temp) = store.create_temporary(None, choice().route).await?;
    let nested = temp.join("nested");
    fs::create_dir(&nested)?;
    let file = tmp.path().join("private-name");
    fs::write(&file, "not a root")?;
    for path in [
        scratch,
        temp,
        nested,
        file,
        tmp.path().join("missing"),
        PathBuf::from("."),
    ] {
        let err = create(&store, &path).await.unwrap_err();
        assert!(!err.to_string().contains("private-name"));
    }
    assert!(store.bot_request(Request::List).await?.profiles.is_empty());
    Ok(())
}

#[tokio::test]
async fn memory_is_explicit_literal_and_owner_scoped_after_edits_and_restart() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let store = Store::open(Some(state.clone())).await?;
    let other = tmp.path().join("树".repeat(45));
    fs::create_dir(&other)?;
    isolate_project(&other);
    let id = create(&store, tmp.path()).await?;
    let foreign = create(&store, &other).await?;
    let profile = store.bot(ConversationId::parse(&foreign)?).await?.unwrap();
    assert_eq!(profile.name, "树".repeat(42));
    store
        .bot_request(Request::Profile {
            id: id.clone(),
            name: "本地".into(),
            shape: Shape::Star,
            tone: Tone::Link,
        })
        .await?;
    store
        .bot_request(Request::Visibility {
            id: id.clone(),
            hidden: true,
        })
        .await?;
    let saved = store
        .bot_request(Request::Remember {
            id: id.clone(),
            text: "项目 10%".into(),
            pinned: false,
        })
        .await?;
    let mut fact = saved.facts[0].clone();
    fact.text = "项目 50%".into();
    fact.pinned = true;
    assert!(store
        .bot_request(Request::Update {
            id: foreign.clone(),
            fact: fact.clone()
        })
        .await
        .is_err());
    assert!(store
        .bot_request(Request::Forget {
            id: foreign.clone(),
            fact_id: fact.id.clone()
        })
        .await
        .is_err());
    store
        .bot_request(Request::Update {
            id: id.clone(),
            fact: fact.clone(),
        })
        .await?;
    store
        .bot_request(Request::Remember {
            id: id.clone(),
            text: "项目更新".into(),
            pinned: false,
        })
        .await?;
    let mut pi = choice();
    pi.route.backend = BackendId::Pi;
    pi.route.model.as_mut().unwrap().reasoning_effort = None;
    pi.enabled = false;
    let routes = vec![choice(), pi];
    let global = store
        .bot_request(Request::Routes {
            routes: routes.clone(),
        })
        .await?;
    assert!(global.facts.is_empty() && global.selected.is_none());
    drop(store);
    let store = Store::open(Some(state.clone())).await?;
    let list = store.bot_request(Request::List).await?;
    assert!(list.facts.is_empty() && list.selected.is_none());
    assert_eq!(list.routes, routes);
    let repeat = store
        .bot_request(Request::Create {
            cwd: tmp.path().into(),
        })
        .await?;
    assert!(!repeat.created);
    assert_eq!(repeat.profiles, list.profiles);
    let profile = list.profiles.iter().find(|p| p.id == id).unwrap();
    assert_eq!(
        (
            profile.name.as_str(),
            profile.shape,
            profile.tone,
            profile.hidden
        ),
        ("本地", Shape::Star, Tone::Link, true)
    );
    assert!(store
        .bot_request(Request::Get { id: foreign })
        .await?
        .facts
        .is_empty());
    for query in ["项目", "%"] {
        let found = store
            .bot_request(Request::Recall {
                id: id.clone(),
                query: query.into(),
                limit: if query == "%" { 10 } else { 1 },
            })
            .await?;
        assert_eq!(found.facts, [fact.clone()]);
    }
    store
        .bot_request(Request::Forget {
            id: id.clone(),
            fact_id: fact.id,
        })
        .await?;
    let store = Store::open(Some(state)).await?;
    let facts = store.bot_request(Request::Get { id }).await?.facts;
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].text, "项目更新");
    Ok(())
}

#[tokio::test]
async fn concurrent_memory_writes_respect_both_byte_and_count_limits() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let a = Store::open(Some(state.clone())).await?;
    let b = Store::open(Some(state)).await?;
    let id = create(&a, tmp.path()).await?;
    let remember = |text| Request::Remember {
        id: id.clone(),
        text,
        pinned: false,
    };
    let full = "好".repeat(341) + "!";
    assert!(a.bot_request(remember(format!("{full}!"))).await.is_err());
    a.bot_request(remember(full.clone())).await?;
    for n in 1..199 {
        a.bot_request(remember(n.to_string())).await?;
    }
    let (first, second) = tokio::join!(
        a.bot_request(remember("one".into())),
        b.bot_request(remember("two".into()))
    );
    assert!(matches!(
        (&first, &second),
        (Ok(_), Err(Error::Limit(_))) | (Err(Error::Limit(_)), Ok(_))
    ));
    let facts = a.bot_request(Request::Get { id }).await?.facts;
    assert_eq!(facts.len(), 200);
    assert!(facts.iter().any(|f| f.text == full));
    Ok(())
}

#[tokio::test]
async fn invalid_route_replacements_leave_the_allowlist_unchanged() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = Store::open(Some(tmp.path().join("state"))).await?;
    store
        .bot_request(Request::Routes {
            routes: vec![choice()],
        })
        .await?;
    let mut invalid = vec![choice(); 7];
    invalid[6].bot_decides = true;
    invalid[0].route.backend = BackendId::Dsh;
    invalid[1].route.model = None;
    invalid[2].route.model.as_mut().unwrap().provider.clear();
    invalid[3].route.model.as_mut().unwrap().model = " ".into();
    invalid[4].route.model.as_mut().unwrap().reasoning_effort = Some("--flag".into());
    invalid[5].note = "x".repeat(1025);
    for bad in invalid {
        assert!(store
            .bot_request(Request::Routes { routes: vec![bad] })
            .await
            .is_err());
    }
    assert!(store
        .bot_request(Request::Routes {
            routes: vec![choice(), choice()]
        })
        .await
        .is_err());
    assert_eq!(store.bot_request(Request::List).await?.routes, [choice()]);
    assert!(store
        .bot_request(Request::Routes { routes: vec![] })
        .await?
        .routes
        .is_empty());
    Ok(())
}

fn job(owner: &str, cwd: &Path) -> Result<Task> {
    Ok(Task {
        id: TaskId::random()?.as_str().into(),
        owner: owner.into(),
        target: ConversationId::random()?.as_str().into(),
        title: "Inspect".into(),
        work: None,
        role: None,
        cwd: cwd.into(),
        route: choice().route,
        state: Running,
        delivered: false,
        user_cancelled: false,
        summary: String::new(),
    })
}

#[tokio::test]
async fn dynamic_grants_follow_the_directory_without_widening_legacy_rows() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("state");
    let store = Store::open(Some(root.clone())).await?;
    let owner = create(&store, tmp.path()).await?;
    let mut native = choice();
    native.route.model.as_mut().unwrap().reasoning_effort = None;
    native.note = "native".into();
    let dynamic = Choice {
        bot_decides: true,
        note: "dynamic".into(),
        ..native.clone()
    };
    let mut low = choice();
    low.route.model.as_mut().unwrap().reasoning_effort = Some("low".into());
    low.enabled = false;
    low.note = "fixed".into();
    let routes = vec![choice(), dynamic.clone(), native.clone(), low.clone()];
    store
        .bot_request(Request::Routes {
            routes: routes.clone(),
        })
        .await?;
    let other = Store::open(Some(root.clone())).await?;
    let snapshot = other.bot_request(Request::List).await?;
    assert_eq!(snapshot.routes, routes);
    let mut wire = serde_json::to_value(&snapshot)?;
    assert_eq!(wire["routes"], serde_json::json!([choice(), native, low]));
    let decoded: e_runtime::bot::Snapshot = serde_json::from_value(wire.clone())?;
    assert_eq!(decoded, snapshot);
    wire.as_object_mut().unwrap().remove("bot_decided_routes");
    let old: e_runtime::bot::Snapshot = serde_json::from_value(wire)?;
    assert_eq!(old.routes, [choice(), native.clone(), low.clone()]);
    assert!(other
        .bot_request(Request::Routes {
            routes: vec![dynamic.clone(), dynamic.clone()]
        })
        .await
        .is_err());
    let probe = || -> Result<Task> {
        Ok(Task {
            route: low.route.clone(),
            ..job(&owner, tmp.path())?
        })
    };
    let scope = BotScope::random()?;
    let denied = |r| assert!(matches!(r, Err(Error::Conflict("Bot route not enabled"))));
    denied(store.reserve_bot_task(probe()?, scope.clone()).await);
    let directory: Vec<ModelProvider> = serde_json::from_str(
        r#"[{"id":"local","name":"Local","models":[{"id":"family/model","name":"Test","reasoning":{"efforts":[{"id":"high","name":"High"},{"id":"low","name":"Low"}]}}]}]"#,
    )?;
    other
        .save_detached_model_catalog(BackendId::Codex, &directory)
        .await?;
    assert!(store.reserve_bot_task(probe()?, scope.clone()).await?);
    other
        .save_detached_model_catalog(BackendId::Codex, &[])
        .await?;
    denied(store.reserve_bot_task(probe()?, scope.clone()).await);
    other
        .save_detached_model_catalog(BackendId::Codex, &directory)
        .await?;
    let sql = rusqlite::Connection::open(root.join("history.sqlite3"))?;
    let legacy: String = sql.query_row("SELECT choices FROM bot_routes", [], |r| r.get(0))?;
    assert!(!legacy.contains("bot_decides"));
    assert_eq!(
        serde_json::from_str::<Vec<Choice>>(&legacy)?,
        [choice(), native.clone(), low.clone()]
    );
    sql.execute("UPDATE bot_routes SET choices=?", [legacy])?;
    denied(store.reserve_bot_task(probe()?, scope.clone()).await);
    assert!(
        store
            .reserve_bot_task(
                Task {
                    route: native.route,
                    ..probe()?
                },
                scope.clone()
            )
            .await?
    );
    assert!(
        store
            .reserve_bot_task(job(&owner, tmp.path())?, scope)
            .await?
    );
    Ok(())
}

#[tokio::test]
async fn task_reservation_and_delivery_are_conditional_across_connections_and_recovery(
) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cwd = tmp.path();
    let state = cwd.join("state");
    let a = Store::open(Some(state.clone())).await?;
    let b = Store::open(Some(state.clone())).await?;
    let id = create(&a, cwd).await?;
    let owner = ConversationId::parse(&id)?;
    let task = job(&id, cwd)?;
    let target = ConversationId::parse(&task.target)?;
    let scope = BotScope::random()?;
    assert!(a
        .reserve_bot_task(task.clone(), scope.clone())
        .await
        .is_err());
    a.bot_request(Request::Routes {
        routes: vec![choice()],
    })
    .await?;
    for denied in [
        Task {
            id: "A".repeat(32),
            ..task.clone()
        },
        Task {
            owner: "0".repeat(31),
            ..task.clone()
        },
        Task {
            target: "z".repeat(32),
            ..task.clone()
        },
        Task {
            work: Some(" ".into()),
            ..task.clone()
        },
        Task {
            work: Some("a".repeat(129)),
            ..task.clone()
        },
        Task {
            role: Some("qa".into()),
            ..task.clone()
        },
        Task {
            title: "x".repeat(257),
            ..task.clone()
        },
    ] {
        assert!(matches!(
            a.reserve_bot_task(denied, scope.clone()).await,
            Err(Error::Invalid(_))
        ));
    }
    let mut different_effort = task.clone();
    different_effort
        .route
        .model
        .as_mut()
        .unwrap()
        .reasoning_effort = None;
    assert!(a
        .reserve_bot_task(different_effort, scope.clone())
        .await
        .is_err());
    let (one, two) = tokio::join!(
        a.reserve_bot_task(task.clone(), scope.clone()),
        b.reserve_bot_task(task.clone(), scope.clone())
    );
    assert_ne!(one?, two?);
    assert_eq!(b.bot_task_for(target.clone()).await?, Some(task.clone()));
    let follow = Task {
        id: TaskId::random()?.as_str().into(),
        ..task.clone()
    };
    assert!(a
        .reserve_bot_task(follow.clone(), scope.clone())
        .await
        .is_err());
    a.create(target.clone(), cwd.into(), "Independent".into())
        .await?;
    assert!(matches!(
        b.delete_session(cwd.into(), target.clone()).await,
        Err(Error::Maintenance(ConflictReason::OutstandingWork, _))
    ));
    assert!(a
        .transition_bot_task(task.id.clone(), Running, Completed, "x".repeat(4097), false)
        .await
        .is_err());
    assert!(
        a.transition_bot_task(task.id.clone(), Running, Completed, "done".into(), false)
            .await?
    );
    assert!(
        !b.transition_bot_task(task.id.clone(), Running, Stopped, "late".into(), true)
            .await?
    );
    assert!(b
        .pending_bot_result(owner.clone(), BotScope::random()?)
        .await?
        .is_none());
    let ready = b
        .pending_bot_result(owner.clone(), scope.clone())
        .await?
        .unwrap();
    assert_eq!(ready.summary, "done");
    assert!(!ready.delivered);
    let chat = a.acquire(owner.clone()).await?;
    let binding = BindingId::random()?;
    chat.add_binding(Binding {
        id: binding.clone(),
        agent_instance: "pi".into(),
        compatibility: "test".into(),
        native: None,
    })
    .await?;
    chat.activate(None, binding.clone(), RecordId::random()?)
        .await?;
    let make_delivery = || -> Result<Delivery> {
        Ok(Delivery {
            operation: OperationId::random()?,
            binding: binding.clone(),
            kind: DeliveryKind::Input {
                run: RunId::random()?,
            },
            state: DeliveryState::Prepared,
        })
    };
    let offer = BotOffer {
        scope: scope.clone(),
        task: TaskId::parse(&task.id)?,
    };
    let withdrawn = make_delivery()?;
    let claim = chat
        .prepare_bot_delivery(withdrawn.clone(), offer.clone())
        .await?;
    chat.transition_delivery(
        withdrawn.operation.clone(),
        DeliveryState::Prepared,
        DeliveryState::Uncertain,
    )
    .await?;
    assert!(b
        .pending_bot_result(owner.clone(), scope.clone())
        .await?
        .is_none());
    chat.withdraw_bot_offer(claim, None).await?;
    let first = make_delivery()?;
    let second = make_delivery()?;
    let (one, two) = tokio::join!(
        chat.prepare_bot_delivery(first.clone(), offer.clone()),
        chat.prepare_bot_delivery(second.clone(), offer.clone())
    );
    assert_ne!(one.is_ok(), two.is_ok());
    let claimed = if one.is_ok() { first } else { second };
    assert!(b
        .pending_bot_result(owner.clone(), scope.clone())
        .await?
        .is_none());
    assert!(!b.bot_task_for(target.clone()).await?.unwrap().delivered);
    chat.transition_delivery(
        claimed.operation.clone(),
        DeliveryState::Prepared,
        DeliveryState::Uncertain,
    )
    .await?;
    drop(one.or(two)?);
    let DeliveryKind::Input { run } = claimed.kind else {
        unreachable!()
    };
    chat.accept_input_with_model(
        claimed.operation,
        Record {
            id: RecordId::random()?,
            binding: binding.clone(),
            run: Some(run),
            native_item: None,
            content: RecordContent::User {
                text: "result".into(),
            },
            attachments: vec![],
        },
        None,
        true,
        vec![],
    )
    .await?;
    assert!(b.bot_task_for(target.clone()).await?.unwrap().delivered);
    assert!(chat
        .prepare_bot_delivery(make_delivery()?, offer)
        .await
        .is_err());
    drop(chat);
    assert!(a
        .reserve_bot_task(follow.clone(), scope.clone())
        .await
        .is_err());
    assert!(
        a.continue_bot_task(follow.clone(), TaskId::parse(&task.id)?, scope.clone())
            .await?
    );
    drop(a);
    drop(b);
    let store = Store::open(Some(state.clone())).await?;
    assert_eq!(
        store.bot_task_for(target.clone()).await?,
        Some(follow.clone())
    );
    store.recover_bot_tasks().await?;
    drop(store);
    let store = Store::open(Some(state)).await?;
    let history = store.bot_tasks(owner).await?;
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].state, Uncertain);
    assert!(!history[0].delivered);
    assert_eq!(history[1].state, Completed);
    assert!(history[1].delivered);
    assert_eq!(history[1].summary, "done");
    assert_eq!(store.bot_task_for(target).await?.unwrap(), history[0]);
    assert!(
        !store
            .reserve_bot_task(follow.clone(), scope.clone())
            .await?
    );
    let uncertain_retry = Task {
        id: TaskId::random()?.as_str().into(),
        ..follow
    };
    assert!(store
        .continue_bot_task(uncertain_retry, TaskId::parse(&history[0].id)?, scope)
        .await
        .is_err());
    assert!(store
        .transition_bot_task(task.id, Completed, Running, "".into(), false)
        .await
        .is_err());
    Ok(())
}

#[tokio::test]
async fn startup_retires_unsent_results_without_replaying_unconfirmed_or_legacy_inputs(
) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let store = Store::open(Some(state.clone())).await?;
    let id = create(&store, tmp.path()).await?;
    let owner = ConversationId::parse(&id)?;
    store
        .bot_request(Request::Routes {
            routes: vec![choice()],
        })
        .await?;
    let scope = BotScope::random()?;
    let attempted = job(&id, tmp.path())?;
    let unsent = job(&id, tmp.path())?;
    let refused = job(&id, tmp.path())?;
    for (task, outcome) in [
        (&attempted, Uncertain),
        (&refused, Completed),
        (&unsent, Uncertain),
    ] {
        assert!(store.reserve_bot_task(task.clone(), scope.clone()).await?);
        assert!(
            store
                .transition_bot_task(task.id.clone(), Running, outcome, "kept".into(), false)
                .await?
        );
    }
    let chat = store.acquire(owner.clone()).await?;
    let binding = BindingId::random()?;
    chat.add_binding(Binding {
        id: binding.clone(),
        agent_instance: "pi".into(),
        compatibility: "test".into(),
        native: None,
    })
    .await?;
    chat.activate(None, binding.clone(), RecordId::random()?)
        .await?;
    let rejected = OperationId::random()?;
    let claim = chat
        .prepare_bot_delivery(
            Delivery {
                operation: rejected.clone(),
                binding: binding.clone(),
                kind: DeliveryKind::Input {
                    run: RunId::random()?,
                },
                state: DeliveryState::Prepared,
            },
            BotOffer {
                scope: scope.clone(),
                task: TaskId::parse(&refused.id)?,
            },
        )
        .await?;
    chat.transition_delivery(
        rejected.clone(),
        DeliveryState::Prepared,
        DeliveryState::Uncertain,
    )
    .await?;
    chat.transition_delivery(rejected, DeliveryState::Uncertain, DeliveryState::Rejected)
        .await?;
    assert!(chat.withdraw_bot_offer(claim, None).await.is_err());
    let operation = OperationId::random()?;
    let offer = BotOffer {
        scope: scope.clone(),
        task: TaskId::parse(&attempted.id)?,
    };
    chat.prepare_bot_delivery(
        Delivery {
            operation: operation.clone(),
            binding,
            kind: DeliveryKind::Input {
                run: RunId::random()?,
            },
            state: DeliveryState::Prepared,
        },
        offer,
    )
    .await?;
    chat.transition_delivery(operation, DeliveryState::Prepared, DeliveryState::Uncertain)
        .await?;
    drop(chat);
    drop(store);
    let store = Store::open(Some(state.clone())).await?;
    assert_eq!(
        store
            .pending_bot_result(owner.clone(), scope.clone())
            .await?
            .unwrap()
            .id,
        unsent.id
    );
    store.recover_bot_tasks().await?;
    assert!(store
        .pending_bot_result(owner.clone(), scope.clone())
        .await?
        .is_none());
    let sql = rusqlite::Connection::open(state.join("history.sqlite3"))?;
    for (task, phase) in [
        (&attempted, "uncertain"),
        (&unsent, "retired"),
        (&refused, "rejected"),
    ] {
        assert_eq!(
            sql.query_row(
                "SELECT phase FROM bot_result_outbox WHERE task=?",
                [&task.id],
                |r| r.get::<_, String>(0)
            )?,
            phase
        );
    }
    drop(store);
    sql.execute_batch("DROP TABLE bot_result_outbox")?;
    drop(sql);
    let legacy = Store::open(Some(state)).await?;
    assert!(legacy
        .pending_bot_result(owner.clone(), scope)
        .await?
        .is_none());
    let tasks = legacy.bot_tasks(owner).await?;
    assert_eq!(tasks.len(), 3);
    for task in tasks {
        assert_eq!(
            task.state,
            if task.id == refused.id {
                Completed
            } else {
                Uncertain
            }
        );
        assert!(!task.delivered && task.summary == "kept");
    }
    Ok(())
}

#[tokio::test]
async fn v26_reply_history_is_readable_before_upgrade_and_keeps_its_timestamp() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let id = ConversationId::random()?;
    let store = Store::open(Some(state.clone())).await?;
    let chat = store
        .create(id.clone(), tmp.path().into(), "Earlier".into())
        .await?;
    let binding = BindingId::random()?;
    chat.add_binding(Binding {
        id: binding.clone(),
        agent_instance: "pi".into(),
        compatibility: "test".into(),
        native: None,
    })
    .await?;
    chat.activate(None, binding.clone(), RecordId::random()?)
        .await?;
    chat.append(Record {
        id: RecordId::random()?,
        binding,
        run: Some(RunId::random()?),
        native_item: None,
        content: RecordContent::Assistant {
            text: "recorded".into(),
            completed_unix_ms: Some(1_700_000_000_123),
        },
        attachments: vec![],
    })
    .await?;
    drop(chat);
    drop(store);
    let sql = rusqlite::Connection::open(state.join("history.sqlite3"))?;
    remove_bot_tables(&sql)?;
    sql.pragma_update(None, "user_version", 26)?;
    let inspection = Inspection::new(Some(state.clone()));
    assert_eq!(inspection.recent().await?[0].id, id);
    assert_eq!(
        inspection.session_info(id.clone()).await?["title"],
        "Earlier"
    );
    assert_eq!(
        sql.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?,
        26
    );
    let store = Store::open(Some(state)).await?;
    create(&store, tmp.path()).await?;
    let history = store.acquire(id).await?.recent_records(None).await?;
    assert!(history.entries.iter().any(|(_, entry)| matches!(entry,
        LocalRecord::Captured(Record {
            content: RecordContent::Assistant { text, completed_unix_ms: Some(1_700_000_000_123) }, ..
        }) if text == "recorded"
    )));
    Ok(())
}

#[tokio::test]
async fn legacy_delivery_preserves_the_summary_without_guessing_an_outcome() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let store = Store::open(Some(state.clone())).await?;
    let owner = create(&store, tmp.path()).await?;
    store
        .bot_request(Request::Routes {
            routes: vec![choice()],
        })
        .await?;
    let task = job(&owner, tmp.path())?;
    assert!(
        store
            .reserve_bot_task(task.clone(), BotScope::random()?)
            .await?
    );
    drop(store);
    let sql = rusqlite::Connection::open(state.join("history.sqlite3"))?;
    sql.execute_batch(
        "DROP INDEX bot_work; ALTER TABLE bot_tasks DROP COLUMN role; ALTER TABLE bot_tasks DROP COLUMN work;
         DROP INDEX bot_legacy;
         ALTER TABLE bot_tasks DROP COLUMN legacy;
         ALTER TABLE bot_tasks DROP COLUMN user_cancelled;
         ALTER TABLE bot_tasks DROP COLUMN delivered;
                       UPDATE bot_tasks SET state='delivered', summary='Failed: untrusted text';
                       DROP TABLE app_returns; PRAGMA user_version=26;",
    )?;
    drop(sql);
    let inspection = Inspection::new(Some(state.clone()));
    assert!(inspection.recent().await?.is_empty());
    assert!(matches!(
        inspection
            .session_info(ConversationId::parse(&owner)?)
            .await,
        Err(Error::Missing(_))
    ));
    let reopened = Store::open(Some(state)).await?;
    let migrated = reopened
        .bot_task_for(ConversationId::parse(&task.target)?)
        .await?
        .unwrap();
    assert_eq!(migrated.state, Uncertain);
    assert!(migrated.delivered);
    assert_eq!(migrated.summary, "Failed: untrusted text");
    Ok(())
}

#[tokio::test]
async fn v27_keeps_the_target_without_inventing_positions_or_user_cancellation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let store = Store::open(Some(state.clone())).await?;
    let owner = create(&store, tmp.path()).await?;
    store
        .bot_request(Request::Routes {
            routes: vec![choice()],
        })
        .await?;
    let task = job(&owner, tmp.path())?;
    let target = ConversationId::parse(&task.target)?;
    store
        .reserve_bot_task(task.clone(), BotScope::random()?)
        .await?;
    store
        .create(
            target.clone(),
            tmp.path().canonicalize()?,
            "Original peer".into(),
        )
        .await?;
    store
        .transition_bot_task(
            task.id.clone(),
            Running,
            Stopped,
            "old receipt".into(),
            false,
        )
        .await?;
    drop(store);
    let sql = rusqlite::Connection::open(state.join("history.sqlite3"))?;
    sql.execute_batch("DROP TABLE bot_result_outbox; UPDATE bot_tasks SET delivered=1;")?;
    sql.execute_batch(
        "DROP INDEX bot_work; ALTER TABLE bot_tasks DROP COLUMN role; ALTER TABLE bot_tasks DROP COLUMN work;
         DROP INDEX bot_legacy; ALTER TABLE bot_tasks DROP COLUMN legacy;
                       ALTER TABLE bot_tasks DROP COLUMN user_cancelled; DROP TABLE app_returns; PRAGMA user_version=27;",
    )?;
    drop(sql);
    let reopened = Store::open(Some(state.clone())).await?;
    let old = reopened.bot_task_for(target.clone()).await?.unwrap();
    assert!(old.delivered && !old.user_cancelled && old.state == Stopped);
    assert_eq!(old.summary, "old receipt");
    assert_eq!(
        reopened.acquire(target).await?.info().await?.title,
        "Original peer"
    );
    let bot = reopened.acquire(ConversationId::parse(&owner)?).await?;
    assert!(bot.recent_records(None).await?.entries.is_empty());
    let index = Inspection::new(Some(state)).bot_index().await?;
    assert_eq!(index.legacy[&owner], [task.target]);
    Ok(())
}

#[tokio::test]
async fn v28_continues_the_same_session_without_inventing_a_responsibility() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("state");
    let store = Store::open(Some(root.clone())).await?;
    let owner = create(&store, temp.path()).await?;
    store
        .bot_request(Request::Routes {
            routes: vec![choice()],
        })
        .await?;
    let task = job(&owner, temp.path())?;
    let target = ConversationId::parse(&task.target)?;
    assert!(
        store
            .reserve_bot_task(task.clone(), BotScope::random()?)
            .await?
    );
    let lease = store
        .create(target.clone(), temp.path().into(), "Peer".into())
        .await?;
    lease
        .save_shared_route(serde_json::to_string(&task.route)?)
        .await?;
    drop(lease);
    assert!(
        store
            .transition_bot_task(task.id.clone(), Running, Stopped, "cancelled".into(), true)
            .await?
    );
    drop(store);
    rusqlite::Connection::open(root.join("history.sqlite3"))?.execute_batch(
        "DROP TABLE bot_result_outbox; UPDATE bot_tasks SET delivered=1; DROP INDEX bot_work; ALTER TABLE bot_tasks DROP COLUMN role; ALTER TABLE bot_tasks DROP COLUMN work; DROP TABLE app_returns; PRAGMA user_version=28;"
    )?;
    let store = Store::open(Some(root.clone())).await?;
    let old = store
        .managed_bot_target(ConversationId::parse(&owner)?, target)
        .await?
        .unwrap();
    assert!(old.work.is_none() && old.role.is_none() && old.user_cancelled && old.delivered);
    assert_eq!(old.summary, "cancelled");
    assert_eq!(
        Inspection::new(Some(root)).bot_index().await?.routes[&task.target],
        task.route
    );
    assert!(
        store
            .continue_bot_task(
                Task {
                    id: TaskId::random()?.as_str().into(),
                    ..task
                },
                TaskId::parse(&old.id)?,
                BotScope::random()?
            )
            .await?
    );
    Ok(())
}

#[tokio::test]
async fn recent_history_preserves_running_assignments_and_deduplication() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cwd = tmp.path();
    let store = Store::open(Some(cwd.join("state"))).await?;
    let owner = create(&store, cwd).await?;
    store
        .bot_request(Request::Routes {
            routes: vec![choice()],
        })
        .await?;
    let running = job(&owner, cwd)?;
    let scope = BotScope::random()?;
    assert!(
        store
            .reserve_bot_task(running.clone(), scope.clone())
            .await?
    );
    let first = Task {
        work: Some("parser".into()),
        role: Some("implement".into()),
        ..job(&owner, cwd)?
    };
    let inspection = Inspection::new(Some(cwd.join("state")));
    let mut created = None;
    for i in 0..65 {
        let task = if i == 0 {
            first.clone()
        } else {
            job(&owner, cwd)?
        };
        assert!(store.reserve_bot_task(task.clone(), scope.clone()).await?);
        if i == 0 {
            store
                .create(
                    ConversationId::parse(&task.target)?,
                    cwd.into(),
                    "Renamed".into(),
                )
                .await?;
            assert!(inspection.bot_target_origins().await?.is_empty());
        } else if i == 1 {
            let target = store
                .create_provisional(ConversationId::parse(&task.target)?, cwd.into(), None, None)
                .await?;
            target
                .save_assignment_target(TaskId::parse(&task.id)?)
                .await?;
            created = Some(task.target.clone());
        }
        assert!(
            store
                .transition_bot_task(task.id, Running, Stopped, String::new(), false)
                .await?
        );
    }
    let recent = store.bot_request(Request::List).await?.tasks;
    assert!(recent.len() < 66 && recent.contains(&running));
    assert!(!recent.iter().any(|t| t.id == first.id));
    assert_eq!(
        store
            .bot_task_for(ConversationId::parse(&first.target)?)
            .await?
            .unwrap()
            .state,
        Stopped
    );
    assert!(!store.reserve_bot_task(first.clone(), scope.clone()).await?);
    drop(store);
    let store = Store::open(Some(cwd.join("state"))).await?;
    let bot = ConversationId::parse(&owner)?;
    assert_eq!(
        store
            .pending_bot_result(bot.clone(), scope.clone())
            .await?
            .unwrap()
            .id,
        first.id
    );
    store
        .retire_bot_scope(scope.clone(), BotRetirement::StopAll)
        .await?;
    assert!(
        store
            .transition_bot_task(running.id, Running, Completed, "late".into(), false)
            .await?
    );
    assert!(store
        .pending_bot_result(bot.clone(), scope)
        .await?
        .is_none());
    let found = store
        .bot_work(bot.clone(), "parser".into(), first.role.clone())
        .await?;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, first.id);
    assert!(store
        .bot_work(bot.clone(), "parser".into(), Some("qa".into()))
        .await?
        .is_empty());
    let next = Task {
        id: TaskId::random()?.as_str().into(),
        ..first.clone()
    };
    assert!(
        store
            .continue_bot_task(next.clone(), TaskId::parse(&first.id)?, BotScope::random()?)
            .await?
    );
    assert!(
        store
            .transition_bot_task(next.id.clone(), Running, Completed, String::new(), false)
            .await?
    );
    let stale = Task {
        id: TaskId::random()?.as_str().into(),
        ..first.clone()
    };
    assert!(store
        .continue_bot_task(stale, TaskId::parse(&first.id)?, BotScope::random()?)
        .await
        .is_err());
    let found = store.bot_work(bot, "parser".into(), None).await?;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, next.id);
    let origins = inspection.bot_target_origins().await?;
    assert_eq!(origins.len(), 1);
    assert!(origins[&created.unwrap()] > 0);
    Ok(())
}

#[tokio::test]
async fn managed_reservation_requires_the_target_lease_and_exact_uncertain_predecessor(
) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cwd = tmp.path();
    let root = cwd.join("state");
    let store = Store::open(Some(root.clone())).await?;
    let owner = create(&store, cwd).await?;
    store
        .bot_request(Request::Routes {
            routes: vec![choice()],
        })
        .await?;
    let target = ConversationId::random()?;
    let lease = store
        .create(target.clone(), cwd.into(), "Human".into())
        .await?;
    let sibling = store
        .create(ConversationId::random()?, cwd.into(), "Other".into())
        .await?;
    let first = Task {
        target: target.as_str().into(),
        ..job(&owner, cwd)?
    };
    let scope = BotScope::random()?;
    assert!(sibling
        .assign_managed_target(first.clone(), None, scope.clone())
        .await
        .is_err());
    assert!(
        lease
            .assign_managed_target(first.clone(), None, scope.clone())
            .await?
    );
    store.recover_bot_tasks().await?;
    let next = Task {
        id: TaskId::random()?.as_str().into(),
        ..first.clone()
    };
    let prior = TaskId::parse(&first.id)?;
    assert!(store
        .continue_bot_task(next.clone(), prior.clone(), scope.clone())
        .await
        .is_err());
    assert!(lease
        .assign_managed_target(next.clone(), None, scope.clone())
        .await
        .is_err());
    let rival = Task {
        id: TaskId::random()?.as_str().into(),
        ..next.clone()
    };
    let (left, right) = tokio::join!(
        lease.assign_managed_target(next, Some(prior.clone()), BotScope::random()?),
        lease.assign_managed_target(rival, Some(prior.clone()), BotScope::random()?)
    );
    assert!(matches!(
        (left, right),
        (Ok(true), Err(Error::Conflict(_))) | (Err(Error::Conflict(_)), Ok(true))
    ));
    let owner = ConversationId::parse(&owner)?;
    assert_eq!(
        store.owned_bot_task(owner, prior).await?.unwrap().state,
        Uncertain
    );
    assert!(Inspection::new(Some(root))
        .bot_target_origins()
        .await?
        .is_empty());
    Ok(())
}

#[tokio::test]
async fn unrelated_sessions_foreign_projects_and_non_bots_cannot_claim_jobs() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cwd = tmp.path();
    let other = cwd.join("other");
    fs::create_dir(&other)?;
    isolate_project(&other);
    let store = Store::open(Some(cwd.join("state"))).await?;
    let owner = create(&store, cwd).await?;
    let foreign = create(&store, &other).await?;
    let chat = ConversationId::random()?;
    store
        .create(chat.clone(), cwd.into(), "User".into())
        .await?;
    store
        .bot_request(Request::Routes {
            routes: vec![choice()],
        })
        .await?;
    let task = job(&owner, cwd)?;
    for denied in [
        job(chat.as_str(), cwd)?,
        job(&owner, &other)?,
        Task {
            target: chat.as_str().into(),
            ..task.clone()
        },
    ] {
        assert!(store
            .reserve_bot_task(denied, BotScope::random()?)
            .await
            .is_err());
    }
    assert!(
        store
            .reserve_bot_task(task.clone(), BotScope::random()?)
            .await?
    );
    assert!(
        store
            .transition_bot_task(task.id.clone(), Running, Failed, "failed".into(), false)
            .await?
    );
    let takeover = Task {
        target: task.target,
        ..job(&foreign, &other)?
    };
    assert!(store
        .reserve_bot_task(takeover, BotScope::random()?)
        .await
        .is_err());
    assert!(store
        .bot_tasks(ConversationId::parse(&foreign)?)
        .await?
        .is_empty());
    Ok(())
}
