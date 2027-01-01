use super::*;
use e_runtime::operation::Attempt;

type Earlier = Vec<(ReturnClaim, CallbackTiming)>;
type State = Box<dyn DeliveryState>;
trait DeliveryState: Send + Sync + 'static {
    fn dispatch(&self, _: OperationId) -> State {
        unreachable!("callback already offered")
    }
    fn steer(&self, _: Attempt) -> State {
        unreachable!("callback already offered")
    }
    fn attempt(&self) -> Option<Attempt> {
        None
    }
    fn parent(&self) -> Option<Attempt> {
        None
    }
    fn run(&self) -> Option<&Run> {
        None
    }
    fn run_mut(&mut self) -> Option<&mut Run> {
        None
    }
    fn earlier(self: Box<Self>) -> Earlier {
        Vec::new()
    }
}
struct Reserved;
struct Offered(Attempt);
struct Retired;
struct Run {
    operation: OperationId,
    completed: bool,
}
struct Entered {
    parent: Attempt,
    run: Run,
    earlier: Earlier,
}

impl DeliveryState for Reserved {
    fn dispatch(&self, operation: OperationId) -> State {
        Box::new(Run {
            operation,
            completed: false,
        })
    }
    fn steer(&self, key: Attempt) -> State {
        Box::new(Offered(key))
    }
}
impl DeliveryState for Offered {
    fn attempt(&self) -> Option<Attempt> {
        Some(self.0)
    }
}
impl DeliveryState for Retired {}
impl DeliveryState for Run {
    fn run(&self) -> Option<&Run> {
        Some(self)
    }
    fn run_mut(&mut self) -> Option<&mut Run> {
        Some(self)
    }
}
impl DeliveryState for Entered {
    fn parent(&self) -> Option<Attempt> {
        Some(self.parent)
    }
    fn run(&self) -> Option<&Run> {
        Some(&self.run)
    }
    fn run_mut(&mut self) -> Option<&mut Run> {
        Some(&mut self.run)
    }
    fn earlier(self: Box<Self>) -> Earlier {
        self.earlier
    }
}

impl NativeDelivery {
    pub(crate) fn steer_dispatched(&mut self, key: Attempt) {
        self.state = self.state.steer(key);
        self.timing.offered(true);
    }
    pub(crate) fn attempt(&self) -> Option<Attempt> {
        self.state.attempt()
    }
    pub(crate) fn retire_attempt(&mut self) {
        if self.attempt().is_some() {
            self.state = Box::new(Retired);
        }
    }
    pub(crate) fn steered(&self) -> bool {
        self.state.parent().is_some()
    }
    pub(crate) fn steer_into<'a>(
        pending: &mut Option<Self>,
        parent: Attempt,
        active: &'a mut Option<Self>,
    ) -> anyhow::Result<CallbackEntry<'a>> {
        anyhow::ensure!(
            pending
                .as_ref()
                .and_then(Self::attempt)
                .is_some_and(|key| key.binding == parent.binding
                    && key.run.is_some()
                    && key.run == parent.run)
                && active
                    .as_ref()
                    .is_none_or(|previous| previous.state.parent() == Some(parent)),
            "Callback parent changed before steering entry"
        );
        let mut delivery = pending.take().expect("qualified callback");
        let mut earlier = Vec::new();
        if let Some(previous) = active.take() {
            earlier = previous.state.earlier();
            earlier.push((previous.batch.claim, previous.timing));
        }
        delivery.state = Box::new(Entered {
            parent,
            run: Run {
                operation: parent.operation,
                completed: false,
            },
            earlier,
        });
        Ok(active.insert(delivery).batch.enter())
    }
    pub fn dispatched(&mut self, operation: OperationId) {
        self.state = self.state.dispatch(operation);
        self.timing.offered(true);
    }
    pub fn owns(&self, operation: Option<OperationId>) -> bool {
        operation.is_some_and(|op| {
            self.state.run().is_some_and(|run| run.operation == op)
                || self.attempt().is_some_and(|key| key.operation == op)
        })
    }
}

pub struct NativeDelivery {
    batch: CallbackBatch,
    state: State,
    timing: CallbackTiming,
}

impl NativeDelivery {
    pub(crate) async fn begin(
        lease: &Conversation,
        destination: ReturnDestination,
        rows: &[ChildTaskStatus],
        managed: bool,
        backend: BackendId,
        mode: ReturnMode,
        children: Option<ChildBudget>,
    ) -> anyhow::Result<Option<(Self, PromptInput)>> {
        let target = if backend == BackendId::Pi {
            CallbackTarget::Pi
        } else {
            CallbackTarget::Native { managed }
        };
        let Some((batch, prompt)) =
            CallbackBatch::reserve(lease, destination, rows, target, mode, children).await?
        else {
            return Ok(None);
        };
        Ok(Some((
            Self {
                batch,
                state: Box::new(Reserved),
                timing: CallbackTiming::new(),
            },
            PromptInput::text(prompt),
        )))
    }

    pub(crate) fn command_callback(&self) -> Option<&TaskId> {
        self.batch.command_callback()
    }

    pub(crate) fn watch(&self) -> bool {
        self.batch.watch
    }

    pub(crate) fn active_callback(&self) -> Option<&TaskId> {
        self.batch.entered_scope()
    }

    pub(crate) fn release(self, evidence: ReturnEvidence) -> anyhow::Result<CallbackReceipt> {
        anyhow::ensure!(!self.batch.entered, "Cannot release an entered callback");
        Ok(self.batch.release(evidence))
    }

    pub(crate) fn enter(
        &mut self,
        operation: Option<OperationId>,
        event: &AgentEvent,
    ) -> CallbackEntry<'_> {
        if self.owns(operation)
            && matches!(
                event,
                AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                    expects_run: true,
                    ..
                })
            )
        {
            self.batch.enter()
        } else {
            CallbackEntry::default()
        }
    }

    pub fn observe(
        &mut self,
        backend: BackendId,
        operation: Option<OperationId>,
        event: &AgentEvent,
        transcript_settled: bool,
    ) -> Option<bool> {
        let run = self
            .state
            .run_mut()
            .filter(|run| Some(run.operation) == operation)?;
        match event {
            AgentEvent::Timeline(TimelineEvent::Append(record)) => {
                if let TimelineFact::TurnEnd {
                    reason,
                    error_message,
                    error_code,
                } = &record.fact
                {
                    run.completed = error_message.is_none()
                        && error_code.is_none()
                        && matches!(
                            (backend, reason.as_deref()),
                            (BackendId::Pi, Some("stop"))
                                | (BackendId::Codex, Some("completed"))
                                | (
                                    BackendId::Antigravity
                                        | BackendId::Omp
                                        | BackendId::Dsh
                                        | BackendId::Claude
                                        | BackendId::Cursor,
                                    Some("end_turn")
                                )
                        );
                }
            }
            AgentEvent::Interaction(InteractionEvent::PromptSettlement { confirmed, .. }) => {
                return Some(*confirmed && run.completed && transcript_settled);
            }
            _ => {}
        }
        None
    }

    pub(crate) fn finish(mut self, consumed: bool) -> CallbackReceipt {
        let earlier = self
            .state
            .earlier()
            .into_iter()
            .map(|(claim, mut timing)| {
                timing.received(consumed);
                claim
            })
            .collect();
        self.timing.received(consumed);
        self.batch.finish(consumed, earlier)
    }
}
