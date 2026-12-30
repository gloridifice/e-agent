//! One deterministic gate per binding. Native qualification and clocks belong to the caller.
use crate::turn::Settlement;
use e_runtime::{
    operation::{Attempt, Condition, DecisionKey, DecisionKind, HoldReason, RunKey, Target},
    Binding, OperationId,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Class {
    Foreground,
    Mutation,
    Compaction,
    Query,
    Snapshot,
    IndependentRead,
    Private,
    Steer,
    Withdraw(OperationId),
    Answer(DecisionKey),
    Stop,
    Selection(OperationId),
}
impl Class {
    fn background_answer(&self) -> bool {
        matches!(self, Self::Answer(key) if key.kind == DecisionKind::BackgroundTool)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owner {
    pub key: Attempt,
    generation: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Step {
    pub key: Attempt,
    pub number: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Reserved,
    Queued,
    Committed,
    Proven,
    Held,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Stale,
    Invalid,
    Exhausted,
    Conflict(HoldReason),
}
type Result<T> = std::result::Result<T, Fault>;
struct Entry {
    owner: Owner,
    class: Class,
    phase: Phase,
    number: u64,
    effect: bool,
    admitted: bool,
    window: bool,
    requires: HashSet<Step>,
    restoring: bool,
    recovery_step: bool,
    candidate: bool,
}
impl Entry {
    fn step(&self) -> Step {
        Step {
            key: self.owner.key,
            number: self.number,
        }
    }
}

pub struct OperationGate {
    binding: Binding,
    entries: HashMap<OperationId, Entry>,
    run: u64,
    decisions: HashSet<DecisionKey>,
    closed: HashSet<DecisionKey>,
    readiness: HashMap<Condition, (bool, u64)>,
    fenced: bool,
    detached: bool,
    stopping: Option<RunKey>,
}
impl OperationGate {
    pub fn new(binding: Binding) -> Self {
        Self {
            binding,
            entries: HashMap::new(),
            run: 0,
            decisions: HashSet::new(),
            closed: HashSet::new(),
            readiness: HashMap::new(),
            fenced: false,
            detached: false,
            stopping: None,
        }
    }
    pub fn fence(&mut self) {
        self.fenced = true;
    }
    pub fn fenced(&self) -> bool {
        self.fenced
    }
    pub fn stopping(&self) -> bool {
        self.stopping.is_some()
    }
    pub fn lookup(&self, id: OperationId) -> Option<Attempt> {
        self.entries.get(&id).map(|e| e.owner.key)
    }
    pub fn owner(&self, key: Attempt) -> Option<Owner> {
        self.entries
            .get(&key.operation)
            .map(|e| e.owner)
            .filter(|o| o.key == key)
    }
    fn check(&self, owner: Owner) -> Result<&Entry> {
        self.entries
            .get(&owner.key.operation)
            .filter(|e| e.owner == owner)
            .ok_or(Fault::Stale)
    }
    fn entry(&mut self, owner: Owner) -> Result<&mut Entry> {
        self.entries
            .get_mut(&owner.key.operation)
            .filter(|e| e.owner == owner)
            .ok_or(Fault::Stale)
    }
    pub fn phase(&self, owner: Owner) -> Result<Phase> {
        Ok(self.check(owner)?.phase)
    }
    pub fn possible_effect(&self, owner: Owner) -> Result<bool> {
        Ok(self.check(owner)?.effect)
    }
    pub fn current_step(&self, owner: Owner) -> Result<Step> {
        Ok(self.check(owner)?.step())
    }
    pub fn class(&self, owner: Owner) -> Result<&Class> {
        Ok(&self.check(owner)?.class)
    }
    pub fn foreground(&self) -> Option<Attempt> {
        self.entries
            .values()
            .find(|e| matches!(e.class, Class::Foreground | Class::Compaction))
            .map(|e| e.owner.key)
    }
    pub fn pending(&self) -> impl Iterator<Item = Attempt> + '_ {
        self.entries.values().map(|entry| entry.owner.key)
    }
    pub fn decisions(&self) -> impl Iterator<Item = &DecisionKey> {
        self.decisions.iter()
    }
    pub fn revision(&self, c: Condition) -> u64 {
        self.readiness.get(&c).map_or(0, |v| v.1)
    }
    pub fn readiness(&mut self, key: Attempt, c: Condition, ready: bool) -> Result<Option<u64>> {
        if Some(key) != self.foreground() {
            return Err(Fault::Stale);
        }
        let state = self.readiness.entry(c).or_insert((false, 0));
        if state.0 == ready {
            return Ok(None);
        }
        *state = (ready, state.1.checked_add(1).ok_or(Fault::Exhausted)?);
        Ok(Some(state.1))
    }
    pub fn admit(&mut self, key: Attempt) -> Result<()> {
        let owner = self.owner(key).ok_or(Fault::Stale)?;
        if Some(key) != self.foreground() || !self.possible_effect(owner)? {
            return Err(Fault::Invalid);
        }
        self.entry(owner)?.admitted = true;
        Ok(())
    }
    pub fn binding(&self) -> Binding {
        self.binding
    }
    pub fn open_decision(&mut self, key: DecisionKey) -> Result<()> {
        let owned = if key.kind == DecisionKind::BackgroundTool {
            key.owner == DecisionKey::background_tool(self.binding, String::new()).owner
        } else {
            self.owner(key.owner).is_some() && self.stopping.is_none()
        };
        if !owned
            || self.decisions.len() >= 64
            || self.closed.len() >= 4096
            || self.closed.contains(&key)
            || !self.decisions.insert(key)
        {
            return Err(Fault::Invalid);
        }
        Ok(())
    }
    pub fn close_decision(&mut self, key: &DecisionKey) {
        if self.decisions.remove(key) {
            self.closed.insert(key.clone());
        }
    }
    pub fn selection_window(&mut self, owner: Owner, open: bool) -> Result<()> {
        if open && self.stopping.is_some() {
            return Err(Fault::Stale);
        }
        let e = self.entry(owner)?;
        if e.class != Class::Compaction || open && (!e.restoring || e.candidate || e.recovery_step)
        {
            return Err(Fault::Invalid);
        }
        e.window = open;
        Ok(())
    }
    pub fn reserve(&mut self, id: OperationId, target: Target, class: Class) -> Result<Owner> {
        use Class::*;
        let busy = Fault::Conflict(HoldReason::Busy);
        if self.fenced || self.entries.contains_key(&id) {
            return Err(Fault::Invalid);
        }
        let fg = self.foreground();
        let mut run = match target {
            Target::BindingOnly => None,
            Target::Run(r) if fg.is_some_and(|k| k.run == Some(r)) => Some(r),
            Target::Prompt(p) if class == Stop && fg.is_some_and(|k| k.operation == p) => {
                fg.and_then(|k| k.run)
            }
            _ => return Err(Fault::Conflict(HoldReason::NoForeground)),
        };
        let any = |f: fn(&Class) -> bool| self.entries.values().any(|e| f(&e.class));
        if class != Snapshot && !class.background_answer() && self.stopping.is_some() {
            return Err(Fault::Conflict(HoldReason::Stopping));
        }
        if !matches!(class, Stop | Answer(_) | Snapshot)
            && self.entries.values().any(|e| e.phase == Phase::Held)
        {
            return Err(Fault::Conflict(HoldReason::Recovery));
        }
        if class != Stop && self.entries.len() >= 72 {
            return Err(Fault::Conflict(HoldReason::Overload));
        }
        if self.detached && !matches!(class, Stop | Query | Snapshot | IndependentRead | Answer(_))
        {
            return Err(Fault::Conflict(HoldReason::Recovery));
        }
        match &class {
            Stop => {
                let r = run.ok_or(Fault::Conflict(HoldReason::NoForeground))?;
                self.stopping = Some(r);
                if let Some(key) = fg {
                    self.entries.get_mut(&key.operation).unwrap().window = false;
                }
                self.decisions
                    .retain(|key| key.kind == DecisionKind::BackgroundTool);
            }
            Steer => {
                let key = fg
                    .filter(|k| run.is_some() && k.run == run)
                    .ok_or(Fault::Conflict(HoldReason::NoForeground))?;
                let parent = &self.entries[&key.operation];
                if !parent.admitted
                    || parent.class != Foreground
                    || parent.candidate
                    || !self
                        .readiness
                        .get(&Condition::Steering)
                        .is_some_and(|v| v.0)
                {
                    return Err(Fault::Conflict(HoldReason::NotReady(Condition::Steering)));
                }
                if any(|c| matches!(c, Steer | Withdraw(_))) {
                    return Err(busy);
                }
            }
            Withdraw(parent) => {
                if run.is_none()
                    || !self
                        .entries
                        .get(parent)
                        .is_some_and(|e| e.class == Steer && e.owner.key.run == run)
                    || any(|c| matches!(c, Withdraw(_)))
                {
                    return Err(Fault::Stale);
                }
            }
            Answer(d) => {
                if d.owner.run != run
                    || self
                        .entries
                        .get(&d.owner.operation)
                        .is_some_and(|e| e.owner.key == d.owner && e.phase == Phase::Held)
                    || !self.decisions.contains(d)
                    || self.entries.values().any(|e| e.class == class)
                {
                    return Err(Fault::Stale);
                }
            }
            Selection(parent) => {
                if run.is_none()
                    || !self
                        .entries
                        .get(parent)
                        .is_some_and(|e| e.window && e.owner.key.run == run)
                    || any(|c| matches!(c, Selection(_)))
                {
                    return Err(busy);
                }
            }
            Snapshot if run.is_some() => return Err(Fault::Stale),
            Snapshot => {}
            IndependentRead if !any(|c| matches!(c, Mutation | Compaction | Selection(_))) => {}
            Private if !any(|c| matches!(c, Private | Mutation | Compaction | Selection(_))) => {}
            Foreground | Mutation | Query | Compaction | IndependentRead | Private => {
                if any(|c| matches!(c, Mutation | Compaction | Selection(_))) {
                    return Err(Fault::Conflict(HoldReason::RouteBusy));
                }
                if run.is_some() || any(|c| !matches!(c, Snapshot) && !c.background_answer()) {
                    return Err(busy);
                }
                if matches!(class, Foreground | Compaction) {
                    self.run = self.run.checked_add(1).ok_or(Fault::Exhausted)?;
                    run = Some(RunKey(self.run));
                    self.readiness.clear();
                }
            }
        }
        let owner = Owner {
            key: Attempt {
                binding: self.binding,
                operation: id,
                run,
            },
            generation: 0,
        };
        self.entries.insert(
            id,
            Entry {
                owner,
                class,
                phase: Phase::Reserved,
                number: 0,
                effect: false,
                admitted: false,
                window: false,
                requires: HashSet::new(),
                restoring: false,
                recovery_step: false,
                candidate: false,
            },
        );
        Ok(owner)
    }
    /// The native peer already started this run. Step zero is an observation,
    /// never a queued frame or an acknowledgement of a host submission.
    pub fn observe_run(&mut self, id: OperationId) -> Result<Owner> {
        let owner = self.reserve(id, Target::BindingOnly, Class::Foreground)?;
        let entry = self.entry(owner)?;
        entry.admitted = true;
        entry.effect = true;
        entry.phase = Phase::Proven;
        Ok(owner)
    }
    pub fn restoration(&mut self, owner: Owner, required: bool) -> Result<()> {
        if required && self.stopping.is_some() {
            return Err(Fault::Stale);
        }
        let e = self.entry(owner)?;
        if !matches!(
            e.class,
            Class::Mutation | Class::Compaction | Class::Selection(_)
        ) || (!required && e.phase != Phase::Proven)
        {
            return Err(Fault::Invalid);
        }
        e.restoring = required;
        Ok(())
    }
    /// A denied, unwritten continuation may leave a previously proven selection
    /// step in effect. Only its still-restoring compaction can take over.
    pub fn yield_selection_restoration(&mut self, owner: Owner) -> Result<bool> {
        let e = self.check(owner)?;
        let Class::Selection(parent) = e.class else {
            return Ok(false);
        };
        if self.fenced
            || !e.restoring
            || !e.effect
            || !matches!(e.phase, Phase::Queued | Phase::Proven)
        {
            return Ok(false);
        }
        let Some(parent) = self.entries.get_mut(&parent).filter(|p| {
            p.class == Class::Compaction
                && p.owner.key.run == owner.key.run
                && p.restoring
                && !p.candidate
                && p.phase != Phase::Held
        }) else {
            return Ok(false);
        };
        parent.window = false;
        self.retire(owner)?;
        Ok(true)
    }
    pub fn queue(&mut self, owner: Owner) -> Result<Step> {
        self.queue_step(owner, false)
    }
    pub fn queue_recovery(&mut self, owner: Owner) -> Result<Step> {
        self.queue_step(owner, true)
    }
    fn queue_step(&mut self, owner: Owner, recovery: bool) -> Result<Step> {
        self.writable(owner, recovery)?;
        let e = self.entry(owner)?;
        if !matches!(e.phase, Phase::Reserved | Phase::Proven) {
            return Err(Fault::Invalid);
        }
        e.number = e.number.checked_add(1).ok_or(Fault::Exhausted)?;
        e.phase = Phase::Queued;
        e.recovery_step = recovery;
        Ok(e.step())
    }
    fn writable(&self, owner: Owner, recovery: bool) -> Result<()> {
        let e = self.check(owner)?;
        if recovery
            && (!e.restoring
                || !e.effect
                || !e.requires.is_empty()
                || e.window
                || !matches!(e.class, Class::Compaction | Class::Mutation)
                || self.stopping.is_some_and(|r| Some(r) != owner.key.run)
                || self.has_selection(owner))
        {
            return Err(Fault::Stale);
        }
        if self.fenced
            || e.class == Class::Snapshot
            || !recovery
                && (self.stopping.is_some()
                    && e.class != Class::Stop
                    && !e.class.background_answer()
                    || e.candidate)
            || e.class == Class::Stop && self.foreground().and_then(|k| k.run) != owner.key.run
        {
            return Err(Fault::Stale);
        }
        match &e.class {
            Class::Steer
                if self
                    .foreground()
                    .and_then(|k| self.entries.get(&k.operation))
                    .is_none_or(|e| {
                        e.candidate || !e.admitted || e.owner.key.run != owner.key.run
                    })
                    || !self
                        .readiness
                        .get(&Condition::Steering)
                        .is_some_and(|s| s.0) =>
            {
                Err(Fault::Stale)
            }
            Class::Answer(key) if !self.decisions.contains(key) => Err(Fault::Stale),
            Class::Withdraw(id)
                if !self
                    .entries
                    .get(id)
                    .is_some_and(|p| p.class == Class::Steer && p.effect) =>
            {
                Err(Fault::Stale)
            }
            _ => Ok(()),
        }
    }
    pub fn can_commit(&self, step: Step) -> Result<Owner> {
        let o = self.owner(step.key).ok_or(Fault::Stale)?;
        let e = self.check(o)?;
        self.writable(o, e.recovery_step)?;
        if e.phase != Phase::Queued || e.step() != step {
            return Err(Fault::Stale);
        }
        Ok(o)
    }
    pub fn commit(&mut self, step: Step) -> Result<()> {
        let owner = self.can_commit(step)?;
        let e = self.entry(owner)?;
        e.phase = Phase::Committed;
        e.effect = true;
        Ok(())
    }
    pub fn prove(&mut self, step: Step) -> Result<()> {
        let owner = self.owner(step.key).ok_or(Fault::Stale)?;
        let e = self.entry(owner)?;
        if e.step() != step || e.phase != Phase::Committed {
            return Err(Fault::Stale);
        }
        e.phase = Phase::Proven;
        e.recovery_step = false;
        for entry in self.entries.values_mut() {
            entry.requires.remove(&step);
        }
        Ok(())
    }
    pub fn transfer(&mut self, owner: Owner) -> Result<Owner> {
        let e = self.entry(owner)?;
        e.owner.generation = e.owner.generation.checked_add(1).ok_or(Fault::Exhausted)?;
        Ok(e.owner)
    }
    pub fn hold(&mut self, owner: Owner) -> Result<()> {
        self.entry(owner)?.phase = Phase::Held;
        Ok(())
    }
    /// Only the enclosing run can depend on its linked receipts. No back edges.
    pub fn candidate(
        &mut self,
        owner: Owner,
        settlement: Settlement,
        needs: &[Step],
    ) -> Result<()> {
        if Some(owner.key) != self.foreground()
            || !matches!(
                settlement,
                Settlement::Run | Settlement::LocalInput | Settlement::CancelledBeforeAdmission
            )
            || self.check(owner)?.candidate
        {
            return Err(Fault::Invalid);
        }
        for &s in needs {
            let e = self.check(self.owner(s.key).ok_or(Fault::Stale)?)?;
            if s.key.run != owner.key.run || e.step() != s || e.phase != Phase::Committed {
                return Err(Fault::Invalid);
            }
        }
        let e = self.entry(owner)?;
        e.window = false;
        e.candidate = true;
        e.requires.extend(needs.iter().copied());
        Ok(())
    }
    fn has_selection(&self, owner: Owner) -> bool {
        self.entries
            .values()
            .any(|other| matches!(other.class, Class::Selection(id) if id == owner.key.operation))
    }
    pub fn recovery_ready(&self, owner: Owner) -> Result<bool> {
        let e = self.check(owner)?;
        Ok(e.restoring
            && e.requires.is_empty()
            && !e.window
            && !self.has_selection(owner)
            && e.phase == Phase::Proven)
    }
    pub fn ready(&self, owner: Owner) -> Result<bool> {
        let e = self.check(owner)?;
        Ok(e.requires.is_empty()
            && !e.restoring
            && !e.window
            && (!matches!(e.class, Class::Foreground | Class::Compaction) || e.candidate)
            && !self.has_selection(owner))
    }
    /// A correlated negative native reply, not an admission, non-write or run end.
    pub fn rejected_before_admission(&mut self, step: Step) -> Result<Owner> {
        let owner = self.owner(step.key).ok_or(Fault::Stale)?;
        let e = self.check(owner)?;
        if self.foreground() != Some(step.key)
            || e.admitted
            || e.candidate
            || e.restoring
            || e.window
            || e.phase != Phase::Committed
            || e.step() != step
            || self.decisions.iter().any(|d| d.owner == step.key)
            || self.entries.values().any(
                |other| matches!(other.class, Class::Selection(id) if id == step.key.operation),
            )
        {
            return Err(Fault::Invalid);
        }
        self.retire(owner)?;
        Ok(owner)
    }
    /// Retire the foreground identity without claiming run settlement. The hold lasts
    /// for the binding lifetime, including after any late tool observations.
    pub fn detach(&mut self, owner: Owner) -> Result<()> {
        let e = self.check(owner)?;
        if e.class != Class::Foreground
            || e.phase != Phase::Proven
            || e.candidate
            || e.restoring
            || !e.requires.is_empty()
        {
            return Err(Fault::Invalid);
        }
        self.detached = true;
        self.retire(owner)
    }
    /// A response to a reverse call has no native ACK. Close just the decision.
    pub fn reply_written(&mut self, step: Step) -> Result<()> {
        let owner = self.owner(step.key).ok_or(Fault::Stale)?;
        let e = self.check(owner)?;
        if !matches!(e.class, Class::Answer(_)) || e.phase != Phase::Committed || step != e.step() {
            return Err(Fault::Invalid);
        }
        self.prove(step)?;
        self.retire(owner)
    }
    /// Retire only the expired steer, without proving its effect or releasing dependent receipts.
    pub fn abandon_steer(&mut self, owner: Owner, step: Step) -> Result<()> {
        let e = self.check(owner)?;
        if e.class != Class::Steer
            || e.step() != step
            || !e.effect
            || !matches!(e.phase, Phase::Committed | Phase::Proven)
            || !self.ready(owner)?
            || self.foreground().and_then(|key| key.run) != step.key.run
            || self
                .entries
                .values()
                .any(|other| other.requires.contains(&step))
        {
            return Err(Fault::Invalid);
        }
        self.retire(owner)
    }
    /// Forget a read without proving its step or releasing any dependent write.
    pub fn abandon_read(&mut self, owner: Owner) -> Result<()> {
        let e = self.check(owner)?;
        if !matches!(e.class, Class::Query | Class::IndependentRead)
            || self
                .entries
                .values()
                .any(|entry| entry.requires.contains(&e.step()))
            || self.decisions.iter().any(|key| key.owner == owner.key)
        {
            return Err(Fault::Invalid);
        }
        self.retire(owner)
    }
    pub fn release(&mut self, owner: Owner, non_write: bool) -> Result<()> {
        let e = self.check(owner)?;
        if non_write {
            if e.effect {
                return Err(Fault::Invalid);
            }
        } else if !self.ready(owner)?
            || matches!(e.phase, Phase::Queued | Phase::Committed | Phase::Held)
        {
            return Err(Fault::Invalid);
        }
        self.retire(owner)
    }
    fn retire(&mut self, owner: Owner) -> Result<()> {
        let e = self.check(owner)?;
        if let Class::Answer(d) = &e.class {
            if e.effect {
                self.close_decision(&d.clone());
            }
        }
        if Some(owner.key) == self.foreground() {
            self.stopping = None;
            self.readiness.clear();
        }
        self.decisions
            .retain(|d| d.owner != owner.key || d.kind == DecisionKind::BackgroundTool);
        self.closed
            .retain(|d| d.owner != owner.key || d.kind == DecisionKind::BackgroundTool);
        self.entries.remove(&owner.key.operation);
        Ok(())
    }
}
