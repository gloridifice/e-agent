use super::*;
use e_runtime::bot::Choice;

#[tokio::test]
async fn assignment_respects_remote_control_reconnect_and_new_local_input() -> anyhow::Result<()> {
    let temp = tempfile::tempdir_in(e_runtime::platform::paths::storage_path(
        std::env::temp_dir(),
    ))?;
    let root = temp.path().join("state");
    let store = Store::open(Some(root.clone())).await?;
    let catalog =
        crate::host_catalog::HostCatalog::open(Some(root), temp.path().join("config.toml")).await?;
    let mount = catalog.register(temp.path().to_owned()).await?;
    let scope = Scope::open(catalog, mount).await?;
    let cwd = scope.workspace.clone();
    let owner = store
        .bot_request(Request::Create { cwd: cwd.clone() })
        .await?
        .selected
        .unwrap();
    let route = Route {
        backend: BackendId::Pi,
        model: Some(ModelSelection {
            provider: "local".into(),
            model: "fixture".into(),
            reasoning_effort: None,
        }),
    };
    store
        .bot_request(Request::Routes {
            routes: vec![Choice {
                bot_decides: false,
                route: route.clone(),
                note: String::new(),
                enabled: true,
            }],
        })
        .await?;
    let target = ConversationId::random()?;
    let mut task = Task {
        id: TaskId::random()?.as_str().into(),
        owner,
        target: target.as_str().into(),
        work: None,
        role: None,
        title: "work".into(),
        cwd: cwd.clone(),
        route: route.clone(),
        state: Running,
        delivered: false,
        user_cancelled: false,
        summary: String::new(),
    };
    assert!(
        store
            .reserve_bot_task(task.clone(), BotScope::random()?)
            .await?
    );
    store
        .create(target.clone(), cwd, "peer".into())
        .await?
        .save_shared_route(serde_json::to_string(&route)?)
        .await?;
    let mut actor =
        Actor::open(store, target, 1, None, BranchLaunch::default(), Weak::new()).await?;
    actor
        .submit_ordinary(
            0,
            None,
            "not sent".into(),
            route.clone(),
            PromptDelivery::AfterTurn,
        )
        .await?;
    actor.track_assignment(task.clone());
    actor.retire("startup failed").await;
    task.state = Failed;
    let (_link, link) = watch::channel(());
    let visitor = Remote {
        scope,
        link: link.clone(),
        creating: false,
        evict: Default::default(),
        #[cfg(feature = "lan")]
        content: None,
    };
    let (out, _rx) = mpsc::channel(32);
    actor.join(1, Some(visitor), None, None, out).await?;
    actor.update_subscriptions(|peers| peers.take_control(1))?;
    let (_grant, grant) = watch::channel(());
    let (controller, _inbox) = mpsc::channel(1);
    let (reply, _rx) = oneshot::channel();
    let mut command = BotControl {
        scope: BotScope::random()?,
        task,
        route: route.clone(),
        key: TaskId::random()?,
        prompt: Some("next phase".into()),
        dispatch: None,
        permit: Permit {
            turn: grant,
            controller: controller.downgrade(),
        },
        managed: None,
        reply,
        issued: Instant::now(),
    };
    assert_eq!(
        actor.apply_control(&command).await.unwrap_err().to_string(),
        "Assignment requires local control"
    );
    actor.update_subscriptions(|peers| peers.leave(1, false));
    assert!(actor.subscriptions.reserved());
    command.issued = Instant::now();
    assert_eq!(
        actor.apply_control(&command).await.unwrap_err().to_string(),
        "Assignment control reserved"
    );
    actor.update_subscriptions(|peers| peers.release(&link));
    let (out, _local) = mpsc::channel(32);
    actor.join(2, None, None, None, out).await?;
    assert_eq!(
        actor.apply_control(&command).await.unwrap_err().to_string(),
        "Assignment interrupted by controller"
    );
    command.issued = Instant::now();
    actor
        .submit_ordinary(
            1,
            Some((2, actor.subscriptions.generation())),
            "my queue".into(),
            route,
            PromptDelivery::AfterTurn,
        )
        .await?;
    assert!(actor.apply_control(&command).await.is_err());
    let pending = actor.scheduler.head().unwrap();
    assert_eq!(pending.text, "my queue");
    actor.cancel_submission(pending.id).await?;
    actor.retire("startup failed").await;
    command.issued = Instant::now();
    use crate::storage::{self, Delivery, DeliveryKind, DeliveryState, RecordId};
    let lease = actor.lease.as_ref().unwrap().clone();
    let binding = storage::BindingId::random()?;
    lease
        .add_binding(storage::Binding {
            id: binding.clone(),
            agent_instance: "pi".into(),
            compatibility: "test".into(),
            native: None,
        })
        .await?;
    lease
        .activate(None, binding.clone(), RecordId::random()?)
        .await?;
    let operation = storage::OperationId::random()?;
    lease
        .prepare_delivery(Delivery {
            operation: operation.clone(),
            binding,
            kind: DeliveryKind::Input {
                run: RunId::random()?,
            },
            state: DeliveryState::Prepared,
        })
        .await?;
    lease
        .transition_delivery(
            operation.clone(),
            DeliveryState::Prepared,
            DeliveryState::Uncertain,
        )
        .await?;
    assert!(actor.apply_control(&command).await.is_err());
    assert!(actor.scheduler.is_empty() && !actor.scheduler.awaiting_confirmation());
    let owner = (2, actor.subscriptions.generation());
    assert!(matches!(
        actor
            .submit_ordinary(
                42,
                Some(owner),
                "private input".into(),
                command.route.clone(),
                PromptDelivery::AfterTurn
            )
            .await?,
        Some(ServerMessage::RecoveryRequired { id: 42 })
    ));
    lease
        .transition_delivery(operation, DeliveryState::Uncertain, DeliveryState::Rejected)
        .await?;
    assert!(actor.apply_control(&command).await.is_err());
    actor.confirm_recovery(42, false, owner).await?;
    let client = actor.store.root.join("private-drafts/desktop-protected");
    std::fs::create_dir_all(&client)?;
    let checkpoint = client.join(format!("{}.json", actor.id.as_str()));
    std::fs::write(&checkpoint, b"private draft")?;
    assert!(actor.apply_control(&command).await.is_err());
    assert_eq!(std::fs::read(&checkpoint)?, b"private draft");
    std::fs::remove_file(checkpoint)?;
    let directory: Vec<_> = serde_json::from_value(json!([{"id":"local","name":"Local","models":[
        {"id":"fixture","name":"Fixture","reasoning":{"efforts":[{"id":"high","name":"High"}]}}
    ]}]))?;
    actor
        .store
        .save_detached_model_catalog(BackendId::Pi, &directory)
        .await?;
    actor
        .store
        .bot_request(Request::Routes {
            routes: vec![Choice {
                bot_decides: true,
                route: command.route.clone(),
                enabled: true,
                note: String::new(),
            }],
        })
        .await?;
    command.route.model.as_mut().unwrap().reasoning_effort = Some("high".into());
    actor.apply_control(&command).await?;
    assert!(actor.bindings.fresh());
    assert!(actor.local_controller());
    let pending = actor.scheduler.head().unwrap();
    assert_eq!(pending.text, "next phase");
    assert_eq!(pending.route, command.route);
    actor.live_model = command.route.model.clone();
    actor.models = directory.clone();
    actor.check_assignment_dispatch(pending).await?;
    actor.models.clear();
    assert!(actor.check_assignment_dispatch(pending).await.is_err());
    actor.models = directory.clone();
    actor
        .store
        .save_detached_model_catalog(BackendId::Pi, &[])
        .await?;
    assert!(actor.check_assignment_dispatch(pending).await.is_err());
    actor
        .store
        .save_detached_model_catalog(BackendId::Pi, &directory)
        .await?;
    actor.retire("second startup failure").await;
    command.task = actor.store.bot_task_for(actor.id.clone()).await?.unwrap();
    assert_eq!(command.task.state, Failed);
    command.key = TaskId::random()?;
    actor.bindings.mark_cleanup_unconfirmed();
    assert!(actor.apply_control(&command).await.is_err());
    assert!(actor.scheduler.is_empty());
    Ok(())
}
