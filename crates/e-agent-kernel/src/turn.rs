use e_runtime::{
    agent::{AgentStatus, InteractionEvent, SessionEvent, TimelineEvent, TimelineFact},
    AgentEvent, BackendId, Binding, OperationId, RuntimeEvent, RuntimeEventKind,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Open,
    Local,
    Admitted,
    RunFinished,
    Settled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fence {
    Receipt,
    RunFinished,
    RunFinishedAndIdle,
}

#[derive(Clone, Copy)]
pub enum Evidence {
    Admission,
    LocalInput,
    RunStarted,
    RunFinished,
    Idle,
    Receipt { confirmed: bool },
    CancelledBeforeAdmission,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settlement {
    Pending,
    Held,
    Run,
    LocalInput,
    CancelledBeforeAdmission,
}

/// Drive only with evidence qualified for this input by the caller.
pub struct Turn {
    state: State,
    fence: Fence,
}

impl Turn {
    pub fn new(fence: Fence) -> Self {
        Self {
            state: State::Open,
            fence,
        }
    }

    pub fn parent(backend: BackendId) -> Self {
        Self::new(if backend == BackendId::Pi {
            Fence::RunFinished
        } else {
            Fence::Receipt
        })
    }

    pub fn observe(&mut self, evidence: Evidence) -> Settlement {
        use Evidence as E;
        use Settlement as S;
        if self.state == State::Settled {
            return S::Pending;
        }
        let settled = match (self.state, evidence, self.fence) {
            (State::Open, E::Admission, _) => {
                self.state = State::Admitted;
                return S::Pending;
            }
            (State::Open, E::LocalInput, _) => {
                self.state = State::Local;
                return S::Pending;
            }
            (State::RunFinished, E::RunStarted, _) => {
                self.state = State::Admitted;
                return S::Pending;
            }
            (State::Admitted, E::RunFinished, Fence::RunFinishedAndIdle) => {
                self.state = State::RunFinished;
                return S::Pending;
            }
            (State::Admitted, E::RunFinished, Fence::RunFinished)
            | (State::RunFinished, E::Idle, Fence::RunFinishedAndIdle)
            | (State::Admitted, E::Receipt { confirmed: true }, Fence::Receipt) => S::Run,
            (State::Local, E::Receipt { confirmed: true }, _) => S::LocalInput,
            (State::Open, E::CancelledBeforeAdmission, Fence::Receipt) => {
                S::CancelledBeforeAdmission
            }
            (_, E::Receipt { confirmed: false }, _)
            | (State::Open, E::Receipt { confirmed: true }, _) => return S::Held,
            _ => return S::Pending,
        };
        self.state = State::Settled;
        settled
    }
}

/// Correlates owned runtime envelopes for a child or side question with one dispatched input.
/// Pi's untagged events are eligible only within its dedicated, single-input worker.
pub struct DetachedTurn {
    binding: Binding,
    operation: OperationId,
    turn: Turn,
    pi: bool,
    dispatch: Option<(String, String)>,
    admitted: bool,
    cancelled: bool,
}

impl DetachedTurn {
    pub fn new(binding: Binding, operation: OperationId, backend: BackendId) -> Self {
        let pi = backend == BackendId::Pi;
        Self {
            binding,
            operation,
            turn: Turn::new(if pi {
                Fence::RunFinishedAndIdle
            } else {
                Fence::Receipt
            }),
            pi,
            dispatch: None,
            admitted: false,
            cancelled: false,
        }
    }

    pub fn dispatched(&self) -> bool {
        self.dispatch.is_some()
    }

    pub fn observe(&mut self, event: &RuntimeEvent, allow_untagged_dispatch: bool) -> Settlement {
        if self.binding != event.binding
            || (event.operation != Some(self.operation) && !(self.pi && event.operation.is_none()))
        {
            return Settlement::Pending;
        }
        let matches = |request: &str, session: &str| {
            self.dispatch
                .as_ref()
                .is_some_and(|(id, native)| id == request && native == session)
        };
        use InteractionEvent as I;
        use TimelineFact as F;
        let evidence = match &event.kind {
            RuntimeEventKind::Agent(AgentEvent::Interaction(interaction)) => match interaction {
                I::PromptDispatched {
                    request_id,
                    session_id,
                    ..
                } if self.dispatch.is_none()
                    && (event.operation.is_some() || allow_untagged_dispatch) =>
                {
                    self.dispatch = Some((request_id.clone(), session_id.clone()));
                    return Settlement::Pending;
                }
                I::PromptAdmission {
                    request_id,
                    session_id,
                    expects_run,
                } if matches(request_id, session_id) => {
                    self.admitted |= *expects_run;
                    if *expects_run {
                        Evidence::Admission
                    } else {
                        Evidence::LocalInput
                    }
                }
                I::PromptSettlement {
                    request_id,
                    session_id,
                    confirmed,
                } if matches(request_id, session_id) => {
                    if *confirmed && self.cancelled && !self.admitted {
                        Evidence::CancelledBeforeAdmission
                    } else {
                        Evidence::Receipt {
                            confirmed: *confirmed,
                        }
                    }
                }
                _ => return Settlement::Pending,
            },
            RuntimeEventKind::PromptCancelled {
                request_id,
                session_id,
            } if matches(request_id, session_id) => {
                self.cancelled = true;
                return Settlement::Pending;
            }
            RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
                if self.dispatched() =>
            {
                match &record.fact {
                    F::RunStarted if self.pi => {
                        // Pi does not attach an operation to native run events. The worker is dedicated
                        // to this sole dispatch; only the run finish plus idle fence releases it.
                        self.turn.observe(Evidence::Admission);
                        Evidence::RunStarted
                    }
                    F::RunFinished if self.pi => Evidence::RunFinished,
                    _ => return Settlement::Pending,
                }
            }
            RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Status(
                AgentStatus::Idle,
            ))) if self.pi => Evidence::Idle,
            _ => return Settlement::Pending,
        };
        self.turn.observe(evidence)
    }
}
