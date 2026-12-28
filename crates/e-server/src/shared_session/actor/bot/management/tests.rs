use super::*;
use crate::storage::{self, Delivery, DeliveryKind, DeliveryState, RecordId};

async fn target(root: &std::path::Path) -> anyhow::Result<(Actor, ConversationId, Route)> {
    let store = Store::open(Some(root.join("state"))).await?;
    let cwd = root.to_path_buf();
    let owner = store
        .bot_request(Request::Create { cwd: cwd.clone() })
        .await?
        .selected
        .unwrap();
    let route = Route {
        backend: BackendId::Codex,
        model: Some(ModelSelection {
            provider: "test".into(),
            model: "fixture".into(),
            reasoning_effort: None,
        }),
    };
    let id = ConversationId::random()?;
    store
        .create(id.clone(), cwd, "User session".into())
        .await?
        .save_shared_route(serde_json::to_string(&route)?)
        .await?;
    let actor = Actor::open(store, id, 1, None, BranchLaunch::default(), Weak::new()).await?;
    Ok((actor, ConversationId::parse(&owner)?, route))
}

fn transfer(
    actor: &Actor,
    owner: ConversationId,
    permit: Permit,
) -> (
    BotManage,
    oneshot::Receiver<anyhow::Result<Option<Managed>>>,
) {
    let (reply, result) = oneshot::channel();
    (
        BotManage {
            owner,
            target: actor.id.clone(),
            cwd: actor.cwd.clone(),
            previous: None,
            dispatch: None,
            recover: false,
            issued: Instant::now(),
            permit,
            reply,
        },
        result,
    )
}

#[tokio::test]
async fn takeover_fences_remote_control_reservations_and_local_intervention() -> anyhow::Result<()>
{
    let temp = tempfile::tempdir_in(e_runtime::platform::paths::storage_path(
        std::env::temp_dir(),
    ))?;
    let (mut actor, owner, route) = target(temp.path()).await?;
    let (incoming, mut inbox) = mpsc::channel(2);
    let catalog = crate::host_catalog::HostCatalog::open(
        Some(temp.path().join("state")),
        temp.path().join("config.toml"),
    )
    .await?;
    let mount = catalog.register(actor.cwd.clone()).await?;
    let (_link, link) = watch::channel(());
    let visitor = Remote {
        scope: Scope::open(catalog, mount).await?,
        link,
        creating: false,
        evict: Default::default(),
        #[cfg(feature = "lan")]
        content: None,
    };
    let (server, receiver) = mpsc::channel(8);
    let (grant, turn) = watch::channel(());
    let permit = || Permit {
        turn: turn.clone(),
        controller: server.downgrade(),
    };
    let (out, mut remote) = mpsc::channel(32);
    actor.join(1, Some(visitor), None, None, out).await?;
    let (mut command, _result) = transfer(&actor, owner.clone(), permit());
    actor.update_subscriptions(|s| s.take_control(1))?;
    let before = actor.subscriptions.generation();
    assert!(actor.apply_management(&command, &inbox).await.is_err());
    assert!(actor.subscriptions.owns_live(1, before));
    command.issued = Instant::now();
    assert!(incoming
        .try_send(Command::Message {
            client: 1,
            message: ClientMessage::Act {
                generation: before,
                id: 1,
                binding: None,
                action: Action::StopMain,
            }
        })
        .is_ok());
    assert!(actor.apply_management(&command, &inbox).await.is_err());
    assert!(actor.subscriptions.owns_live(1, before));
    assert!(inbox.try_recv().is_ok());
    let handle = actor.apply_management(&command, &inbox).await?.unwrap();
    assert!(actor.subscriptions.owner().is_none() && actor.scheduler.is_empty());
    assert!(std::iter::from_fn(|| remote.try_recv().ok()).any(|wire| matches!(wire.as_ref(),
        ServerMessage::Update { update: Update::Control(control), .. } if !control.controller && control.generation > before)));
    actor.update_subscriptions(|s| s.take_control(1))?;
    assert!(!handle.valid());
    actor.update_subscriptions(|s| s.leave(1, false));
    assert!(actor.subscriptions.reserved());
    let (cancelled, pending) = transfer(&actor, owner.clone(), permit());
    drop(pending);
    assert!(actor.apply_management(&cancelled, &inbox).await.is_err());
    assert!(actor.subscriptions.reserved());
    command.issued = Instant::now();
    let second = actor.apply_management(&command, &inbox).await?.unwrap();
    assert!(!actor.subscriptions.reserved());
    let (out, _local) = mpsc::channel(32);
    actor.join(2, None, None, None, out).await?;
    let generation = actor.subscriptions.generation();
    assert!(!second.valid() && actor.subscriptions.owns_live(2, generation));
    command.issued = Instant::now();
    actor.operations.acquire_shell(2, generation, 3)?;
    assert!(actor.apply_management(&command, &inbox).await.is_err());
    actor.operations.release_shell(2, generation, 3);
    actor
        .submit_ordinary(
            4,
            Some((2, generation)),
            "human work".into(),
            route,
            PromptDelivery::AfterTurn,
        )
        .await?;
    assert!(actor.apply_management(&command, &inbox).await.is_err());
    let queued = actor.scheduler.head().unwrap();
    assert_eq!(queued.text, "human work");
    actor.cancel_submission(queued.id).await?;
    let (revoked, _response) = transfer(&actor, owner, permit());
    drop(grant);
    assert!(actor.apply_management(&revoked, &inbox).await.is_err());
    let (_fresh, turn) = watch::channel(());
    command.permit.turn = turn;
    drop(receiver);
    assert!(actor.apply_management(&command, &inbox).await.is_err());
    assert!(actor.subscriptions.owns_live(2, generation));
    Ok(())
}

#[tokio::test]
async fn recovery_retires_only_the_failed_binding_and_never_confirms_private_input(
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut actor, owner, route) = target(temp.path()).await?;
    let lease = actor.lease.as_ref().unwrap().clone();
    let binding = storage::BindingId::random()?;
    lease
        .add_binding(storage::Binding {
            id: binding.clone(),
            agent_instance: "codex".into(),
            compatibility: "fixture".into(),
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
    actor.retire("worker lost").await;
    let (out, _local) = mpsc::channel(32);
    let frontend = LocalFrontend {
        registration: crate::prompts::Registration::new(
            e_runtime::prompt::Frontend::Desktop,
            0,
            &Default::default(),
            ["desktop.image", "desktop.chart"]
                .map(|id| e_runtime::prompt::Section {
                    id: id.into(),
                    text: id.into(),
                })
                .to_vec(),
        )?,
        pid: None,
        continuity: None,
    };
    actor.join(7, None, Some(frontend), None, out).await?;
    let controller = (7, actor.subscriptions.generation());
    let (server, _rx) = mpsc::channel(8);
    let (_grant, turn) = watch::channel(());
    let (mut command, _result) = transfer(
        &actor,
        owner,
        Permit {
            turn,
            controller: server.downgrade(),
        },
    );
    let (_incoming, inbox) = mpsc::channel(1);
    command.recover = true;
    assert!(
        actor.apply_management(&command, &inbox).await.is_err(),
        "draft state not yet reported"
    );
    actor
        .message(
            7,
            ClientMessage::AssignmentInput {
                generation: controller.1,
                pending: false,
            },
            None,
        )
        .await;
    command.recover = false;
    assert!(
        actor.apply_management(&command, &inbox).await.is_err(),
        "takeover is not recovery consent"
    );
    command.recover = true;
    assert!(matches!(
        actor
            .submit_ordinary(
                1,
                Some(controller),
                "private".into(),
                route,
                PromptDelivery::AfterTurn
            )
            .await?,
        Some(ServerMessage::RecoveryRequired { id: 1 })
    ));
    assert!(actor.apply_management(&command, &inbox).await.is_err());
    actor.confirm_recovery(1, false, controller).await?;
    let dir = actor.store.root.join("private-drafts/desktop-local");
    std::fs::create_dir_all(&dir)?;
    let checkpoint = dir.join(format!("{}.json", actor.id.as_str()));
    std::fs::write(&checkpoint, b"private")?;
    assert!(actor.apply_management(&command, &inbox).await.is_err());
    assert_eq!(std::fs::read(&checkpoint)?, b"private");
    std::fs::remove_file(checkpoint)?;
    let decision = ApprovalKey {
        binding: Binding {
            instance: 1,
            epoch: 1,
        },
        request_id: "pending".into(),
    };
    actor.approval = Some(decision.clone());
    assert!(actor.apply_management(&command, &inbox).await.is_err());
    assert_eq!(actor.approval.take(), Some(decision));
    actor.native_children_unverified = true;
    assert!(actor.apply_management(&command, &inbox).await.is_err());
    actor.native_children_unverified = false;
    assert_eq!(actor.subscriptions.owner(), Some(controller));
    assert_eq!(lease.unsettled(None).await?.len(), 1);
    let handle = actor.apply_management(&command, &inbox).await?.unwrap();
    assert!(handle.valid() && actor.scheduler.is_empty() && actor.bindings.fresh());
    assert!(lease.requires_fresh_binding().await? && lease.unsettled(None).await?.is_empty());
    assert_eq!(
        lease.delivery(operation).await?.unwrap().state,
        DeliveryState::Uncertain
    );
    assert!(actor.store.bot_task_for(actor.id.clone()).await?.is_none());
    actor.bindings.mark_cleanup_unconfirmed();
    command.recover = false;
    command.issued = Instant::now();
    assert!(actor.apply_management(&command, &inbox).await.is_err());
    Ok(())
}
