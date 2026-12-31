use super::*;

pub(super) async fn check(
    client: &mut Connection,
    generation: u64,
    parent: Binding,
    dir: &Path,
    endpoint: &Endpoint,
    conversation: &str,
) {
    let mut binding = Some(parent);
    let mut children = std::collections::HashMap::new();
    while children.len() < 2 {
        if let ServerMessage::Update {
            update: Update::ChildTask(child),
            ..
        } = next(client).await
        {
            children.insert(child.label, child.task);
        }
    }
    let tasks = || {
        Store::read_task_list(
            endpoint.state_dir().to_owned(),
            ConversationId::parse(conversation).unwrap(),
        )
    };
    let original = tasks()
        .await
        .unwrap()
        .into_iter()
        .find(|t| t.id.as_str() == children["Retire"])
        .unwrap();
    fs::write(dir.join("finish-interrupt"), []).unwrap();
    assert_eq!(
        act(client, generation, 13, parent, Action::Interrupt).await,
        None
    );
    settle(client, &mut binding).await;
    let release = async |client: &mut Connection, label: &str| {
        fs::write(dir.join(label), []).unwrap();
        loop {
            if let ServerMessage::Update {
                update:
                    Update::ChildSettled {
                        task, succeeded, ..
                    },
                ..
            } = next(client).await
            {
                assert_eq!(task, children[label]);
                assert!(succeeded);
                break;
            }
        }
    };
    release(client, "Resume").await;
    // Round-trip after settlement to distinguish a held result from a slow callback.
    assert_rejected(
        client,
        generation,
        14,
        parent,
        Action::Delegate {
            agent: "dsh".into(),
            brief: "manual".into(),
        },
        "Controller delegation is unsupported for this parent",
    )
    .await;
    assert!(tasks()
        .await
        .unwrap()
        .iter()
        .any(|t| t.id.as_str() == children["Resume"]
            && t.child_state == TaskChildState::Completed
            && t.delivery_state == TaskDeliveryState::Pending));
    assert_eq!(
        act(client, generation, 15, parent, Action::ResumeCallbacks).await,
        None
    );
    settle(client, &mut binding).await;
    assert_eq!(binding, Some(parent));
    assert!(tasks()
        .await
        .unwrap()
        .iter()
        .any(|t| t.id.as_str() == children["Resume"]
            && t.delivery_state == TaskDeliveryState::Consumed));
    let switch = Action::Submit {
        text: "replacement".into(),
        route: Route {
            backend: BackendId::Dsh,
            model: None,
        },
        delivery: PromptDelivery::AfterTurn,
    };
    assert_eq!(act(client, generation, 16, parent, switch).await, None);
    settle(client, &mut binding).await;
    let replacement = binding.unwrap();
    assert_ne!(replacement, parent);
    assert_rejected(
        client,
        generation,
        17,
        parent,
        Action::CancelChild {
            task: children["Retire"].clone(),
        },
        "Stale native binding",
    )
    .await;
    release(client, "Retire").await;
    settle(client, &mut binding).await;
    assert_eq!(binding, Some(replacement));
    assert_rejected(
        client,
        generation,
        18,
        replacement,
        Action::ResumeCallbacks,
        "Background wake-ups are not paused",
    )
    .await;
    let details = Store::read_task_details(
        endpoint.state_dir().to_owned(),
        ConversationId::parse(conversation).unwrap(),
        original.id,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(details.task.parent_binding, original.parent_binding);
    assert_eq!(details.task.parent_epoch, original.parent_epoch);
    assert_eq!(details.task.delivery_state, TaskDeliveryState::Consumed);
    assert!(details
        .task
        .result_summary
        .unwrap()
        .contains("delegated answer"));
    assert!(details.history.unwrap().is_some());
    let callback = fs::read_to_string(dir.join("replacement-callback")).unwrap();
    assert_eq!(callback.matches(&children["Retire"]).count(), 1);
    assert!(!callback.contains(&children["Resume"]));
}
