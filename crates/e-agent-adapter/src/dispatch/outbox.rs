use super::*;
use e_runtime::{
    Lane, ObservationGap, ObservationLoad, ObservationPriority, ObservationReceipts,
    ObservationState, RuntimeEventSender, EVENT_CAPACITY,
};

/// Unsequenced facts for one ledger change. Publication and the checkpoint
/// advance together; only the runtime keeps the committed suffix.
#[derive(Default)]
pub(super) struct Outbox {
    facts: Vec<Projection>,
    credits: HashSet<OperationId>,
    stop_credit: Option<OperationId>,
    bytes: usize,
    receipts: Vec<OperationId>,
    owners: HashSet<Attempt>,
    pub required_receipt: Option<Attempt>,
    missing: HashSet<Attempt>,
    stop: bool,
    pub cancellation: Option<Attempt>,
    pub gap: Option<ObservationGap>,
}
impl Outbox {
    pub fn missing(&self) -> bool {
        !self.missing.is_empty()
    }
    pub fn blocks(&self, key: Attempt, class: &Class) -> bool {
        if self.missing.is_empty() {
            return false;
        }
        match class {
            Class::Stop | Class::Answer(_) | Class::Snapshot => false,
            Class::Query | Class::IndependentRead | Class::Private => self.missing.contains(&key),
            _ => key.run.is_none() || self.missing.iter().any(|owner| owner.run == key.run),
        }
    }
    pub fn room<P: Protocol>(&self, lane: Lane, load: ObservationLoad) -> bool {
        let first = match lane {
            Lane::Ordinary => ObservationPriority::Decision,
            Lane::Control => ObservationPriority::Receipt,
            Lane::Stop => return true,
        };
        // Reserve a full-sized disposition for this operation and an independent Stop.
        load.can_reserve(first, self.credits.len() + 2, P::MAX_RECEIPT)
    }
    pub fn reserve(&mut self, operation: OperationId, lane: Lane) -> Result<()> {
        if lane == Lane::Stop && self.stop_credit.is_none() {
            self.stop_credit = Some(operation);
        }
        if !self.credits.insert(operation) {
            return Err(uncertain());
        }
        Ok(())
    }
    pub fn push<P: Protocol>(
        &mut self,
        mut facts: Vec<Projection>,
        terminal: &[OperationId],
    ) -> Result<()> {
        for projection in &facts {
            match projection.fact.as_evidence() {
                Some(RuntimeEventKind::Operations(_)) => return Err(uncertain()),
                Some(RuntimeEventKind::PromptCancelled { .. })
                    if projection.key != Some(self.cancellation.take().ok_or_else(uncertain)?) =>
                {
                    return Err(uncertain())
                }
                _ => {}
            }
            if let Fact::BranchOffered(offer) = &projection.fact {
                if projection.key != Some(offer.key()) || !terminal.contains(&offer.key().operation)
                {
                    return Err(uncertain());
                }
            }
        }
        for id in terminal {
            if Some(*id) == self.stop_credit {
                self.stop_credit = None;
                self.stop = true;
            }
            if !self.credits.remove(id) {
                return Err(uncertain());
            }
        }
        // Each spent credit pays for its own disposition, not another projection.
        self.receipts.extend_from_slice(terminal);
        let limit = EVENT_CAPACITY + self.receipts.len();
        // Readiness follows the receipts. Once that exact run has retired,
        // its revisions must not crowd out the end or a large final message.
        if let Some(key) = self
            .required_receipt
            .filter(|key| terminal.is_empty() && self.receipts.contains(&key.operation))
        {
            let remaining = P::MAX_RECEIPT
                .saturating_mul(limit)
                .saturating_sub(self.bytes);
            if self.facts.len() + facts.len() > limit
                || P::MAX_RECEIPT.saturating_mul(facts.len()) > remaining
            {
                let before = facts.len();
                facts.retain(|p| {
                    p.key != Some(key) || !matches!(p.fact, Fact::ReadinessChanged { .. })
                });
                if before != facts.len() {
                    self.gap.get_or_insert(ObservationGap::Display);
                }
            }
        }
        if self.facts.len() + facts.len() > limit {
            self.facts.retain(|p| {
                !budget::optional(&p.fact)
                    || p.key.is_some_and(|k| self.receipts.contains(&k.operation))
            });
            if terminal.is_empty() {
                facts.retain(|p| !budget::optional(&p.fact));
            }
            self.gap.get_or_insert(ObservationGap::Display);
        }
        self.owners.extend(
            facts
                .iter()
                .filter(|p| !terminal.is_empty() || !budget::optional(&p.fact))
                .filter_map(|p| p.key),
        );
        if self.gap == Some(ObservationGap::Evidence) {
            return Ok(());
        }
        let start = self.facts.len();
        self.facts.append(&mut facts);
        match budget::prepare::<P>(&mut self.facts, start, limit, &mut self.gap) {
            Ok(bytes) if terminal.is_empty() || self.facts.len() > start => {
                self.bytes = self.bytes.saturating_add(bytes)
            }
            _ => self.gap = Some(ObservationGap::Evidence),
        }
        Ok(())
    }
    pub fn discard(&mut self) {
        self.facts.clear();
        self.receipts.clear();
        self.owners.clear();
        self.required_receipt = None;
        self.stop = false;
        self.bytes = 0;
        self.cancellation = None;
        self.gap = None;
    }
    pub fn commit<P: Protocol>(
        &mut self,
        events: &RuntimeEventSender,
        gate: &OperationGate,
    ) -> Option<ObservationGap> {
        let state = ObservationState {
            foreground: gate.foreground(),
            pending: gate.pending().collect(),
            decisions: gate.decisions().cloned().collect(),
        };
        let foreground = state.foreground;
        let reserve_stop = foreground.is_some() && !gate.stopping();
        let gap = self.publish::<P>(events, state, reserve_stop);
        if gap == Some(ObservationGap::Evidence) {
            // A lost side receipt holds its run, not its successor. Losing the
            // run's own end or a binding mutation leaves the dependency unresolved.
            self.missing.extend(self.required_receipt);
            for key in &self.owners {
                if let Some(parent) = foreground.filter(|k| k.run == key.run && k.run.is_some()) {
                    self.missing.insert(parent);
                } else if gate.owner(*key).is_some() {
                    self.missing.insert(*key);
                }
            }
        } else if !self.receipts.is_empty() {
            // An uncertain refusal spends a receipt but leaves its owner in the gate.
            self.missing.retain(|key| {
                !self.receipts.contains(&key.operation)
                    || !self.owners.contains(key)
                    || gate.owner(*key).is_some()
            });
        }
        self.discard();
        gap
    }
    fn publish<P: Protocol>(
        &mut self,
        events: &RuntimeEventSender,
        state: ObservationState,
        reserve_stop: bool,
    ) -> Option<ObservationGap> {
        use ObservationPriority::*;
        let mut facts = std::mem::take(&mut self.facts);
        let mut gap = self.gap;
        let priority = if self.stop {
            Stop
        } else if !self.receipts.is_empty() {
            Receipt
        } else if facts.iter().any(|p| budget::essential(&p.fact)) {
            Decision
        } else if facts.iter().all(|p| budget::optional(&p.fact)) {
            Display
        } else {
            Evidence
        };
        let bytes = self.bytes;
        if gap == Some(ObservationGap::Evidence) {
            events.omit_observation(state, facts.iter().find_map(|p| p.key));
            return gap;
        }
        if matches!(priority, Evidence | Decision)
            && events.observation_load().count >= EVENT_CAPACITY / 4
        {
            let before = facts.len();
            facts.retain(|p| !budget::optional(&p.fact));
            if before != facts.len() {
                gap.get_or_insert(ObservationGap::Display);
            }
        }
        let aggregate = P::MAX_RECEIPT.saturating_mul(EVENT_CAPACITY + self.receipts.len());
        if bytes > aggregate {
            events.omit_observation(state, facts.iter().find_map(|p| p.key));
            gap = Some(ObservationGap::Evidence);
        } else if !events.commit_observation(
            facts,
            bytes,
            priority,
            state,
            ObservationReceipts {
                issued: &self.receipts,
                outstanding: self.credits.len() + usize::from(reserve_stop),
                max_bytes: P::MAX_RECEIPT,
            },
            gap.is_some(),
        ) {
            gap = Some(if matches!(priority, Display | Evidence) {
                ObservationGap::Display
            } else {
                ObservationGap::Evidence
            });
        }
        gap
    }
}
