use super::*;

#[tokio::test]
async fn pi_local_handling_requires_both_observations_on_the_same_dispatch() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = storage::Store::open(Some(tmp.path().join("state"))).await?;
    let lease = store
        .create_provisional(
            storage::ConversationId::random()?,
            tmp.path().into(),
            None,
            None,
        )
        .await?;
    let session = AttachedSession {
        id: "current".into(),
        status: e_runtime::agent::AgentStatus::Idle,
        protocol_version: None,
        max_frame_bytes: None,
        provider: None,
        model: None,
        mode: None,
        title: None,
        workspace: None,
    };
    let (mut log, _) = LiveTranscript::attach(
        lease.clone(),
        BackendId::Pi,
        &session,
        None,
        "test".into(),
        None,
        None,
    )
    .await?;
    let op = OperationId(1);
    let mut input = AgentRequest::Input {
        prompt: e_runtime::PromptInput::text("local"),
    };
    log.before_send(op, &mut input, vec![]).await?;
    log.observe(
        None,
        &AgentEvent::Interaction(InteractionEvent::PromptDispatched {
            request_id: "pie-prompt-1".into(),
            session_id: session.id.clone(),
            record_id: None,
        }),
        None,
    )
    .await?;
    let admission = |id: &str| {
        AgentEvent::Interaction(InteractionEvent::PromptAdmission {
            request_id: id.into(),
            session_id: session.id.clone(),
            expects_run: false,
        })
    };
    let settlement = |id: &str, session: &str, confirmed| {
        AgentEvent::Interaction(InteractionEvent::PromptSettlement {
            request_id: id.into(),
            session_id: session.into(),
            confirmed,
        })
    };
    let confirmed = settlement("pie-prompt-1", "current", true);
    for (operation, event) in [
        (None, admission("foreign")),
        (None, confirmed.clone()),
        (None, admission("pie-prompt-1")),
        (None, settlement("pie-prompt-1", "current", false)),
        (None, settlement("foreign", "current", true)),
        (None, settlement("pie-prompt-1", "retired", true)),
        (Some(OperationId(2)), confirmed.clone()),
    ] {
        assert!(!log.pi_handled_input(Some(op), operation, &event).await?);
        log.observe(operation, &event, None).await?;
    }
    let outstanding = lease.unsettled(None).await?;
    assert_eq!(outstanding.len(), 1);
    assert_eq!(outstanding[0].state, DeliveryState::Uncertain);
    assert!(log.pi_handled_input(Some(op), None, &confirmed).await?);
    assert!(!log.pi_handled_input(Some(op), None, &confirmed).await?);
    let delivery = lease
        .delivery(outstanding[0].operation.clone())
        .await?
        .unwrap();
    assert_eq!(delivery.state, DeliveryState::Rejected);
    assert!(!lease.is_recoverable().await?);
    Ok(())
}
