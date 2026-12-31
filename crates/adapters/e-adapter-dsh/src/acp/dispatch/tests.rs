use super::*;
use e_runtime::{AgentRequest, CommandEnvelope, RuntimeCommand};
use std::{future::Future, io, pin::Pin, task::Poll};
use tokio::{io::AsyncWrite, sync::oneshot, time::timeout};

// Let the peer observe the grant bytes while the driver's local flush is held.
struct PeerWriter {
    wire: tokio::sync::mpsc::UnboundedSender<Value>,
    release: oneshot::Receiver<()>,
    grant: bool,
}

impl AsyncWrite for PeerWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let frame: Value = serde_json::from_slice(buf).unwrap();
        self.grant = frame["result"]["outcome"]["outcome"] == "selected";
        self.wire.send(frame).unwrap();
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> Poll<io::Result<()>> {
        if self.grant {
            std::task::ready!(Pin::new(&mut self.release).poll(cx)).unwrap();
            self.grant = false;
        }
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut std::task::Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn duplicate_approval_before_grant_flush_is_denied_on_wire() {
    timeout(Duration::from_secs(2), async {
        let binding = Binding { instance: 1, epoch: 1 };
        let session: Arc<str> = "fixture".into();
        let (wire, mut frames) = tokio::sync::mpsc::unbounded_channel();
        let (inbox, mut peer) = tokio::sync::mpsc::channel(4);
        let (release, blocked) = oneshot::channel();
        let mut worker = e_runtime::spawn_dispatch_runtime(binding, |endpoint| {
            let state = State {
                session: session.clone(), head: None, witness: Witness::default(),
                next_id: 1, catalog: None, setter: None,
                instructions: vec![], instructed: false, foreground: None,
                reverse: Reverse::default(),
            };
            sdk::Driver::new(BACKEND, endpoint, features().unwrap(), state).run(
                PeerWriter { wire, release: blocked, grant: false },
                |incoming| async move {
                    while let Some(frame) = peer.recv().await {
                        incoming.send(frame).await.unwrap();
                    }
                    Ok(())
                },
                Box::pin(async { Ok(()) }),
                |_| CONFIG_LIMIT,
            )
        });
        let tx = worker.command_sender();
        tx.try_send(CommandEnvelope {
            operation: OperationId(1),
            command: RuntimeCommand::Agent(AgentRequest::Input { prompt: e_runtime::PromptInput::text("run") }),
        }).unwrap();
        assert_eq!(frames.recv().await.unwrap()["method"], "session/prompt");
        let notice = Incoming::Notification(vec![Selector::Session], Message::Update(json!({
            "sessionUpdate":"tool_call", "toolCallId":"tool", "title":"Shell", "kind":"execute",
            "rawInput":{"command":"pwd"}, "status":"pending"
        })));
        let callback = || Incoming::Reverse(vec![Selector::Reverse], Message::Reverse(json!("ask"),
            "session/request_permission".into(), json!({"sessionId": &*session,
                "toolCall":{"toolCallId":"tool"}, "options":[{"kind":"allow_once","optionId":"once"}]})));
        inbox.send(notice).await.unwrap();
        inbox.send(callback()).await.unwrap();
        let (owner, key) = loop {
            let batch = batch(&mut worker).await;
            if let Some(review) = batch.facts.into_iter().find_map(|p| match p.fact.as_evidence() {
                Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval { review: Some(r), .. }))) =>
                    Some((p.key.unwrap(), r.key.clone())),
                _ => None,
            }) {
                break review;
            }
        };
        let decision = DecisionKey { owner, kind: DecisionKind::Tool, request: key.request_id.clone() };
        let operation = OperationId(2);
        let (_, witness) = e_runtime::operation::Revoker::issue(binding, operation, Scope::Decision(decision));
        tx.try_submit(CommandEnvelope {
            operation,
            command: RuntimeCommand::Agent(AgentRequest::DecideApproval { key: key.clone(), decision: ApprovalDecision::Approve }),
        }, Target::Run(owner.run.unwrap()), Some(witness), None).unwrap();
        assert_eq!(frames.recv().await.unwrap(), permission(json!("ask"), Some("once")));

        inbox.send(callback()).await.unwrap();
        loop {
            let batch = batch(&mut worker).await;
            assert!(!batch.facts.iter().any(|p| matches!(p.fact, Fact::ReplyWritten)));
            if batch.facts.iter().any(|p| matches!(p.fact.as_evidence(),
                Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key: closed }))) if *closed == key)) {
                break;
            }
        }
        release.send(()).unwrap();
        let flushed = batch(&mut worker).await;
        assert!(flushed.facts.iter().any(|p| p.key.is_some_and(|k| k.operation == operation) && matches!(p.fact, Fact::ReplyWritten)));
        let denied = timeout(Duration::from_millis(500), frames.recv()).await.expect("peer received no denial for the repeated callback");
        assert_eq!(denied.unwrap(), permission(json!("ask"), None));
        inbox.send(Incoming::Response(Rpc(session, 1), Message::Reply(Ok(json!({"stopReason":"end_turn"}))))).await.unwrap();
        inbox.send(Incoming::Notification(vec![Selector::Session], Message::Update(json!({
            "sessionUpdate":"tool_call_update", "toolCallId":"tool", "status":"completed"
        })))).await.unwrap();
        let mut closed = false;
        'settled: loop {
            for p in batch(&mut worker).await.facts {
                closed |= matches!(p.fact.as_evidence(), Some(RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))) if matches!(record.fact, TimelineFact::ToolResult { state: ActivityState::Success, .. }));
                if p.key == Some(owner) && matches!(p.fact.as_evidence(),
                    Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement { confirmed: true, .. })))) {
                    assert!(closed, "the prompt reply alone must not retire an open tool");
                    break 'settled;
                }
            }
        }
        worker.shutdown().await.unwrap();
        assert!(frames.recv().await.is_none(), "unexpected second reply");
    }).await.expect("controlled DSH approval exchange stalled");
}

async fn batch(worker: &mut RuntimeHandle) -> e_runtime::operation::Batch {
    match worker.recv().await.expect("DSH endpoint closed").kind {
        RuntimeEventKind::Operations(batch) => batch,
        other => panic!("unexpected event: {other:?}"),
    }
}
