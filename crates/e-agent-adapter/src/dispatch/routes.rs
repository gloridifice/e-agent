use super::*;
use e_agent_kernel::{gate::Phase, turn::Settlement};

/// The codec must classify a response before supplying notification selectors.
pub enum Incoming<P: Protocol> {
    Response(P::Rpc, P::Message),
    Notification(Vec<P::Selector>, P::Message),
    Reverse(Vec<P::Selector>, P::Message),
    /// Best-effort transcript text, never native admission or settlement evidence.
    DisplayNotice {
        namespace: String,
        kind: Option<String>,
        summary: String,
    },
}
#[derive(Clone, Copy, Debug)]
pub enum Cause {
    Native,
    Response(Step),
    Transfer(Attempt),
    Timeout(Attempt),
    Cleanup(Attempt, bool),
    Lost(Attempt),
}
pub struct View<'a, P: Protocol> {
    entries: &'a HashMap<OperationId, ledger::Entry<P>>,
    pub cause: Cause,
    gate: &'a OperationGate,
    slots: &'a HashMap<OperationId, Slot>,
}
impl<P: Protocol> View<'_, P> {
    pub fn restoration(&self, key: Attempt) -> Option<&Restoration<P::Baseline>> {
        self.gate.owner(key)?;
        self.entries.get(&key.operation)?.restoration.as_ref()
    }
    pub fn committed(&self, key: Attempt) -> bool {
        self.gate
            .owner(key)
            .is_some_and(|o| self.gate.possible_effect(o) == Ok(true))
    }
    /// Unlike `committed`, this cannot inherit an earlier step's possible effect.
    pub fn step_committed(&self, step: Step) -> bool {
        step.number != 0
            && self.gate.owner(step.key).is_some_and(|owner| {
                self.gate.current_step(owner) == Ok(step)
                    && matches!(self.gate.phase(owner), Ok(Phase::Committed | Phase::Proven))
            })
    }
    pub fn maintenance(&self, key: Attempt) -> bool {
        self.gate.owner(key).is_some()
            && self.entries[&key.operation].mode == ledger::Mode::Maintenance
    }
    pub fn binding(&self) -> e_runtime::Binding {
        self.gate.binding()
    }
    pub fn stopping(&self) -> bool {
        self.gate.stopping()
    }
    pub fn foreground(&self) -> Option<Attempt> {
        self.gate.foreground()
    }
    pub fn step(&self, key: Attempt) -> Option<Step> {
        self.gate.current_step(self.gate.owner(key)?).ok()
    }
    pub fn active(&self, slot: Slot) -> impl Iterator<Item = Attempt> + '_ {
        self.slots
            .iter()
            .filter_map(move |(id, s)| (*s == slot).then(|| self.gate.lookup(*id)).flatten())
    }
    pub(super) fn new<'a>(
        cause: Cause,
        gate: &'a OperationGate,
        slots: &'a HashMap<OperationId, Slot>,
        entries: &'a HashMap<OperationId, ledger::Entry<P>>,
    ) -> View<'a, P> {
        View {
            cause,
            gate,
            slots,
            entries,
        }
    }
}
/// Proposals are checked against the installed domain before application.
pub enum Effect {
    Project(Attempt, Fact),
    Binding(Box<RuntimeEventKind>),
    /// A binding-private token for one idle, read-only Ping-domain exchange.
    Maintain(u64),
    /// A protocol-owned negative response, never an authorization.
    RefuseReverse {
        token: u64,
        deadline: Instant,
    },
    /// Open this reverse call's decision and request its answer from a binding-local authority.
    LocalToolDecision {
        decision: DecisionKey,
        deadline: Instant,
    },
    Admit(Attempt),
    /// Qualified native evidence changes only the foreground observation budget.
    ForegroundDeadline(Step, Option<Instant>),
    /// Advisory retry metadata. Never an operation or execution deadline.
    RetryDeadline(Step, Option<Instant>),
    /// Replaces Prove + Terminal for a definitive refusal of this exact step.
    RejectedBeforeAdmission(Step, RuntimeError),
    Ready(Attempt, Condition, bool),
    Open(DecisionKey),
    Close(DecisionKey),
    /// A native one-time approval for work whose lifetime is independent of the turn.
    OpenBackgroundApproval(DecisionKey, e_runtime::agent::InteractionEvent),
    CloseBackgroundApproval(DecisionKey),
    Prove(Step),
    Candidate(Attempt, Settlement, Vec<Step>),
    RequireVerifiedTeardown(Attempt),
    Terminal(Attempt, Fact),
    Restored(Attempt),
    Hold(Attempt),
}
pub type Effects = Vec<Effect>;
pub type Reducer<P> = for<'a> fn(
    <P as Protocol>::Domain<'a>,
    &View<'_, P>,
    Option<&<P as Protocol>::Message>,
) -> Result<Effects>;
pub type Observer<P> =
    fn(&<P as Protocol>::State, &View<'_, P>, &<P as Protocol>::Message) -> Result<Effects>;
type QualifyRun<P> = fn(&<P as Protocol>::State, &<P as Protocol>::Message) -> bool;
type Maintenance<P> = for<'a> fn(<P as Protocol>::Domain<'a>, Attempt, u64) -> Result<Frame<P>>;
type LocalToolDecision<P> =
    for<'a> fn(<P as Protocol>::Domain<'a>, Attempt, &DecisionKey) -> Result<Vec<u8>>;
/// Only identity checks and exact redaction are allowed, never a second input.
pub enum SteerTimeout<P: Protocol> {
    Check(Frame<P>),
    Quarantine(Frame<P>),
}

pub struct SteerReconciliation<P: Protocol> {
    pub timeout: for<'a> fn(P::Domain<'a>, Step) -> Result<SteerTimeout<P>>,
    pub after_skip: fn(&P::State, &View<'_, P>) -> Result<Effects>,
}

pub struct Hooks<P: Protocol> {
    pub(super) reconciliation: Option<SteerReconciliation<P>>,
    pub(super) snapshot: bool,
    pub(super) command_snapshot: Option<fn(&Command) -> bool>,
    pub(super) native_run: Option<QualifyRun<P>>,
    pub(super) maintenance: Option<Maintenance<P>>,
    pub(super) local_tool_decision: Option<LocalToolDecision<P>>,
    owners: Vec<(P::Selector, Reducer<P>)>,
    observers: Vec<Observer<P>>,
    pub(super) response: Option<Reducer<P>>,
    pub(super) transfer: Option<Reducer<P>>,
    pub(super) timeout: Option<Reducer<P>>,
    pub(super) cleanup: Option<Reducer<P>>,
    pub(super) lost: Option<Reducer<P>>,
    invalid: bool,
}
impl<P: Protocol> Hooks<P> {
    /// Match only an independent, session-qualified start notification.
    pub fn native_run(&mut self, qualify: QualifyRun<P>) {
        self.invalid |= self.native_run.replace(qualify).is_some();
    }
    pub fn reconcile_steer(&mut self, hooks: SteerReconciliation<P>) {
        self.invalid |= self.reconciliation.replace(hooks).is_some();
    }
    pub fn maintenance(&mut self, build: Maintenance<P>) {
        self.invalid |= self.maintenance.replace(build).is_some();
    }
    /// Encode an exact, live tool decision only when this binding owns the authority.
    /// `Protocol::permitted` must recheck that authority at writer commitment.
    pub fn local_tool_decision(&mut self, build: LocalToolDecision<P>) {
        self.invalid |= self.local_tool_decision.replace(build).is_some();
    }
    pub fn handle(&mut self, selector: P::Selector, owner: Reducer<P>) {
        self.owners.push((selector, owner))
    }
    pub fn observe(&mut self, observer: Observer<P>) {
        self.observers.push(observer)
    }
    pub fn response(&mut self, f: Reducer<P>) {
        self.invalid |= self.response.replace(f).is_some()
    }
    pub fn transferable(&mut self, settle: Reducer<P>) {
        self.invalid |= self.transfer.replace(settle).is_some()
    }
    pub fn on_timeout(&mut self, f: Reducer<P>) {
        self.invalid |= self.timeout.replace(f).is_some()
    }
    pub fn on_cleanup(&mut self, f: Reducer<P>) {
        self.invalid |= self.cleanup.replace(f).is_some()
    }
    pub fn on_lost(&mut self, f: Reducer<P>) {
        self.invalid |= self.lost.replace(f).is_some()
    }
}
pub(super) struct Routes<P: Protocol> {
    owners: HashMap<P::Selector, (Slot, Reducer<P>)>,
    pub observers: Vec<(Slot, Observer<P>)>,
    pub hooks: HashMap<Slot, Hooks<P>>,
}
impl<P: Protocol> Routes<P> {
    pub fn new() -> Self {
        Self {
            owners: HashMap::new(),
            observers: vec![],
            hooks: HashMap::new(),
        }
    }
    pub fn install(&mut self, slot: Slot, register: fn(&mut Hooks<P>)) -> Result<()> {
        let mut h = Hooks {
            snapshot: false,
            command_snapshot: None,
            native_run: None,
            maintenance: None,
            reconciliation: None,
            local_tool_decision: None,
            owners: vec![],
            observers: vec![],
            response: None,
            transfer: None,
            timeout: None,
            cleanup: None,
            lost: None,
            invalid: false,
        };
        register(&mut h);
        if h.invalid
            || h.snapshot && !matches!(slot, Slot::Ping | Slot::ModelGet)
            || h.command_snapshot.is_some() && slot != Slot::Command
            || h.transfer.is_some() && (h.timeout.is_none() || h.cleanup.is_none())
            || h.native_run.is_some() && (slot != Slot::Prompt || h.transfer.is_none())
            || h.maintenance.is_some() && (slot != Slot::Ping || h.response.is_none())
            || h.reconciliation.is_some()
                && (slot != Slot::Steer || h.transfer.is_none() || h.response.is_none())
            || h.local_tool_decision.is_some() && slot != Slot::ToolDecision
        {
            return Err(invalid());
        }
        for (key, f) in h.owners.drain(..) {
            if self.owners.insert(key, (slot, f)).is_some() {
                return Err(invalid());
            }
        }
        self.observers
            .extend(h.observers.drain(..).map(|f| (slot, f)));
        self.hooks.insert(slot, h);
        Ok(())
    }
    pub fn resolve(&self, selectors: &[P::Selector]) -> Result<(Slot, Reducer<P>)> {
        let mut matches = selectors.iter().filter_map(|s| self.owners.get(s));
        let first = matches.next().copied().ok_or_else(uncertain)?;
        if matches.next().is_some() {
            return Err(uncertain());
        }
        Ok(first)
    }
}
