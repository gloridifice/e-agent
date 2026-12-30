use super::*;
use e_agent_kernel::{
    gate::Phase,
    timing::{stop_observation_budget, StopClock},
};
use e_runtime::{
    BackendId, Binding, Lane, ObservationGap, RuntimeEventSender, Submission, SubmissionTicket,
};
use std::marker::PhantomData;
use tokio::sync::oneshot;

pub struct Restoration<B> {
    pub baseline: B,
    pub deadline: Instant,
}
pub struct Frame<P: Protocol> {
    pub bytes: Vec<u8>,
    pub rpc: Option<P::Rpc>,
    pub deadline: Instant,
}
pub(super) enum Write {
    Operation(Step, Vec<u8>),
    SteerCheck(Step, Vec<u8>),
    SteerQuarantine(Vec<u8>),
    Refusal { token: u64, stop: Option<Attempt> },
}
pub(super) struct Queued {
    pub write: Write,
    pub deadline: Instant,
    pub local: Option<oneshot::Sender<()>>,
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Exchange,
    Recovery,
    Local,
    Maintenance,
    Prompt(Option<Instant>),
    OneWay,
    Answer,
}
pub(super) struct Entry<P: Protocol> {
    ticket: Option<SubmissionTicket>,
    auth: Option<Authorization>,
    deadline: Option<Instant>,
    waiting_evidence: bool,
    pub(super) mode: Mode,
    step_deadline: Option<Instant>,
    pub restoration: Option<Restoration<P::Baseline>>,
    waiter: Option<oneshot::Sender<()>>,
    teardown: bool,
    live_cancel: bool,
    response_sent: bool,
    pending: Option<Fact>,
    settlement: Vec<Projection>,
    settlement_bytes: usize,
}
impl<P: Protocol> Entry<P> {
    fn new(mode: Mode, deadline: Option<Instant>) -> Self {
        Self {
            ticket: None,
            auth: None,
            deadline,
            waiting_evidence: false,
            mode,
            step_deadline: None,
            restoration: None,
            waiter: None,
            teardown: false,
            live_cancel: false,
            response_sent: false,
            pending: None,
            settlement: Vec::new(),
            settlement_bytes: 0,
        }
    }
    fn due(&self) -> Option<Instant> {
        if self.waiting_evidence {
            return None;
        }
        [
            self.deadline,
            self.step_deadline,
            self.restoration.as_ref().map(|r| r.deadline),
        ]
        .into_iter()
        .flatten()
        .min()
    }
}
struct Stop {
    key: Attempt,
    target: Attempt,
    limit: Instant,
    clock: StopClock,
    backend: BackendId,
}
pub(super) struct Ledger<P: Protocol> {
    pub gate: OperationGate,
    diagnostics: DispatchDiagnostics,
    state: P::State,
    slots: HashMap<OperationId, Slot>,
    entries: HashMap<OperationId, Entry<P>>,
    pending: HashMap<P::Rpc, Step>,
    retired: HashSet<P::Rpc>,
    seen: HashSet<OperationId>,
    next_native: u64,
    pub out: outbox::Outbox,
    stop: Option<Stop>,
    pub retiring: bool,
    pub quarantined: bool,
    pub lost: bool,
    pub writer_closed: bool,
    pub committed_foreground: Option<Attempt>,
    settled: Option<Attempt>,
    opened: Vec<DecisionKey>,
    ordinary_foreground: bool,
}
pub(super) struct Shared<P: Protocol> {
    pub ledger: Mutex<Ledger<P>>,
    pub table: Arc<Features<P>>,
    pub binding: Binding,
    pub backend: BackendId,
    pub changed: Notify,
    pub events: RuntimeEventSender,
    pub writer: Notify,
    pub evidence: Notify,
    pub ordinary: mpsc::Sender<Queued>,
    pub control: mpsc::Sender<Queued>,
    pub stop: mpsc::Sender<Queued>,
}
pub struct Context<P: Protocol>(pub(super) Arc<Shared<P>>);
impl<P: Protocol> Clone for Context<P> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
pub struct OpLease<P: Protocol, Q> {
    ctx: Context<P>,
    owner: Owner,
    record: Option<u64>,
    request: PhantomData<fn(Q)>,
}
#[must_use]
pub struct Finish(pub(super) Owner);
pub(super) struct Start<P: Protocol> {
    pub owner: Owner,
    pub plan: manifest::Plan<P>,
}

impl<P: Protocol> Ledger<P> {
    pub fn idle(&self) -> bool {
        self.entries.is_empty()
            && !self.retiring
            && !self.gate.fenced()
            && !self.lost
            && !self.writer_closed
            && !self.quarantined
            && !self.out.missing()
    }
    pub fn new(binding: Binding, state: P::State, diagnostics: DispatchDiagnostics) -> Self {
        Self {
            gate: OperationGate::new(binding),
            diagnostics,
            state,
            slots: HashMap::new(),
            entries: HashMap::new(),
            pending: HashMap::new(),
            retired: HashSet::new(),
            seen: HashSet::new(),
            next_native: u64::MAX,
            out: outbox::Outbox::default(),
            stop: None,
            retiring: false,
            quarantined: false,
            lost: false,
            writer_closed: false,
            committed_foreground: None,
            settled: None,
            opened: Vec::new(),
            ordinary_foreground: false,
        }
    }
    fn diagnose(&self, stage: &'static str, key: Option<Attempt>) {
        let key = key.or_else(|| self.gate.foreground()).or_else(|| {
            if self.entries.len() != 1 {
                return None;
            }
            self.gate.lookup(*self.entries.keys().next()?)
        });
        self.record(
            stage,
            key,
            key.and_then(|k| self.slots.get(&k.operation).copied()),
        );
    }

    fn record(&self, stage: &'static str, key: Option<Attempt>, slot: Option<Slot>) {
        let _ = self.diagnostics.set(DispatchFailure {
            at: std::time::SystemTime::now(),
            binding: self.gate.binding(),
            operation: key.map(|k| k.operation),
            run: key.and_then(|k| k.run),
            slot,
            stage,
        });
    }

    fn owner(&self, key: Attempt) -> Result<Owner> {
        self.gate.owner(key).ok_or_else(invalid)
    }
    fn check(&self, owner: Owner) -> Result<()> {
        if self.owner(owner.key)? != owner {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn claim_unavailable_stop(&self, s: &Submission) -> bool {
        self.committed_foreground.is_some_and(|key| match s.target {
            Target::Prompt(id) => self.ordinary_foreground && key.operation == id,
            Target::Run(run) => key.run == Some(run),
            Target::BindingOnly => false,
        }) && !self.seen.contains(&s.envelope.operation)
            && s.authorization
                .as_ref()
                .is_none_or(|a| a.valid_for(self.gate.binding(), s.envelope.operation))
            && s.ticket.claim()
    }
    pub fn deadline(&self) -> Option<Instant> {
        if self.quarantined {
            return None;
        }
        self.entries
            .values()
            .filter_map(Entry::due)
            .chain(self.stop_deadline())
            .min()
    }
    pub fn stop_deadline(&self) -> Option<Instant> {
        self.stop
            .as_ref()
            .map(|s| s.limit.min(s.clock.deadline().into()))
    }
    pub fn expired(&self, now: Instant) -> Vec<Owner> {
        self.entries
            .iter()
            .filter(|(_, e)| e.due().is_some_and(|d| d <= now))
            .filter_map(|(id, _)| self.gate.owner(self.gate.lookup(*id)?))
            .collect()
    }
    pub fn group_sufficient(&self) -> bool {
        !cfg!(unix)
            || !P::REQUIRE_SETTLED_GROUP
            || !self.quarantined
                && !self.gate.foreground().is_some_and(|key| {
                    self.gate
                        .owner(key)
                        .is_some_and(|o| self.gate.possible_effect(o) == Ok(true))
                })
    }
    pub fn verified_end(&self) -> bool {
        !self.quarantined && !self.out.missing() && self.entries.is_empty()
    }
    pub fn finalize(&mut self, table: &Features<P>) -> Result<()> {
        let mut keys: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, e)| e.teardown)
            .filter_map(|(id, _)| self.gate.lookup(*id))
            .collect();
        keys.sort_by_key(|key| self.slots[&key.operation] != Slot::Prompt);
        for key in keys {
            let owner = self.owner(key)?;
            self.out.cancellation = (self.slots[&key.operation] == Slot::Prompt).then_some(key);
            self.lifecycle(table, owner, Cause::Cleanup(key, true))
                .inspect_err(|_| self.diagnose("cleanup_receipt", Some(key)))?;
            self.out.cancellation = None;
        }
        if !self.verified_end() {
            self.diagnose("unsettled_operations", None);
            return Err(uncertain());
        }
        Ok(())
    }
    pub fn flush_retiring_prompt(&mut self) -> Result<()> {
        use e_runtime::agent::{AgentEvent, TimelineEvent, TimelineFact};

        let Some(key) = self
            .gate
            .foreground()
            .filter(|key| self.slots.get(&key.operation) == Some(&Slot::Prompt))
        else {
            return Ok(());
        };
        let Some(record) =
            P::retiring_prompt_message(P::domain(&mut self.state, Slot::Prompt), key)
        else {
            return Ok(());
        };
        if !matches!(record.fact, TimelineFact::AssistantMessage { .. }) {
            return Err(uncertain());
        }
        self.out.push::<P>(
            vec![Projection {
                key: Some(key),
                fact: Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Timeline(
                    TimelineEvent::Append(record),
                ))),
            }],
            // Spend the retiring prompt's reserved receipt without settling the run.
            &[key.operation],
        )
    }
    fn remove(&mut self, owner: Owner, non_write: bool) -> Result<()> {
        if !non_write
            && matches!(
                self.gate.class(owner),
                Ok(Class::Foreground | Class::Mutation | Class::Compaction)
            )
        {
            self.out.required_receipt = Some(owner.key);
        }
        self.gate.release(owner, non_write).map_err(fault)?;
        self.retire(owner)
    }
    fn retire(&mut self, owner: Owner) -> Result<()> {
        let id = owner.key.operation;
        self.slots.remove(&id);
        if let Some(ticket) = self.entries.remove(&id).ok_or_else(uncertain)?.ticket {
            ticket.retire();
        }
        self.pending.retain(|rpc, s| {
            if s.key == owner.key {
                self.retired.insert(rpc.clone());
                false
            } else {
                true
            }
        });
        if self.gate.foreground().is_none() {
            if let Some(stop) = self.stop.as_ref().and_then(|s| self.gate.owner(s.key)) {
                if !self.gate.possible_effect(stop).map_err(fault)? {
                    self.stop = None;
                    self.remove(stop, true)?;
                    self.refuse(
                        stop.key,
                        Refusal::Unavailable {
                            reason: HoldReason::NoForeground,
                            observed_revision: 0,
                        },
                    )?;
                }
            } else {
                self.stop = None;
            }
        }
        Ok(())
    }
    fn refuse(&mut self, key: Attempt, reason: Refusal) -> Result<()> {
        self.out.push::<P>(
            vec![Projection {
                key: Some(key),
                fact: Fact::Refused(reason),
            }],
            &[key.operation],
        )
    }
    fn admit(
        &mut self,
        shared: &Shared<P>,
        s: Submission,
        budget: fn(Slot) -> std::time::Duration,
    ) -> Result<Option<Start<P>>> {
        let id = s.envelope.operation;
        let lane = Lane::of(&s.envelope.command);
        let mut key = Attempt {
            binding: shared.binding,
            operation: id,
            run: match s.target {
                Target::Run(r) => Some(r),
                _ => None,
            },
        };
        let refusal_stage = if self.seen.len() >= 65536 && lane != Lane::Stop {
            Some("operation_limit")
        } else if !self.seen.insert(id) {
            Some("duplicate_operation")
        } else if !self.out.room::<P>(lane, shared.events.observation_load()) {
            Some("outbox_full")
        } else {
            None
        };
        if let Some(stage) = refusal_stage {
            self.diagnose(stage, Some(key));
            s.ticket.retire();
            self.out.gap = Some(ObservationGap::Operation);
            if stage != "duplicate_operation" {
                self.out.reserve(id, lane)?;
                self.refuse(
                    key,
                    Refusal::Unavailable {
                        reason: HoldReason::Overload,
                        observed_revision: 0,
                    },
                )?;
            }
            return Ok(None);
        }
        self.out.reserve(id, lane)?;
        let denied = Refusal::Failed(invalid());
        let refusal = |this: &mut Self, key, reason| {
            s.ticket.retire();
            this.refuse(key, reason)?;
            Ok(None)
        };
        let recovery = Refusal::Unavailable {
            reason: HoldReason::Recovery,
            observed_revision: 0,
        };
        if lane != Lane::Stop && (self.writer_closed || self.lost) {
            return refusal(self, key, recovery);
        }
        if !s.ticket.claim()
            || s.authorization
                .as_ref()
                .is_some_and(|a| !a.valid_for(shared.binding, id))
        {
            return refusal(self, key, denied);
        }
        if lane == Lane::Stop
            && s.linked
                .as_ref()
                .is_some_and(SubmissionTicket::revoke_prompt)
        {
            return refusal(
                self,
                key,
                Refusal::Unavailable {
                    reason: HoldReason::NoForeground,
                    observed_revision: 0,
                },
            );
        }
        if let Target::Prompt(prompt) = s.target {
            if self.entries.get(&prompt).is_some_and(|entry| {
                !entry
                    .ticket
                    .as_ref()
                    .is_some_and(SubmissionTicket::ordinary_prompt)
            }) {
                return refusal(self, key, denied);
            }
        }
        let mut plan = match shared.table.select(
            s.envelope.command,
            s.authorization.as_ref().map(Authorization::scope),
        ) {
            Ok(p) => p,
            Err(reason) => return refusal(self, key, reason),
        };
        if let Some(Scope::Reconcile { owner }) = s.authorization.as_ref().map(Authorization::scope)
        {
            if !matches!(plan.slot, Slot::ModelGet | Slot::ModelSet) {
                return refusal(self, key, denied);
            }
            plan.class = Class::Selection(*owner)
        }
        if self.out.blocks(key, &plan.class) {
            return refusal(self, key, recovery);
        }
        if let Err(reason) = P::validate(
            &self.state,
            plan.slot,
            s.target,
            s.authorization.as_ref().map(Authorization::scope),
        ) {
            if matches!(reason, Refusal::Uncertain(_)) {
                self.record("admission_validation", Some(key), Some(plan.slot));
                self.out.gap = Some(ObservationGap::Operation);
            }
            return refusal(self, key, reason);
        }
        if !shared
            .table
            .record_allowed(&self.state, plan.record, plan.slot)
        {
            return refusal(self, key, denied);
        }
        let owner = match self.gate.reserve(id, s.target, plan.class.clone()) {
            Ok(o) => o,
            Err(Fault::Conflict(reason)) => {
                let observed_revision = match reason {
                    HoldReason::NotReady(c) => self.gate.revision(c),
                    _ => 0,
                };
                return refusal(
                    self,
                    key,
                    Refusal::Unavailable {
                        reason,
                        observed_revision,
                    },
                );
            }
            Err(Fault::Stale) => return refusal(self, key, denied),
            Err(_) => {
                self.record("gate_reservation", Some(key), Some(plan.slot));
                return Err(uncertain());
            }
        };
        key = owner.key;
        if lane == Lane::Stop {
            let now = s.accepted.into_std();
            self.stop = Some(Stop {
                key,
                target: self.gate.foreground().ok_or_else(uncertain)?,
                backend: shared.backend,
                limit: stop_observation_budget(shared.backend, now)
                    .deadline()
                    .into(),
                clock: StopClock::start(shared.backend, now),
            });
        }
        let deadline = s.accepted + budget(plan.slot);
        self.slots.insert(id, plan.slot);
        self.entries.insert(
            id,
            Entry {
                ticket: Some(s.ticket),
                auth: s.authorization,
                ..Entry::new(Mode::Exchange, Some(deadline))
            },
        );
        if Some(key) == self.gate.foreground() {
            self.out.push::<P>(
                vec![Projection {
                    key: Some(key),
                    fact: Fact::Reserved,
                }],
                &[],
            )?;
        }
        Ok(Some(Start { owner, plan }))
    }
    fn finish(&mut self, owner: Owner, mut fact: Fact) -> Result<()> {
        if self.gate.owner(owner.key) != Some(owner) {
            return Ok(());
        }
        let key = owner.key;
        if self.entries[&key.operation].teardown
            || self.entries[&key.operation].mode == Mode::Maintenance
        {
            return Err(uncertain());
        }
        let slot = self.slots[&key.operation];
        let possible = self.gate.possible_effect(owner).map_err(fault)?;
        let refusal = matches!(fact, Fact::Refused(_));
        if matches!(fact, Fact::Refused(Refusal::Unsupported))
            || possible && matches!(fact, Fact::Refused(Refusal::Unavailable { .. }))
            || matches!(fact, Fact::ReviewRequired { .. }) && possible
        {
            return Err(uncertain());
        }
        if !refusal {
            match (slot, &fact) {
                (Slot::Steer, _)
                    if matches!(
                        fact.as_evidence(),
                        Some(
                            RuntimeEventKind::SteerConsumed(_)
                                | RuntimeEventKind::SteerDeferred
                                | RuntimeEventKind::SteerUnresolved
                        )
                    ) => {}
                (
                    Slot::Withdraw,
                    Fact::Withdrawn { target } | Fact::ReviewRequired { target, .. },
                ) if self.gate.class(owner) == Ok(&Class::Withdraw(*target)) => {}
                (Slot::Withdraw, Fact::Evidence(event)) if matches!(event.as_ref(), RuntimeEventKind::SteerWithdrawalUnconfirmed { target } if self.gate.stopping() && self.gate.class(owner)==Ok(&Class::Withdraw(*target))) =>
                    {}
                (Slot::Prompt, Fact::Detached) => {
                    self.gate.detach(owner).map_err(fault)?;
                    self.retire(owner)?;
                    return self.out.push::<P>(
                        vec![Projection {
                            key: Some(key),
                            fact,
                        }],
                        &[key.operation],
                    );
                }
                (Slot::Branch, Fact::BranchOffered(offer))
                    if offer.key() == key
                        && self.entries[&key.operation].mode == Mode::Local
                        && self.gate.phase(owner) == Ok(Phase::Proven) => {}
                (Slot::ModelSet, Fact::RouteConfirmed(_)) => {}
                (Slot::Steer | Slot::Withdraw | Slot::ModelSet, _) => return Err(uncertain()),
                (_, Fact::Evidence(_)) => {}
                _ => return Err(uncertain()),
            }
        }
        if let Fact::Withdrawn { target } = &fact {
            if !possible || self.gate.phase(owner) != Ok(Phase::Proven) {
                return Err(uncertain());
            }
            let parent = self.steer_parent(owner, *target)?;
            if self.gate.phase(parent) == Ok(Phase::Committed) {
                let step = self.gate.current_step(parent).map_err(fault)?;
                self.gate.prove(step).map_err(fault)?;
            }
            self.remove(parent, false)?;
            self.remove(owner, false)?;
            return self.out.push::<P>(
                vec![Projection {
                    key: Some(key),
                    fact,
                }],
                &[key.operation, parent.key.operation],
            );
        }
        if possible
            && refusal
            && (self.gate.phase(owner) != Ok(Phase::Proven)
                || self.entries[&key.operation].restoration.is_some())
        {
            self.diagnose("unproven_effect", Some(key));
            fact = Fact::Refused(Refusal::Uncertain(uncertain()))
        }
        if matches!(fact, Fact::Refused(Refusal::Uncertain(_))) {
            self.diagnose("uncertain_refusal", Some(key));
            self.gate.hold(owner).map_err(fault)?;
            self.entries
                .get_mut(&key.operation)
                .unwrap()
                .waiting_evidence = true;
            self.out.gap = Some(ObservationGap::Operation);
        } else if !refusal && !self.gate.ready(owner).map_err(fault)? {
            let e = self.entries.get_mut(&key.operation).unwrap();
            if e.pending.replace(fact).is_some() {
                return Err(uncertain());
            }
            self.gate.transfer(owner).map_err(fault)?;
            return Ok(());
        }
        let entry = self.entries.get_mut(&key.operation).unwrap();
        if !refusal {
            if entry.live_cancel {
                self.out.cancellation = Some(key);
            }
            self.out
                .push::<P>(std::mem::take(&mut entry.settlement), &[])?;
            self.out.cancellation = None;
        }
        let reply = !entry.response_sent;
        entry.response_sent = true;
        if !matches!(fact, Fact::Refused(Refusal::Uncertain(_))) {
            self.remove(owner, !possible && refusal)?;
            if slot == Slot::Prompt && !refusal {
                self.settled = Some(key);
            }
        }
        if reply {
            self.out.push::<P>(
                vec![Projection {
                    key: Some(key),
                    fact,
                }],
                &[key.operation],
            )?;
        }
        Ok(())
    }
    fn steer_parent(&self, owner: Owner, target: OperationId) -> Result<Owner> {
        if self.gate.class(owner) != Ok(&Class::Withdraw(target)) {
            return Err(uncertain());
        }
        let parent = self.owner(Attempt {
            operation: target,
            ..owner.key
        })?;
        if self.gate.class(parent) != Ok(&Class::Steer) {
            return Err(uncertain());
        }
        Ok(parent)
    }
    fn release_pending(&mut self) -> Result<()> {
        if let Some(key) = self.gate.foreground() {
            let owner = self.owner(key)?;
            if self.gate.ready(owner).map_err(fault)? {
                if let Some(fact) = self.entries.get_mut(&key.operation).unwrap().pending.take() {
                    self.finish(owner, fact)?;
                }
            }
        }
        Ok(())
    }
    fn yield_selection_restoration(&mut self, owner: Owner) -> Result<bool> {
        if !self
            .gate
            .yield_selection_restoration(owner)
            .map_err(fault)?
        {
            return Ok(false);
        }
        self.retire(owner)?;
        self.refuse(owner.key, Refusal::Failed(invalid()))?;
        Ok(true)
    }
    fn reject_unwritten_step(&mut self, owner: Owner) -> Result<()> {
        if self.entries[&owner.key.operation].mode == Mode::Maintenance {
            self.remove(owner, true)?;
            self.out.gap = Some(ObservationGap::Operation);
            return Ok(());
        }
        if self.yield_selection_restoration(owner)? {
            return Ok(());
        }
        // A failed later step cannot retract an earlier write (e.g. a prompt prelude).
        let slot = self.slots[&owner.key.operation];
        let refusal = if matches!(slot, Slot::Steer | Slot::Prompt)
            && !self.gate.possible_effect(owner).map_err(fault)?
        {
            let reason = if slot == Slot::Steer
                && self.gate.foreground().and_then(|k| k.run) != owner.key.run
            {
                HoldReason::NoForeground
            } else if self.gate.stopping() {
                HoldReason::Stopping
            } else {
                HoldReason::Recovery
            };
            Refusal::Unavailable {
                reason,
                observed_revision: 0,
            }
        } else {
            Refusal::Failed(invalid())
        };
        self.finish(owner, Fact::Refused(refusal))
    }
    fn commit(&mut self, step: Step, now: Instant, bytes: &[u8]) -> Result<bool> {
        let Ok(owner) = self.gate.can_commit(step) else {
            if let Some(o) = self.gate.owner(step.key).filter(|o| {
                self.gate.current_step(*o) == Ok(step) && self.gate.phase(*o) == Ok(Phase::Queued)
            }) {
                self.reject_unwritten_step(o)?;
            }
            return Ok(false);
        };
        if self.stop_deadline().is_some_and(|limit| limit <= now) {
            return Err(uncertain());
        }
        let stop = self
            .stop
            .as_mut()
            .filter(|s| s.key == step.key && step.number == 1);
        if let Some(s) = &stop {
            if self.gate.foreground() != Some(s.target) {
                return Err(uncertain());
            }
        }
        let id = step.key.operation;
        let e = self.entries.get_mut(&id).ok_or_else(uncertain)?;
        if self.lost
            || self.writer_closed
            || e.mode != Mode::Recovery
                && self
                    .out
                    .blocks(step.key, self.gate.class(owner).map_err(fault)?)
            || e.waiting_evidence
            || matches!(e.mode, Mode::Prompt(Some(limit)) if limit <= now)
            || self.slots[&id] == Slot::Withdraw && e.auth.is_none()
            || e.due().is_some_and(|d| d <= now)
            || if e.mode == Mode::Recovery {
                !e.restoration
                    .as_ref()
                    .is_some_and(|r| P::permit_recovery(&self.state, step, &r.baseline, bytes))
            } else {
                !P::permitted(&self.state, step.key, self.slots[&id], step.number)
                    || e.auth.as_mut().is_some_and(|a| !a.commit(step.key))
            }
        {
            self.reject_unwritten_step(owner)?;
            return Ok(false);
        }
        self.gate.commit(step).map_err(fault)?;
        if let Mode::Prompt(admission) = e.mode {
            e.deadline = admission;
            e.step_deadline = None;
        }
        if let Some(stop) = stop {
            stop.clock = StopClock::start(stop.backend, now.into_std())
        }
        Ok(true)
    }
    pub fn prepare(
        &mut self,
        write: Write,
        deadline: Instant,
    ) -> Result<Option<(Option<Step>, Vec<u8>)>> {
        if self.gate.fenced() || self.retiring || self.writer_closed {
            return Ok(None);
        }
        let now = Instant::now();
        match write {
            Write::SteerCheck(..) | Write::SteerQuarantine(_) if self.lost || self.quarantined => {
                Ok(None)
            }
            Write::SteerCheck(step, bytes) => Ok(self
                .gate
                .owner(step.key)
                .is_some_and(|owner| {
                    self.gate.current_step(owner) == Ok(step)
                        && self.gate.class(owner) == Ok(&Class::Steer)
                        && self.gate.foreground().and_then(|k| k.run) == step.key.run
                        && !self.gate.stopping()
                })
                .then_some((None, bytes))),
            Write::SteerQuarantine(bytes) => Ok(Some((None, bytes))),
            Write::Operation(step, bytes) => Ok(self
                .commit(step, now, &bytes)?
                .then_some((Some(step), bytes))),
            Write::Refusal { token, stop } => {
                if stop.is_none()
                    && (self.lost || deadline <= now)
                    && P::discard_refusal(&mut self.state, token)
                {
                    self.out.gap.get_or_insert(ObservationGap::Operation);
                    return Ok(None);
                }
                if self.lost
                    || stop.is_some_and(|key| {
                        self.stop
                            .as_ref()
                            .is_none_or(|s| s.key != key || now >= s.limit)
                    })
                {
                    return Ok(None);
                }
                let Some(bytes) = P::take_refusal(&mut self.state, token)? else {
                    return Ok(None);
                };
                if deadline <= now || bytes.is_empty() || bytes.len() > P::MAX_FRAME {
                    return Err(uncertain());
                }
                Ok(Some((None, bytes)))
            }
        }
    }
    pub fn flushed(&mut self, step: Step) -> Result<Option<oneshot::Sender<()>>> {
        let Some(owner) = self.gate.owner(step.key) else {
            return Ok(None);
        };
        if self.gate.current_step(owner) != Ok(step)
            || self.gate.phase(owner) != Ok(Phase::Committed)
        {
            return Ok(None);
        }
        let id = step.key.operation;
        let entry = self.entries.get_mut(&id).ok_or_else(uncertain)?;
        if matches!(entry.mode, Mode::Prompt(..)) && self.slots[&id] == Slot::Prompt {
            let updates = P::prompt_written(P::domain(&mut self.state, Slot::Prompt), step.key)?;
            if !updates.is_empty() {
                self.out.push::<P>(
                    updates
                        .into_iter()
                        .map(|event| Projection {
                            key: Some(step.key),
                            fact: Fact::evidence(RuntimeEventKind::Agent(event)),
                        })
                        .collect(),
                    &[],
                )?;
            }
            return Ok(None);
        }
        if !matches!(entry.mode, Mode::Answer | Mode::OneWay) {
            return Ok(None);
        }
        entry.step_deadline = None;
        let waiter = entry.waiter.take();
        if entry.mode == Mode::Answer {
            let Class::Answer(decision) = self.gate.class(owner).map_err(fault)? else {
                return Err(uncertain());
            };
            let updates = P::reply_written(P::domain(&mut self.state, self.slots[&id]), decision)?;
            let facts = updates
                .into_iter()
                .map(|event| Projection {
                    key: Some(decision.owner),
                    fact: Fact::evidence(RuntimeEventKind::Agent(
                        e_runtime::AgentEvent::Interaction(event),
                    )),
                })
                .collect();
            self.out.push::<P>(facts, &[])?;
            self.gate.reply_written(step).map_err(fault)?;
            self.retire(owner)?;
            self.out.push::<P>(
                vec![Projection {
                    key: Some(step.key),
                    fact: Fact::ReplyWritten,
                }],
                &[id],
            )?;
        }
        Ok(waiter)
    }
    fn apply(&mut self, groups: Vec<(Slot, Effects)>) -> Result<Vec<oneshot::Sender<()>>> {
        let mut wake = vec![];
        let mut facts = vec![];
        let mut terminals = vec![];
        // Register dependencies against the pre-frame snapshot, before a sibling
        // reducer can prove one of the required steps in this same transition.
        let mut candidate = None;
        for (slot, effects) in &groups {
            for effect in effects {
                if let Effect::Candidate(key, settlement, needs) = effect {
                    let owner = self.owner(*key)?;
                    if self.slots[&key.operation] != *slot || candidate.replace(*key).is_some() {
                        return Err(uncertain());
                    }
                    if *settlement == e_agent_kernel::turn::Settlement::CancelledBeforeAdmission
                        && self.gate.stopping()
                        && !P::REQUIRE_VERIFIED_CANCELLATION
                        && !self.retiring
                    {
                        self.entries.get_mut(&key.operation).unwrap().live_cancel = true;
                    }
                    self.gate
                        .candidate(owner, *settlement, needs)
                        .map_err(fault)?;
                }
            }
        }
        for (slot, effects) in groups {
            for effect in effects {
                use Effect::*;
                let key = match effect {
                    Binding(event) => {
                        facts.push(binding_projection(*event)?);
                        continue;
                    }
                    OpenBackgroundApproval(key, event)
                        if slot == Slot::ToolDecision
                            && key.kind == DecisionKind::BackgroundTool =>
                    {
                        let e_runtime::agent::InteractionEvent::Approval { id, .. } = &event else {
                            return Err(uncertain());
                        };
                        if *id != key.request {
                            return Err(uncertain());
                        }
                        let owner = key.owner;
                        self.opened.push(key.clone());
                        self.gate.open_decision(key).map_err(fault)?;
                        facts.push(Projection {
                            key: Some(owner),
                            fact: Fact::evidence(RuntimeEventKind::Agent(
                                e_runtime::AgentEvent::Interaction(event),
                            )),
                        });
                        continue;
                    }
                    CloseBackgroundApproval(key)
                        if slot == Slot::ToolDecision
                            && key.kind == DecisionKind::BackgroundTool
                            && key.owner.binding == self.gate.binding() =>
                    {
                        self.gate.close_decision(&key);
                        facts.push(Projection {
                            key: Some(key.owner),
                            fact: Fact::evidence(RuntimeEventKind::Agent(
                                e_runtime::AgentEvent::Interaction(
                                    e_runtime::agent::InteractionEvent::ApprovalWithdrawn {
                                        key: e_runtime::ApprovalKey {
                                            binding: key.owner.binding,
                                            request_id: key.request,
                                        },
                                    },
                                ),
                            )),
                        });
                        continue;
                    }
                    OpenBackgroundApproval(..)
                    | CloseBackgroundApproval(_)
                    | Maintain(_)
                    | RefuseReverse { .. }
                    | LocalToolDecision { .. } => return Err(uncertain()),
                    Project(k, _)
                    | Admit(k)
                    | Ready(k, ..)
                    | Candidate(k, ..)
                    | Terminal(k, _)
                    | Hold(k)
                    | Restored(k)
                    | RequireVerifiedTeardown(k) => k,
                    Open(ref d) | Close(ref d) => d.owner,
                    Prove(s)
                    | ForegroundDeadline(s, _)
                    | RetryDeadline(s, _)
                    | RejectedBeforeAdmission(s, _) => s.key,
                };
                let owner = self.owner(key)?;
                if self.slots[&key.operation] != slot {
                    return Err(uncertain());
                }
                match effect {
                    Binding(_)
                    | OpenBackgroundApproval(..)
                    | CloseBackgroundApproval(_)
                    | Maintain(_)
                    | RefuseReverse { .. }
                    | LocalToolDecision { .. } => return Err(uncertain()),
                    Project(_, fact) if Some(key) == candidate => {
                        let entry = self.entries.get_mut(&key.operation).unwrap();
                        let held = &mut entry.settlement;
                        let start = held.len();
                        held.push(Projection {
                            key: Some(key),
                            fact,
                        });
                        let added = match budget::prepare::<P>(
                            held,
                            start,
                            e_runtime::EVENT_CAPACITY,
                            &mut self.out.gap,
                        ) {
                            Ok(bytes) => bytes,
                            Err(error) => {
                                self.diagnose("settlement_projection", Some(key));
                                return Err(error);
                            }
                        };
                        entry.settlement_bytes = entry.settlement_bytes.saturating_add(added);
                        if entry.settlement_bytes
                            > P::MAX_RECEIPT.saturating_mul(e_runtime::EVENT_CAPACITY)
                        {
                            self.diagnose("settlement_capacity", Some(key));
                            return Err(uncertain());
                        }
                    }
                    Project(_, fact) => facts.push(Projection {
                        key: Some(key),
                        fact,
                    }),
                    Admit(_) => self.gate.admit(key).map_err(fault)?,
                    Ready(_, condition, ready) => {
                        if let Some(revision) =
                            self.gate.readiness(key, condition, ready).map_err(fault)?
                        {
                            facts.push(Projection {
                                key: Some(key),
                                fact: Fact::ReadinessChanged {
                                    condition,
                                    revision,
                                    ready,
                                },
                            })
                        }
                    }
                    Open(k) => {
                        self.opened.push(k.clone());
                        self.gate.open_decision(k).map_err(fault)?;
                    }
                    Close(k) => self.gate.close_decision(&k),
                    ForegroundDeadline(step, due) | RetryDeadline(step, due) => {
                        let entry = self.entries.get_mut(&key.operation).ok_or_else(uncertain)?;
                        if self.gate.foreground() != Some(key)
                            || self.gate.current_step(owner) != Ok(step)
                            || !matches!(
                                self.gate.phase(owner),
                                Ok(Phase::Committed | Phase::Proven)
                            )
                        {
                            return Err(uncertain());
                        }
                        if matches!(effect, ForegroundDeadline(..)) {
                            entry.deadline = due;
                            entry.waiting_evidence = false;
                        }
                    }
                    RejectedBeforeAdmission(step, error) => {
                        if self.pending.values().any(|s| *s == step)
                            || self.entries[&key.operation].teardown
                        {
                            return Err(uncertain());
                        }
                        self.gate.rejected_before_admission(step).map_err(fault)?;
                        self.retire(owner)?;
                        self.refuse(key, Refusal::Failed(error))?;
                    }
                    Prove(step) => {
                        if matches!(
                            self.entries[&key.operation].mode,
                            Mode::Answer | Mode::Local
                        ) || self.pending.values().any(|s| *s == step)
                        {
                            return Err(uncertain());
                        }
                        self.gate.prove(step).map_err(fault)?;
                        self.entries.get_mut(&key.operation).unwrap().step_deadline = None;
                        if let Some(s) = self.stop.as_mut().filter(|s| s.key == key) {
                            s.clock.acknowledge(Instant::now().into_std())
                        }
                        if let Some(w) = self.entries.get_mut(&key.operation).unwrap().waiter.take()
                        {
                            wake.push(w)
                        }
                    }
                    Candidate(..) => {}
                    Terminal(_, fact) => terminals.push((owner, fact)),
                    RequireVerifiedTeardown(_) => {
                        if self.gate.phase(owner) != Ok(Phase::Proven)
                            || self.entries[&key.operation].teardown
                            || !matches!(slot, Slot::Prompt | Slot::Interrupt)
                        {
                            return Err(uncertain());
                        }
                        self.retiring = true;
                        self.entries.get_mut(&key.operation).unwrap().teardown = true;
                    }
                    Restored(_) => {
                        self.gate.restoration(owner, false).map_err(fault)?;
                        self.entries.get_mut(&key.operation).unwrap().restoration = None;
                    }
                    Hold(_) => {
                        self.diagnose("operation_hold", Some(key));
                        self.gate.hold(owner).map_err(fault)?;
                        self.entries
                            .get_mut(&key.operation)
                            .unwrap()
                            .waiting_evidence = true;
                        self.out.gap = Some(ObservationGap::Operation);
                    }
                }
            }
        }
        facts.sort_by_key(|p| matches!(p.fact, Fact::ReadinessChanged { .. }));
        let ready = facts
            .split_off(facts.partition_point(|p| !matches!(p.fact, Fact::ReadinessChanged { .. })));
        self.out
            .push::<P>(facts, &[])
            .inspect_err(|_| self.diagnose("projection_rejected", None))?;
        let fg = self.gate.foreground();
        if let Some(key) = fg {
            let o = self.owner(key)?;
            if self.gate.ready(o).map_err(fault)? {
                if let Some(f) = self.entries.get_mut(&key.operation).unwrap().pending.take() {
                    terminals.push((o, f))
                }
            }
        }
        terminals.sort_by_key(|(o, f)| {
            if matches!(f.as_evidence(), Some(RuntimeEventKind::SteerUnresolved)) {
                2
            } else {
                u8::from(Some(o.key) == fg)
            }
        });
        let mut done = HashSet::new();
        for (owner, fact) in terminals {
            if !done.insert(owner.key) {
                return Err(uncertain());
            }
            self.finish(owner, fact)?;
        }
        self.release_pending()?;
        self.out.push::<P>(ready, &[])?;
        Ok(wake)
    }
    fn native_id(&mut self, lane: Lane) -> Result<OperationId> {
        if self.seen.len() >= 65536 || !self.out.room::<P>(lane, Default::default()) {
            return Err(uncertain());
        }
        loop {
            let id = OperationId(self.next_native);
            self.next_native = self.next_native.checked_sub(1).ok_or_else(uncertain)?;
            if self.seen.insert(id) {
                return Ok(id);
            }
        }
    }
    fn observe_run(&mut self) -> Result<()> {
        let id = self.native_id(Lane::Ordinary)?;
        let owner = self.gate.observe_run(id).map_err(fault)?;
        let entry = Entry::new(Mode::Exchange, None);
        self.entries.insert(id, entry);
        self.slots.insert(id, Slot::Prompt);
        self.out.reserve(id, Lane::Ordinary)?;
        self.out.push::<P>(
            vec![Projection {
                key: Some(owner.key),
                fact: Fact::NativeRun,
            }],
            &[],
        )
    }
    fn maintenance(&mut self, table: &Features<P>, token: u64) -> Result<Queued> {
        let build = table
            .routes
            .hooks
            .get(&Slot::Ping)
            .and_then(|h| h.maintenance)
            .ok_or_else(uncertain)?;
        let id = self.native_id(Lane::Ordinary)?;
        let owner = self
            .gate
            .reserve(id, Target::BindingOnly, Class::Query)
            .map_err(fault)?;
        let frame = build(P::domain(&mut self.state, Slot::Ping), owner.key, token)?;
        let rpc = frame.rpc.ok_or_else(uncertain)?;
        let step = self.gate.queue(owner).map_err(fault)?;
        if frame.bytes.is_empty()
            || frame.bytes.len() > P::MAX_FRAME
            || frame.deadline <= Instant::now()
            || self.retired.len() >= 65536
            || self.retired.contains(&rpc)
            || self.pending.insert(rpc, step).is_some()
        {
            return Err(uncertain());
        }
        self.slots.insert(id, Slot::Ping);
        self.entries
            .insert(id, Entry::new(Mode::Maintenance, Some(frame.deadline)));
        Ok(Queued {
            write: Write::Operation(step, frame.bytes),
            deadline: frame.deadline,
            local: None,
        })
    }
    fn local_tool_decision(
        &mut self,
        table: &Features<P>,
        source: Slot,
        decision: DecisionKey,
        deadline: Instant,
    ) -> Result<Queued> {
        let slot = Slot::ToolDecision;
        let build = table
            .routes
            .hooks
            .get(&slot)
            .and_then(|h| h.local_tool_decision)
            .ok_or_else(uncertain)?;
        let target = Target::Run(decision.owner.run.ok_or_else(uncertain)?);
        if self.retiring
            || self.slots.get(&decision.owner.operation) != Some(&source)
            || self.gate.foreground() != Some(decision.owner)
            || decision.kind != DecisionKind::Tool
            || deadline <= Instant::now()
        {
            return Err(uncertain());
        }
        let scope = Scope::Decision(decision.clone());
        P::validate(&self.state, slot, target, Some(&scope)).map_err(|_| uncertain())?;
        let id = self.native_id(Lane::Control)?;
        let owner = self
            .gate
            .reserve(id, target, Class::Answer(decision.clone()))
            .map_err(fault)?;
        let bytes = build(P::domain(&mut self.state, slot), owner.key, &decision)?;
        if bytes.is_empty() || bytes.len() > P::MAX_FRAME {
            return Err(uncertain());
        }
        // The binding gate revokes this local authority on closure, stop or retirement.
        let (_, auth) = Revoker::issue(owner.key.binding, id, scope);
        let step = self.gate.queue(owner).map_err(fault)?;
        self.out.reserve(id, Lane::Control)?;
        self.slots.insert(id, slot);
        self.entries.insert(
            id,
            Entry {
                auth: Some(auth),
                ..Entry::new(Mode::Answer, Some(deadline))
            },
        );
        Ok(Queued {
            write: Write::Operation(step, bytes),
            deadline,
            local: None,
        })
    }
    fn display_notice(
        &mut self,
        namespace: String,
        kind: Option<String>,
        summary: String,
    ) -> Result<()> {
        use e_runtime::agent::{AgentEvent, TimelineEvent, TimelineFact, TimelineRecord};
        if namespace == "e.observation" {
            if kind.as_deref() == Some("gap") {
                self.out.gap = Some(ObservationGap::Record);
            }
            return Ok(());
        }
        let retained = namespace
            .capacity()
            .saturating_add(kind.as_ref().map_or(0, String::capacity))
            .saturating_add(summary.capacity());
        if retained > P::MAX_RECEIPT.min(16 * 1024) {
            self.out.gap = Some(ObservationGap::Display);
            return Ok(());
        }
        if summary.trim().is_empty() {
            return Ok(());
        }
        let fact = Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Timeline(
            TimelineEvent::Append(TimelineRecord {
                sequence: None,
                time_ms: None,
                surface: None,
                source_sequences: vec![],
                fact: TimelineFact::Custom {
                    namespace,
                    kind,
                    summary: Some(summary),
                },
            }),
        )));
        if P::bytes(&fact) > P::MAX_RECEIPT {
            self.out.gap = Some(ObservationGap::Display);
            return Ok(());
        }
        self.out
            .push::<P>(vec![Projection { key: None, fact }], &[])
    }

    fn reduce(
        &mut self,
        shared: &Shared<P>,
        incoming: Incoming<P>,
        frames: &mut Vec<(Lane, Queued)>,
    ) -> Result<Vec<oneshot::Sender<()>>> {
        let routes = &shared.table.routes;
        let notification = matches!(incoming, Incoming::Notification(..));
        let reverse = matches!(incoming, Incoming::Reverse(..));
        let mut response = None;
        let (slot, owner, cause, msg) = match incoming {
            Incoming::Response(id, msg) => {
                let Some(&step) = self.pending.get(&id) else {
                    if self.retired.contains(&id) {
                        return Ok(vec![]);
                    }
                    self.diagnose("unmatched_response", None);
                    self.out.gap = Some(ObservationGap::Record);
                    return Ok(vec![]);
                };
                let owner = self.owner(step.key)?;
                if self.gate.phase(owner) != Ok(Phase::Committed)
                    || self.gate.current_step(owner) != Ok(step)
                {
                    self.out.gap = Some(ObservationGap::Record);
                    return Ok(vec![]);
                }
                let slot = self.slots[&step.key.operation];
                let f = routes.hooks[&slot].response.ok_or_else(uncertain)?;
                response = Some(id);
                (slot, f, Cause::Response(step), msg)
            }
            Incoming::Notification(keys, msg) | Incoming::Reverse(keys, msg) => {
                let Ok((slot, f)) = routes.resolve(&keys) else {
                    self.diagnose("route_resolution", None);
                    self.out.gap = Some(ObservationGap::Record);
                    return Ok(vec![]);
                };
                (slot, f, Cause::Native, msg)
            }
            Incoming::DisplayNotice {
                namespace,
                kind,
                summary,
            } => {
                self.display_notice(namespace, kind, summary)?;
                return Ok(vec![]);
            }
        };
        let native = notification
            && routes.hooks[&slot]
                .native_run
                .is_some_and(|qualify| qualify(&self.state, &msg));
        if native {
            self.observe_run()?;
        }
        let view = View::new(cause, &self.gate, &self.slots, &self.entries);
        let mut effects = vec![];
        let mut maintenance = None;
        let mut local_decision = None;
        let key = match cause {
            Cause::Response(step) => Some(step.key),
            _ => self.gate.foreground(),
        };
        let checkpoint = P::checkpoint(&self.state, slot);
        let reduction = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            owner(P::domain(&mut self.state, slot), &view, Some(&msg))
        }));
        let effects_for_owner = match reduction {
            Ok(Ok(effects)) => effects,
            failed => {
                self.record(
                    if failed.is_err() {
                        "transition_panic"
                    } else {
                        "native_reducer"
                    },
                    key,
                    Some(slot),
                );
                if let Some(restore) = checkpoint.filter(|_| !native) {
                    restore(&mut self.state);
                    self.out.gap = Some(ObservationGap::Record);
                    return Ok(vec![]);
                }
                return Err(uncertain());
            }
        };
        for effect in effects_for_owner {
            match effect {
                Effect::Maintain(token) if notification && maintenance.is_none() => {
                    maintenance = Some(token)
                }
                Effect::RefuseReverse { token, deadline } if matches!(cause, Cause::Native) => {
                    if frames.len() >= e_runtime::CONTROL_CAPACITY || deadline <= Instant::now() {
                        if P::discard_refusal(&mut self.state, token) {
                            self.out.gap.get_or_insert(ObservationGap::Operation);
                            continue;
                        }
                        return Err(uncertain());
                    }
                    frames.push((
                        Lane::Control,
                        Queued {
                            write: Write::Refusal { token, stop: None },
                            deadline,
                            local: None,
                        },
                    ));
                }
                Effect::LocalToolDecision { decision, deadline }
                    if reverse && local_decision.is_none() =>
                {
                    effects.push(Effect::Open(decision.clone()));
                    local_decision = Some((decision, deadline));
                }
                other => effects.push(other),
            }
        }
        let mut groups = vec![(slot, effects)];
        for (s, observe) in &routes.observers {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                observe(&self.state, &view, &msg)
            })) {
                Ok(Ok(observed)) => groups.push((*s, observed)),
                _ => {
                    self.record("native_observer", key, Some(*s));
                    self.out.gap = Some(ObservationGap::Operation);
                }
            }
        }
        let read = match cause {
            Cause::Response(step) if view.maintenance(step.key) => Some(self.owner(step.key)?),
            _ => None,
        };
        // A finalized steer can overtake its handoff reply. Only that exact
        // consumption receipt supersedes the outstanding RPC, never a timeout.
        if notification && slot == Slot::Steer && routes.hooks[&slot].reconciliation.is_some() {
            for effect in groups
                .iter()
                .filter(|(s, _)| *s == slot)
                .flat_map(|(_, effects)| effects)
            {
                let Effect::Terminal(key, fact) = effect else {
                    continue;
                };
                if !matches!(fact.as_evidence(), Some(RuntimeEventKind::SteerConsumed(_))) {
                    continue;
                }
                let owner = self.owner(*key)?;
                if self.gate.class(owner) != Ok(&Class::Steer) || !view.committed(*key) {
                    return Err(uncertain());
                }
                let step = view.step(*key).ok_or_else(uncertain)?;
                self.pending.retain(|id, pending| {
                    if *pending != step {
                        return true;
                    }
                    self.retired.insert(id.clone());
                    false
                });
            }
        }
        if let Some(id) = response {
            self.pending.remove(&id);
            self.retired.insert(id);
        }
        let wake = self
            .apply(groups)
            .inspect_err(|_| self.record("apply_evidence", key, Some(slot)))?;
        if let Some(owner) = read {
            self.remove(owner, false)?;
        }
        if let Some(token) = maintenance {
            if self.retiring {
                return Err(uncertain());
            }
            frames.push((Lane::Ordinary, self.maintenance(&shared.table, token)?));
        }
        if let Some((decision, deadline)) = local_decision {
            frames.push((
                Lane::Control,
                self.local_tool_decision(&shared.table, slot, decision, deadline)?,
            ));
        }
        Ok(wake)
    }
    fn reconcile_steer(
        &mut self,
        shared: &Shared<P>,
        owner: Owner,
    ) -> Result<Option<Vec<oneshot::Sender<()>>>> {
        let key = owner.key;
        if self.gate.owner(key) != Some(owner)
            || self.slots[&key.operation] != Slot::Steer
            || !self.gate.possible_effect(owner).map_err(fault)?
        {
            return Ok(None);
        }
        let Some(hooks) = &shared.table.routes.hooks[&Slot::Steer].reconciliation else {
            return Ok(None);
        };
        let step = self.gate.current_step(owner).map_err(fault)?;
        let entry = self.entries.get_mut(&key.operation).ok_or_else(uncertain)?;
        if self.gate.class(owner) != Ok(&Class::Steer)
            || entry.mode != Mode::Exchange
            || !matches!(self.gate.phase(owner), Ok(Phase::Committed | Phase::Proven))
            || entry.due().is_none_or(|d| d > Instant::now())
        {
            return Err(uncertain());
        }
        let action = (hooks.timeout)(P::domain(&mut self.state, Slot::Steer), step)?;
        let (frame, skip) = match action {
            SteerTimeout::Check(frame) => (frame, false),
            SteerTimeout::Quarantine(frame) => (frame, true),
        };
        // Reconciliation is one-way: only nonce-qualified companion evidence counts.
        let id = frame.rpc.ok_or_else(uncertain)?;
        if frame.bytes.is_empty()
            || frame.bytes.len() > P::MAX_FRAME
            || frame.deadline <= Instant::now()
            || self.pending.contains_key(&id)
            || self.retired.len() >= 65536
            || !self.retired.insert(id)
        {
            return Err(uncertain());
        }
        // Reserve the serialized cleanup before abandoning the owner. It must
        // precede the next ordinary input even if the parent settles here.
        let permit = shared.control.try_reserve().map_err(|_| uncertain())?;
        let write = if skip {
            self.gate.abandon_steer(owner, step).map_err(fault)?;
            Write::SteerQuarantine(frame.bytes)
        } else {
            Write::SteerCheck(step, frame.bytes)
        };
        permit.send(Queued {
            write,
            deadline: frame.deadline,
            local: None,
        });
        if !skip {
            entry.deadline = Some(frame.deadline);
            entry.step_deadline = None;
            return Ok(Some(vec![]));
        }
        self.retire(owner)?;
        self.out.push::<P>(
            vec![Projection {
                key: Some(key),
                fact: Fact::evidence(RuntimeEventKind::SteerSkipped),
            }],
            &[key.operation],
        )?;
        let view = View::new(Cause::Timeout(key), &self.gate, &self.slots, &self.entries);
        let foreground = view.foreground().ok_or_else(uncertain)?;
        let effects = (hooks.after_skip)(&self.state, &view)?;
        self.apply(vec![(self.slots[&foreground.operation], effects)])
            .map(Some)
    }

    fn interrupt_owner(&mut self, owner: Owner) -> Result<()> {
        if self.gate.owner(owner.key) != Some(owner) {
            return Ok(());
        }
        let next = self.gate.transfer(owner).map_err(fault)?;
        let id = next.key.operation;
        if self.entries[&id].mode == Mode::Maintenance {
            self.gate.abandon_read(next).map_err(fault)?;
            self.retire(next)?;
            self.out.gap = Some(ObservationGap::Operation);
            return Ok(());
        }
        if !self.gate.possible_effect(next).map_err(fault)? {
            return self.reject_unwritten_step(next);
        }
        if matches!(
            self.gate.class(next),
            Ok(Class::Query | Class::IndependentRead)
        ) {
            self.gate.abandon_read(next).map_err(fault)?;
            self.retire(next)?;
            self.out.gap = Some(ObservationGap::Operation);
            return self.refuse(
                next.key,
                Refusal::Failed(failure(
                    RuntimeErrorKind::Uncertain,
                    "Native read was not confirmed",
                )),
            );
        }
        if !matches!(self.slots[&id], Slot::Prompt | Slot::Interrupt) {
            return self.finish(next, Fact::Refused(Refusal::Uncertain(uncertain())));
        }
        // Keep pending correlation and the committed phase for late native proof.
        // The old workflow may no longer advance or commit another step.
        self.entries
            .get_mut(&next.key.operation)
            .ok_or_else(uncertain)?
            .waiting_evidence = true;
        self.out.gap = Some(ObservationGap::Operation);
        Ok(())
    }
    pub fn lifecycle(
        &mut self,
        table: &Features<P>,
        owner: Owner,
        cause: Cause,
    ) -> Result<Vec<oneshot::Sender<()>>> {
        if self.gate.owner(owner.key) != Some(owner) {
            return Ok(vec![]);
        }
        let slot = self.slots[&owner.key.operation];
        let h = &table.routes.hooks[&slot];
        let f = match cause {
            Cause::Transfer(_) => h.transfer,
            Cause::Timeout(_) => h.timeout,
            Cause::Cleanup(..) => h.cleanup,
            Cause::Lost(_) => h.lost,
            _ => None,
        };
        let expired = matches!(cause, Cause::Lost(_) | Cause::Timeout(_));
        if expired
            && (f.is_none()
                || matches!(
                    self.gate.class(owner),
                    Ok(Class::Query | Class::IndependentRead)
                )
                || matches!(slot, Slot::Prompt | Slot::Interrupt)
                    && self.gate.possible_effect(owner).map_err(fault)?)
        {
            self.interrupt_owner(owner)?;
            return Ok(vec![]);
        }
        let f = f.ok_or_else(uncertain)?;
        let next = self.gate.transfer(owner).map_err(fault)?;
        if let Cause::Cleanup(key, true) = cause {
            let entry = self.entries.get_mut(&key.operation).ok_or_else(uncertain)?;
            if !std::mem::take(&mut entry.teardown) {
                return Err(uncertain());
            }
        }
        let effects = f(
            P::domain(&mut self.state, slot),
            &View::new(cause, &self.gate, &self.slots, &self.entries),
            None,
        )?;
        let wakes = self.apply(vec![(slot, effects)])?;
        if expired
            && self.gate.owner(next.key) == Some(next)
            && self.gate.phase(next) != Ok(Phase::Held)
        {
            self.interrupt_owner(next)?;
        }
        Ok(wakes)
    }
}

impl<P: Protocol> Context<P> {
    pub(super) fn change<T>(&self, f: impl FnOnce(&mut Ledger<P>) -> Result<T>) -> Result<T> {
        let mut l = self.0.ledger.lock().map_err(|_| uncertain())?;
        if l.quarantined {
            return Err(uncertain());
        }
        let events = &self.0.events;
        let mut gap = None;
        let mut recovered = false;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let value = f(&mut l)?;
            l.release_pending()
                .inspect_err(|_| l.diagnose("release_pending", None))?;
            let foreground = l.gate.foreground();
            let Ledger { out, gate, .. } = &mut *l;
            let missing = out.missing();
            gap = out.commit::<P>(events, gate);
            recovered = missing && !out.missing() && gap != Some(ObservationGap::Evidence);
            if gap == Some(ObservationGap::Evidence) {
                // A missing review cannot be answered by guessing its identity.
                for key in std::mem::take(&mut l.opened) {
                    l.gate.close_decision(&key);
                }
            } else {
                l.opened.clear();
            }
            l.ordinary_foreground = foreground
                .and_then(|k| l.entries.get(&k.operation))
                .and_then(|e| e.ticket.as_ref())
                .is_some_and(SubmissionTicket::ordinary_prompt);
            l.committed_foreground = foreground;
            Ok(value)
        }))
        .unwrap_or_else(|_| {
            l.diagnose("transition_panic", None);
            Err(uncertain())
        });
        if result.is_err() {
            l.diagnose("ledger_transition", None);
            l.out.discard();
            l.quarantined = true;
            gap = Some(ObservationGap::Quarantined);
        }
        let idle = l.idle();
        drop(l);
        events.report_idle(idle);
        if recovered {
            events.reconcile_observation();
        }
        if let Some(gap) = gap {
            events.report_observation_gap(gap);
        }
        self.0.changed.notify_one();
        self.0.evidence.notify_waiters();
        self.0.writer.notify_one();
        result
    }
    pub(super) fn diagnose(&self, stage: &'static str, key: Option<Attempt>) {
        self.0
            .ledger
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .diagnose(stage, key);
    }

    pub(super) fn inspect<T>(&self, f: impl FnOnce(&Ledger<P>) -> T) -> Result<T> {
        let mut l = self.0.ledger.lock().map_err(|_| uncertain())?;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&l))) {
            Ok(value) => Ok(value),
            Err(_) => {
                l.diagnose("inspection_panic", None);
                l.quarantined = true;
                drop(l);
                self.0
                    .events
                    .report_observation_gap(ObservationGap::Quarantined);
                self.0.events.report_idle(false);
                self.0.changed.notify_one();
                Err(uncertain())
            }
        }
    }
    pub fn read<T>(&self, f: impl FnOnce(&P::State) -> T) -> Result<T> {
        self.inspect(|l| {
            if l.quarantined {
                Err(uncertain())
            } else {
                Ok(f(&l.state))
            }
        })?
    }
    pub(super) fn begin(
        &self,
        s: Submission,
        deadline: fn(Slot) -> std::time::Duration,
    ) -> Result<Option<Start<P>>> {
        self.change(|l| l.admit(&self.0, s, deadline))
    }
    pub(super) fn reduce(&self, incoming: Incoming<P>) -> Result<Option<Attempt>> {
        let mut frames = vec![];
        let (wakes, settled) = self.change(|l| {
            l.settled = None;
            let wakes = l.reduce(&self.0, incoming, &mut frames)?;
            Ok((wakes, l.settled.take()))
        })?;
        for (lane, frame) in frames {
            let tx = match lane {
                Lane::Control => &self.0.control,
                Lane::Ordinary => &self.0.ordinary,
                Lane::Stop => return Err(uncertain()),
            };
            if let Err(err) = tx.try_send(frame) {
                self.diagnose("native_frame_queue", None);
                self.0
                    .events
                    .report_observation_gap(ObservationGap::Operation);
                match err.into_inner().write {
                    Write::Operation(step, _) => self.change(|l| {
                        if let Some(o) = l.gate.owner(step.key) {
                            l.interrupt_owner(o)?;
                        }
                        Ok(())
                    })?,
                    Write::Refusal { token, stop: None } => self.change(|l| {
                        P::discard_refusal(&mut l.state, token);
                        Ok(())
                    })?,
                    _ => {}
                }
            }
        }
        for w in wakes {
            let _ = w.send(());
        }
        Ok(settled)
    }
    pub(super) fn lifecycle(&self, o: Owner, cause: Cause) -> Result<()> {
        let wakes = self.change(|l| {
            if matches!(cause, Cause::Timeout(key) if key == o.key) {
                if let Some(wakes) = l.reconcile_steer(&self.0, o)? {
                    return Ok(wakes);
                }
            }
            let stage = match cause {
                Cause::Timeout(_) => "operation_timeout",
                Cause::Lost(_) => "lost_owner",
                _ => "owner_transfer",
            };
            if matches!(cause, Cause::Timeout(_) | Cause::Lost(_)) {
                l.diagnose(stage, Some(o.key));
            }
            l.lifecycle(&self.0.table, o, cause)
                .inspect_err(|_| l.diagnose(stage, Some(o.key)))
        })?;
        for w in wakes {
            let _ = w.send(());
        }
        Ok(())
    }
}
fn binding_projection(event: RuntimeEventKind) -> Result<Projection> {
    use e_runtime::agent::{AgentEvent, SessionEvent, TimelineEvent, TimelineFact};
    let allowed = match &event {
        RuntimeEventKind::Agent(
            AgentEvent::Catalog(_)
            | AgentEvent::Session(
                SessionEvent::Title(_)
                | SessionEvent::ExtensionStatus { .. }
                | SessionEvent::Status(_),
            ),
        )
        | RuntimeEventKind::CapabilitiesChanged(_)
        | RuntimeEventKind::NativeCollaboration => true,
        RuntimeEventKind::CapturedTool { record, .. }
        | RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => matches!(
            record.fact,
            TimelineFact::ToolCall(_)
                | TimelineFact::ToolResult { .. }
                | TimelineFact::ToolPreparation { .. }
        ),
        _ => false,
    };
    if !allowed {
        return Err(uncertain());
    }
    Ok(Projection {
        key: None,
        fact: Fact::evidence(event),
    })
}

impl<P: Protocol> OpLease<P, Branch> {
    /// The producer owns cleanup until the receiver paired with this offer resolves.
    pub async fn prepare_artifact<F: Future<Output = Result<BranchOffer>>>(
        self,
        produce: impl FnOnce(Attempt) -> F,
    ) -> Finish {
        self.local_effect(|key| async move { produce(key).await.map(Fact::BranchOffered) })
            .await
    }
}
impl<P: Protocol> OpLease<P, CompactionRoute> {
    pub async fn persist_route<F: Future<Output = Result<()>>>(
        self,
        persist: impl FnOnce() -> F,
    ) -> Finish {
        self.local_effect(|_| async move {
            persist().await?;
            Ok(Fact::evidence(RuntimeEventKind::NativeControlFinished))
        })
        .await
    }
}

impl<P: Protocol> OpLease<P, Prompt> {
    /// Transfer the actual prompt (not a setup step) to native settlement.
    /// The frame deadline still bounds writing, never the entire streamed run.
    pub async fn stage_prompt(self, frame: Frame<P>) -> Finish {
        self.stage_prompt_until(frame, None).await
    }
    pub async fn stage_prompt_until(self, frame: Frame<P>, admission: Option<Instant>) -> Finish {
        match self.stage(frame, true, Mode::Prompt(admission)).await {
            Ok(_) => Finish(self.owner),
            Err(e) => self.fail(e),
        }
    }
}

impl<P: Protocol> OpLease<P, Interrupt> {
    /// Queue a pending call's denial after the stop frame, never a second interrupt.
    pub async fn refuse_reverse(&self, token: u64, deadline: Instant) -> Result<()> {
        let permit = tokio::time::timeout_at(deadline, self.ctx.0.control.reserve())
            .await
            .map_err(|_| uncertain())?
            .map_err(|_| uncertain())?;
        self.ctx.inspect(|l| {
            l.check(self.owner)?;
            if !l.gate.stopping() || !l.gate.possible_effect(self.owner).map_err(fault)? {
                return Err(invalid());
            }
            Ok(())
        })??;
        permit.send(Queued {
            write: Write::Refusal {
                token,
                stop: Some(self.key()),
            },
            deadline,
            local: None,
        });
        Ok(())
    }
}

impl<P: Protocol> OpLease<P, Withdraw> {
    /// Race only the original queued frame, under the same lock as writer commitment.
    pub fn revoke_unwritten(self) -> std::result::Result<Finish, Self> {
        let key = self.key();
        let result = self.ctx.change(|l| {
            let Ok(&Class::Withdraw(target)) = l.gate.class(self.owner) else {
                return Ok(false);
            };
            let Ok(parent) = l.steer_parent(self.owner, target) else {
                return Ok(false);
            };
            if l.gate.possible_effect(parent) != Ok(false)
                || l.gate.phase(self.owner) != Ok(Phase::Reserved)
                || l.gate.fenced()
                || l.gate.stopping()
                || !P::permitted(&l.state, key, Slot::Withdraw, 0)
            {
                return Ok(false);
            }
            let e = l.entries.get_mut(&key.operation).unwrap();
            if e.deadline.is_some_and(|d| d <= Instant::now())
                || !e.auth.as_mut().is_some_and(|a| a.commit(key))
            {
                return Ok(false);
            }
            l.remove(parent, true)?;
            l.remove(self.owner, true)?;
            l.out.push::<P>(
                vec![Projection {
                    key: Some(key),
                    fact: Fact::Withdrawn { target },
                }],
                &[key.operation, target],
            )?;
            Ok(true)
        });
        if matches!(result, Ok(false)) {
            Err(self)
        } else {
            Ok(Finish(self.owner))
        }
    }
}
impl<P: Protocol, Q> OpLease<P, Q> {
    pub(super) fn new(ctx: Context<P>, owner: Owner, record: Option<u64>) -> Self {
        Self {
            ctx,
            owner,
            record,
            request: PhantomData,
        }
    }
    pub fn key(&self) -> Attempt {
        self.owner.key
    }
    pub fn decision(&self) -> Result<DecisionKey> {
        self.ctx.inspect(|l| match l.gate.class(self.owner) {
            Ok(Class::Answer(d)) => Ok(d.clone()),
            _ => Err(invalid()),
        })?
    }
    pub fn record(&self) -> Option<u64> {
        self.record
    }
    /// Wait on retained binding state. The subscription is installed before inspecting it.
    pub async fn wait_for<T>(&self, inspect: impl Fn(&P::State) -> Option<T>) -> Result<T> {
        loop {
            let wake = self.ctx.0.evidence.notified();
            tokio::pin!(wake);
            wake.as_mut().enable();
            let value = self.ctx.inspect(|l| {
                l.check(self.owner)?;
                if l.quarantined || l.gate.fenced() || l.retiring {
                    return Err(uncertain());
                }
                Ok(inspect(&l.state))
            })??;
            if let Some(value) = value {
                return Ok(value);
            }
            wake.await;
        }
    }
    pub fn transition<T>(&self, f: impl FnOnce(P::Domain<'_>) -> T) -> Result<T> {
        self.ctx.change(|l| {
            if l.check(self.owner).is_err() {
                return Ok(Err(invalid()));
            }
            let slot = l.slots[&self.key().operation];
            Ok(Ok(f(P::domain(&mut l.state, slot))))
        })?
    }
    pub fn restore_before_write(&self, obligation: Restoration<P::Baseline>) -> Result<()> {
        self.ctx.change(|l| {
            l.gate.restoration(self.owner, true).map_err(fault)?;
            let e = l.entries.get_mut(&self.key().operation).unwrap();
            if e.restoration.replace(obligation).is_some() {
                return Err(uncertain());
            }
            Ok(())
        })
    }
    pub fn selection_window(&self, open: bool) -> Result<()> {
        self.ctx
            .change(|l| l.gate.selection_window(self.owner, open).map_err(fault))
    }
    pub fn project(&self, fact: Fact) -> Result<()> {
        self.ctx.change(|l| {
            l.check(self.owner)?;
            l.out.push::<P>(
                vec![Projection {
                    key: Some(self.key()),
                    fact,
                }],
                &[],
            )
        })
    }
    pub(super) fn finish_snapshot(self, read: impl FnOnce(&P::State) -> Fact) -> Finish {
        // Order the read and its publication together against route confirmation.
        let _ = self.ctx.change(|l| l.finish(self.owner, read(&l.state)));
        Finish(self.owner)
    }
    pub fn finish(self, fact: Fact) -> Finish {
        let _ = self.ctx.change(|l| l.finish(self.owner, fact));
        Finish(self.owner)
    }
    pub fn fail(self, error: RuntimeError) -> Finish {
        self.finish(Fact::Refused(Refusal::Failed(error)))
    }
    pub fn handoff(self) -> Finish {
        let _ = self.ctx.lifecycle(self.owner, Cause::Transfer(self.key()));
        Finish(self.owner)
    }
    async fn local_effect<F: Future<Output = Result<Fact>>>(
        self,
        perform: impl FnOnce(Attempt) -> F,
    ) -> Finish {
        let key = self.key();
        let committed = self.ctx.change(|l| {
            l.check(self.owner)?;
            let entry = l.entries.get_mut(&key.operation).ok_or_else(uncertain)?;
            if l.retiring
                || !matches!(
                    entry.auth.as_ref().map(Authorization::scope),
                    Some(Scope::Control)
                )
            {
                return Ok(None);
            }
            let step = l.gate.queue(self.owner).map_err(fault)?;
            entry.mode = Mode::Local;
            Ok(l.commit(step, Instant::now(), &[])?.then_some(step))
        });
        let Ok(Some(step)) = committed else {
            return self.fail(invalid());
        };
        // No I/O under the ledger lock. A dropped producer leaves a possible effect.
        let result = perform(key).await;
        let _ = self.ctx.change(|l| {
            if l.gate.owner(key) != Some(self.owner) {
                return Ok(());
            }
            match result {
                Ok(fact) => {
                    l.gate.prove(step).map_err(fault)?;
                    l.finish(self.owner, fact)
                }
                Err(error) => l.finish(self.owner, Fact::Refused(Refusal::Uncertain(error))),
            }
        });
        Finish(self.owner)
    }
    async fn stage(
        &self,
        frame: Frame<P>,
        transfer: bool,
        mode: Mode,
    ) -> Result<oneshot::Receiver<()>> {
        if frame.bytes.is_empty()
            || frame.bytes.len() > P::MAX_FRAME
            || frame.deadline <= Instant::now()
        {
            return Err(invalid());
        }
        let shared = &self.ctx.0;
        let id = self.key().operation;
        let tx = self.ctx.inspect(|l| match l.gate.class(self.owner) {
            Ok(Class::Stop) => &shared.stop,
            Ok(Class::Answer(_) | Class::Withdraw(_)) => &shared.control,
            _ => &shared.ordinary,
        })?;
        let permit = tokio::time::timeout_at(frame.deadline, tx.reserve())
            .await
            .map_err(|_| invalid())?
            .map_err(|_| uncertain())?;
        let (send, recv) = oneshot::channel();
        let mut local = Some(send);
        let staged = self.ctx.change(|l| {
            if l.check(self.owner).is_err() {
                return Ok(None);
            }
            let answer = matches!(l.gate.class(self.owner), Ok(Class::Answer(_)));
            if matches!((mode, answer), (Mode::Answer, false) | (Mode::OneWay, true)) {
                return Ok(None);
            }
            let queued = if mode == Mode::Recovery {
                l.gate.queue_recovery(self.owner)
            } else {
                l.gate.queue(self.owner)
            };
            let step = match queued {
                Ok(s) => s,
                Err(Fault::Stale) => {
                    if matches!(l.slots[&id], Slot::Steer | Slot::Prompt) {
                        l.reject_unwritten_step(self.owner)?;
                    } else {
                        l.yield_selection_restoration(self.owner)?;
                    }
                    return Ok(None);
                }
                Err(_) => return Err(uncertain()),
            };
            if let Some(rpc) = frame.rpc {
                if l.retired.len() >= 65536
                    || l.retired.contains(&rpc)
                    || l.pending.insert(rpc, step).is_some()
                    || shared.table.routes.hooks[&l.slots[&id]].response.is_none()
                {
                    return Err(uncertain());
                }
            }
            let e = l.entries.get_mut(&id).unwrap();
            e.mode = mode;
            if mode != Mode::OneWay {
                e.waiter = local.take();
            }
            e.step_deadline = Some(frame.deadline);
            let wakes = if transfer {
                l.lifecycle(&shared.table, self.owner, Cause::Transfer(self.key()))?
            } else {
                vec![]
            };
            Ok(Some((step, wakes)))
        })?;
        let (step, wakes) = staged.ok_or_else(invalid)?;
        permit.send(Queued {
            write: Write::Operation(step, frame.bytes),
            local,
            deadline: frame.deadline,
        });
        for w in wakes {
            let _ = w.send(());
        }
        Ok(recv)
    }
    /// Wait only for this step's flush. The step remains committed until native proof.
    pub async fn send_one_way(&mut self, bytes: Vec<u8>, deadline: Instant) -> Result<()> {
        self.stage(
            Frame {
                bytes,
                deadline,
                rpc: None,
            },
            false,
            Mode::OneWay,
        )
        .await?
        .await
        .map_err(|_| uncertain())
    }
    /// A keyed decision reply ends locally, not with a synthetic native receipt.
    pub async fn reply_once(self, bytes: Vec<u8>, deadline: Instant) -> Finish {
        match self
            .stage(
                Frame {
                    bytes,
                    deadline,
                    rpc: None,
                },
                false,
                Mode::Answer,
            )
            .await
        {
            Ok(flushed) => match flushed.await {
                Ok(()) => Finish(self.owner),
                Err(_) => self.fail(uncertain()),
            },
            Err(e) => self.fail(e),
        }
    }
    /// Close the selection window first; wake on child release, not on a later frame.
    pub async fn wait_for_recovery(&self) -> Result<()> {
        loop {
            let wake = self.ctx.0.evidence.notified();
            tokio::pin!(wake);
            wake.as_mut().enable();
            if self.ctx.inspect(|l| {
                if l.gate.fenced() || l.retiring {
                    return Err(uncertain());
                }
                l.gate.recovery_ready(self.owner).map_err(fault)
            })?? {
                return Ok(());
            }
            wake.await;
        }
    }
    pub async fn recover(&mut self, frame: Frame<P>) -> Result<()> {
        self.stage(frame, false, Mode::Recovery)
            .await?
            .await
            .map_err(|_| uncertain())
    }
    /// Resolves on qualified evidence, never on a local write receipt.
    pub async fn exchange(&mut self, frame: Frame<P>) -> Result<()> {
        self.stage(frame, false, Mode::Exchange)
            .await?
            .await
            .map_err(|_| uncertain())
    }
    pub async fn stage_and_transfer(self, frame: Frame<P>) -> Finish {
        match self.stage(frame, true, Mode::Exchange).await {
            Ok(_) => Finish(self.owner),
            Err(e) => self.fail(e),
        }
    }
}
