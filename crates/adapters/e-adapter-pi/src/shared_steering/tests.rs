use super::*;
use e_runtime::PromptInput;

fn active() -> Steering {
    let mut binding = Steering::default();
    for frame in [
        json!({"type":"response", "command":"get_commands", "success":true, "data":{"commands":[{"name":COMMAND,"source":"extension"}]}}),
        json!({"type":"agent_start"}),
    ] {
        binding.record(&RpcRecord::from_value(frame).unwrap());
    }
    binding
}

#[tokio::test]
async fn stop_revokes_a_blocked_write_without_affecting_a_second_binding() {
    let (blocked, mut blocked_rx) = mpsc::channel(1);
    let (ready, mut ready_rx) = mpsc::channel(1);
    blocked.try_send(RpcCommand::GetState { id: None }).unwrap();
    let mut a = active();
    let mut b = active();
    let op = OperationId(5);
    assert!(a.start(op, PromptInput::text("old"), &blocked).is_none());
    assert!(b.start(op, PromptInput::text("other"), &ready).is_none());
    tokio::select! {
        biased;
        _ = a.advance() => panic!("published to a full writer"),
        result = b.advance() => assert!(result.unwrap().is_none()),
    }
    assert!(
        matches!(ready_rx.try_recv(), Ok(RpcCommand::Prompt { message, .. }) if message.contains("other"))
    );
    assert!(
        matches!(a.interrupt(&blocked), Some((Some(id), RuntimeEventKind::SteerDeferred)) if id == op)
    );
    assert!(matches!(
        blocked_rx.try_recv(),
        Ok(RpcCommand::GetState { .. })
    ));
    a.record(&RpcRecord::from_value(json!({"type":"agent_end"})).unwrap());
    a.record(&RpcRecord::from_value(json!({"type":"agent_start"})).unwrap());
    assert!(a
        .start(OperationId(6), PromptInput::text("next"), &blocked)
        .is_none());
    assert!(a.advance().await.unwrap().is_none());
    assert!(
        matches!(blocked_rx.try_recv(), Ok(RpcCommand::Prompt { message, .. }) if message.contains("next"))
    );
}
