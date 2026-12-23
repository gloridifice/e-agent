use super::*;
use e_runtime::{Lane, EVENT_CAPACITY};

pub(super) struct Outbox {
    batches: VecDeque<(Batch, usize)>,
    sequence: u64,
    bytes: usize,
    count: usize,
    credits: HashSet<OperationId>,
    stop_credit: Option<OperationId>,
    stop_batch: Option<u64>,
    pub sealed: bool,
    pub cancellation: Option<Attempt>,
}
impl Outbox {
    pub fn new() -> Self {
        Self {
            batches: VecDeque::new(),
            sequence: 0,
            bytes: 0,
            count: 0,
            credits: HashSet::new(),
            stop_credit: None,
            stop_batch: None,
            sealed: false,
            cancellation: None,
        }
    }
    pub fn room<P: Protocol>(&self, lane: Lane) -> bool {
        let margin = match lane {
            Lane::Ordinary => e_runtime::CONTROL_CAPACITY + 1,
            Lane::Control => 1,
            Lane::Stop => return self.fits::<P>(self.count, self.bytes, self.credits.len() + 1),
        };
        self.fits::<P>(
            self.count + 1,
            self.bytes.saturating_add(P::MAX_RECEIPT),
            self.credits.len() + margin + 1,
        )
    }
    fn fits<P: Protocol>(&self, count: usize, bytes: usize, reserved: usize) -> bool {
        !self.sealed
            && count + reserved <= EVENT_CAPACITY
            && bytes.saturating_add(reserved.saturating_mul(P::MAX_RECEIPT))
                <= P::MAX_RECEIPT.saturating_mul(EVENT_CAPACITY)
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
        facts: Vec<Projection>,
        terminal: &[OperationId],
    ) -> Result<()> {
        if facts.is_empty() {
            return Ok(());
        }
        let mut bytes = 0usize;
        for projection in &facts {
            match projection.fact.as_evidence() {
                Some(RuntimeEventKind::Operations(_)) => return Err(uncertain()),
                Some(RuntimeEventKind::PromptCancelled { .. }) => {
                    let key = self.cancellation.take().ok_or_else(uncertain)?;
                    if projection.key != Some(key) {
                        return Err(uncertain());
                    }
                }
                _ => {}
            }
            let mut n = P::bytes(&projection.fact).max(size_of::<Projection>());
            if let Fact::BranchOffered(offer) = &projection.fact {
                if projection.key != Some(offer.key()) || !terminal.contains(&offer.key().operation)
                {
                    return Err(uncertain());
                }
                n = n.max(size_of::<Projection>().saturating_add(offer.payload_bytes()));
            }
            if n > P::MAX_RECEIPT {
                return Err(uncertain());
            }
            bytes = bytes.checked_add(n).ok_or_else(uncertain)?;
        }
        for id in terminal {
            if Some(*id) == self.stop_credit {
                self.stop_credit = None;
                self.stop_batch = Some(self.sequence.checked_add(1).ok_or_else(uncertain)?);
            }
            if !self.credits.remove(id) {
                return Err(uncertain());
            }
        }
        if !self.fits::<P>(
            self.count + facts.len(),
            self.bytes.saturating_add(bytes),
            self.credits.len()
                + usize::from(self.stop_credit.is_none() && self.stop_batch.is_none()),
        ) {
            return Err(uncertain());
        }
        self.sequence = self.sequence.checked_add(1).ok_or_else(uncertain)?;
        self.count += facts.len();
        self.bytes += bytes;
        self.batches.push_back((
            Batch {
                sequence: self.sequence,
                facts,
            },
            bytes,
        ));
        Ok(())
    }
    pub fn checkpoint(&self) -> usize {
        self.batches.len()
    }
    /// A single binding transition is indivisible at the runtime boundary.
    pub fn combine(&mut self, start: usize) -> Result<()> {
        if self.batches.len() <= start + 1 {
            return Ok(());
        }
        let mut tail = self.batches.split_off(start);
        let (mut batch, mut bytes) = tail.pop_front().ok_or_else(uncertain)?;
        for (next, n) in tail {
            batch.facts.extend(next.facts);
            bytes += n;
        }
        if self.stop_batch.is_some_and(|s| s > batch.sequence) {
            self.stop_batch = Some(batch.sequence);
        }
        self.sequence = batch.sequence;
        self.batches.push_back((batch, bytes));
        Ok(())
    }
    pub fn discard_tail(&mut self, start: usize) {
        while self.batches.len() > start {
            let _ = self.batches.pop_back();
        }
    }
    pub fn pop(&mut self) -> Option<Batch> {
        let (batch, bytes) = self.batches.pop_front()?;
        if self.stop_batch == Some(batch.sequence) {
            self.stop_batch = None;
        }
        self.bytes -= bytes;
        self.count -= batch.facts.len();
        Some(batch)
    }
}
