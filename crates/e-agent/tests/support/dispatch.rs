use e_runtime::{
    operation::{Attempt, DecisionKey, DecisionKind, Fact, Refusal, Revoker, Scope, Target},
    *,
};
use std::collections::VecDeque;

/// Direct peer assertions inspect events in wire order, including separate dispositions.
pub struct Probe {
    worker: RuntimeHandle,
    pending: VecDeque<Result<RuntimeEvent, (OperationId, operation::HoldReason)>>,
    sequence: u64,
    run: Option<Attempt>,
}

impl Probe {
    pub fn new(worker: RuntimeHandle) -> Self {
        Self {
            worker,
            pending: VecDeque::new(),
            sequence: 0,
            run: None,
        }
    }

    pub fn submit(&self, operation: OperationId, command: RuntimeCommand) {
        let (target, authorization) = match &command {
            RuntimeCommand::Agent(
                AgentRequest::Interrupt | AgentRequest::DecideApproval { .. },
            ) => {
                let owner = self.run.expect("owned run");
                let authorization = match &command {
                    RuntimeCommand::Agent(AgentRequest::DecideApproval { key, .. }) => {
                        let decision = DecisionKey {
                            owner,
                            kind: DecisionKind::Tool,
                            request: key.request_id.clone(),
                        };
                        Some(Revoker::issue(owner.binding, operation, Scope::Decision(decision)).1)
                    }
                    _ => None,
                };
                (Target::Run(owner.run.unwrap()), authorization)
            }
            _ => (Target::BindingOnly, None),
        };
        self.worker
            .command_sender()
            .try_submit(
                CommandEnvelope { operation, command },
                target,
                authorization,
                None,
            )
            .unwrap();
    }

    pub async fn expect_hold(&mut self, op: u64, reason: operation::HoldReason) {
        let result = tokio::time::timeout(std::time::Duration::from_secs(8), self.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.unwrap_err(), (OperationId(op), reason));
    }

    pub async fn recv(&mut self) -> Option<RuntimeEvent> {
        self.next()
            .await
            .map(|result| result.expect("unexpected operation hold"))
    }

    async fn next(&mut self) -> Option<Result<RuntimeEvent, (OperationId, operation::HoldReason)>> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Some(event);
            }
            let event = self.worker.recv().await?;
            let RuntimeEventKind::Operations(batch) = event.kind else {
                return Some(Ok(event));
            };
            for item in batch
                .checked(self.worker.binding(), &mut self.sequence)
                .unwrap()
            {
                let kind = match item.fact {
                    Fact::Reserved => {
                        self.run = item.key;
                        continue;
                    }
                    Fact::Evidence(kind) => *kind,
                    Fact::Refused(Refusal::Failed(error) | Refusal::Uncertain(error)) => {
                        RuntimeEventKind::Error(error)
                    }
                    Fact::Refused(Refusal::Unavailable { reason, .. }) => {
                        self.pending
                            .push_back(Err((item.key.unwrap().operation, reason)));
                        continue;
                    }
                    Fact::Refused(reason) => panic!("unexpected refusal: {reason:?}"),
                    _ => continue,
                };
                self.pending.push_back(Ok(RuntimeEvent {
                    binding: event.binding,
                    operation: item.key.map(|key| key.operation),
                    kind,
                }));
            }
        }
    }
}

impl std::ops::Deref for Probe {
    type Target = RuntimeHandle;
    fn deref(&self) -> &Self::Target {
        &self.worker
    }
}
impl std::ops::DerefMut for Probe {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.worker
    }
}
