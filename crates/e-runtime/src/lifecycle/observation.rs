use super::*;
use crate::operation::{Attempt, Batch, DecisionKey, Fact, Projection, Refusal};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::sync::Notify;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ObservationLink {
    #[default]
    Connected,
    Recovering {
        episode: u64,
        attempt: u8,
        limit: u8,
    },
    Restored,
    Exited,
    Stopped,
    CleanupUnconfirmed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObservationGap {
    Record,
    Display,
    Evidence,
    Operation,
    Writer,
    Quarantined,
}

/// Local, payload-free diagnostics. Neither a receipt nor authority to act.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ObservationHealth {
    pub link: ObservationLink,
    pub gap: Option<ObservationGap>,
    pub warnings: u64,
    pub missing_evidence: bool,
    pub write_closed: bool,
    pub quarantined: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObservationCursor {
    pub binding: Binding,
    pub generation: u64,
    /// Includes startup and exit events, not just operation batches.
    pub sequence: u64,
    pub batch_sequence: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ObservationState {
    pub foreground: Option<Attempt>,
    pub pending: Vec<Attempt>,
    pub decisions: Vec<DecisionKey>,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ObservationDisposition {
    Refused,
    Uncertain,
    Written,
    Detached,
    Reported,
}

/// A snapshot of the worker at `through`, not a list of commands to execute.
/// The complete unacknowledged suffix after `applied` is retained in order.
#[derive(Clone, Debug)]
pub struct ObservationCheckpoint {
    pub applied: ObservationCursor,
    pub through: u64,
    pub batch_sequence: u64,
    pub state: ObservationState,
    /// Correlation hints only; the exact receipt in the ordered suffix is authoritative.
    pub last_receipts: Vec<(Attempt, ObservationDisposition)>,
    pub missing: Option<Attempt>,
    pub omissions: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservationError {
    Stale,
    Unacknowledged,
}

impl fmt::Display for ObservationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Stale => "Stale worker observation",
            Self::Unacknowledged => "Apply and acknowledge the current worker transition first",
        })
    }
}
impl std::error::Error for ObservationError {}

#[derive(Debug)]
pub struct ObservedEvent {
    pub sequence: u64,
    /// Dispatcher retention charge for this transition, zero for startup events.
    pub retained_bytes: usize,
    pub event: RuntimeEvent,
}

pub struct Observation {
    journal: Arc<Journal>,
    generation: u64,
    delivered: Option<u64>,
}

impl Observation {
    pub fn checkpoint(&self) -> Result<ObservationCheckpoint, ObservationError> {
        let s = self.journal.lock();
        s.check(self.generation)?;
        Ok(s.checkpoint.clone())
    }

    pub async fn recv(&mut self) -> Result<Option<ObservedEvent>, ObservationError> {
        if self.delivered.is_some() {
            return Err(ObservationError::Unacknowledged);
        }
        loop {
            let wake = self.journal.ready.notified();
            tokio::pin!(wake);
            wake.as_mut().enable();
            {
                let mut s = self.journal.lock();
                s.check(self.generation)?;
                if let Some(entry) = s.events.front_mut() {
                    self.delivered = Some(entry.sequence);
                    entry.deliveries = entry.deliveries.saturating_add(1);
                    return Ok(Some(ObservedEvent {
                        sequence: entry.sequence,
                        retained_bytes: entry.charge.map_or(0, |(_, _, bytes)| bytes),
                        event: entry.event.clone(),
                    }));
                }
                if s.closed {
                    return Ok(None);
                }
            }
            wake.await;
        }
    }

    pub fn ack(&mut self, sequence: u64) -> Result<ObservationCursor, ObservationError> {
        let mut s = self.journal.lock();
        s.check(self.generation)?;
        if self.delivered != Some(sequence)
            || s.events.front().map(|e| e.sequence) != Some(sequence)
        {
            return Err(ObservationError::Stale);
        }
        s.pop();
        self.delivered = None;
        let cursor = s.checkpoint.applied;
        drop(s);
        self.journal.space.notify_waiters();
        self.journal.space.notify_one();
        Ok(cursor)
    }
}

impl Drop for Observation {
    fn drop(&mut self) {
        let mut s = self.journal.lock();
        if s.check(self.generation).is_ok() {
            s.attached = false;
        }
        drop(s);
        self.journal.ready.notify_waiters();
    }
}

const MIB: usize = 1024 * 1024;
const JOURNAL_BYTES: usize = 128 * MIB;
const SETTLEMENT_BYTES: usize = 32 * MIB;

#[derive(Clone, Copy, Default)]
pub struct ObservationLoad {
    pub count: usize,
    bytes: usize,
}

impl ObservationLoad {
    pub fn can_reserve(self, first: ObservationPriority, slots: usize, max_bytes: usize) -> bool {
        // Admission itself may publish a reservation or an immediate refusal.
        let (count, bytes) = first.limits();
        self.count.saturating_add(slots) <= count
            && self.bytes.saturating_add(max_bytes) <= bytes
            && self.fits(slots, max_bytes, false)
    }

    fn fits(self, slots: usize, max_bytes: usize, settlement: bool) -> bool {
        let (count, bytes) = if settlement {
            (2 * EVENT_CAPACITY, JOURNAL_BYTES + SETTLEMENT_BYTES)
        } else {
            (EVENT_CAPACITY, JOURNAL_BYTES)
        };
        self.count.saturating_add(slots) <= count
            && self.bytes.saturating_add(slots.saturating_mul(max_bytes)) <= bytes
    }
}

pub struct ObservationReceipts<'a> {
    pub issued: &'a [OperationId],
    pub outstanding: usize,
    pub max_bytes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ObservationPriority {
    Display,
    Evidence,
    Decision,
    Receipt,
    Stop,
}

impl ObservationPriority {
    fn limits(self) -> (usize, usize) {
        match self {
            Self::Display => (EVENT_CAPACITY / 4, 16 * MIB),
            Self::Evidence => (EVENT_CAPACITY * 3 / 8, 32 * MIB),
            Self::Decision => (
                EVENT_CAPACITY - COMMAND_CAPACITY - 2 * crate::CONTROL_CAPACITY,
                64 * MIB,
            ),
            Self::Receipt => (EVENT_CAPACITY - crate::CONTROL_CAPACITY, 96 * MIB),
            Self::Stop => (EVENT_CAPACITY, JOURNAL_BYTES),
        }
    }
}

struct Entry {
    sequence: u64,
    event: RuntimeEvent,
    charge: Option<(ObservationPriority, usize, usize)>,
    deliveries: u8,
}

struct State {
    checkpoint: ObservationCheckpoint,
    events: VecDeque<Entry>,
    attached: bool,
    closed: bool,
    startup: usize,
    load: ObservationLoad,
}

impl State {
    fn check(&self, generation: u64) -> Result<(), ObservationError> {
        if self.attached && self.checkpoint.applied.generation == generation {
            Ok(())
        } else {
            Err(ObservationError::Stale)
        }
    }

    fn push(&mut self, event: RuntimeEvent, charge: Option<(ObservationPriority, usize, usize)>) {
        self.checkpoint.through += 1;
        if let RuntimeEventKind::Operations(batch) = &event.kind {
            self.checkpoint.batch_sequence = batch.sequence;
        }
        if let Some((_, count, bytes)) = charge {
            self.load.count += count;
            self.load.bytes += bytes;
        } else {
            self.startup += 1;
        }
        self.events.push_back(Entry {
            sequence: self.checkpoint.through,
            event,
            charge,
            deliveries: 0,
        });
    }

    fn pop(&mut self) -> Option<RuntimeEvent> {
        let entry = self.events.pop_front()?;
        self.checkpoint.applied.sequence = entry.sequence;
        if let RuntimeEventKind::Operations(batch) = &entry.event.kind {
            self.checkpoint.applied.batch_sequence = batch.sequence;
        }
        if let Some((_, count, bytes)) = entry.charge {
            self.load.count -= count;
            self.load.bytes -= bytes;
        } else {
            self.startup -= 1;
        }
        Some(entry.event)
    }
}

pub(super) struct Journal {
    data: Mutex<State>,
    ready: Notify,
    space: Notify,
    pub(super) health: watch::Sender<ObservationHealth>,
}

impl Journal {
    pub(super) fn new(binding: Binding) -> Arc<Self> {
        Arc::new(Self {
            data: Mutex::new(State {
                checkpoint: ObservationCheckpoint {
                    applied: ObservationCursor {
                        binding,
                        generation: 0,
                        sequence: 0,
                        batch_sequence: 0,
                    },
                    through: 0,
                    batch_sequence: 0,
                    state: ObservationState::default(),
                    last_receipts: Vec::new(),
                    missing: None,
                    omissions: 0,
                },
                events: VecDeque::new(),
                attached: false,
                closed: false,
                startup: 0,
                load: ObservationLoad::default(),
            }),
            ready: Notify::new(),
            space: Notify::new(),
            health: watch::channel(ObservationHealth::default()).0,
        })
    }
    fn lock(&self) -> MutexGuard<'_, State> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn finish(&self, binding: Binding, result: &Result<(), RuntimeError>) {
        let mut s = self.lock();
        if let Err(error) = result {
            s.push(
                RuntimeEvent {
                    binding,
                    operation: None,
                    kind: RuntimeEventKind::Error(error.clone()),
                },
                None,
            );
        }
        s.closed = true;
        drop(s);
        self.ready.notify_waiters();
        self.space.notify_waiters();
    }
    pub(super) async fn send(&self, event: RuntimeEvent) -> Result<(), RuntimeError> {
        loop {
            let wake = self.space.notified();
            tokio::pin!(wake);
            wake.as_mut().enable();
            {
                let mut s = self.lock();
                if s.closed {
                    return Err(RuntimeError::new(
                        RuntimeErrorKind::Cancelled,
                        "Runtime closed",
                    ));
                }
                if s.startup < EVENT_CAPACITY {
                    s.push(event, None);
                    drop(s);
                    self.ready.notify_waiters();
                    return Ok(());
                }
            }
            wake.await;
        }
    }
}

impl RuntimeHandle {
    pub fn observation_health(&self) -> watch::Receiver<ObservationHealth> {
        self.events.health.subscribe()
    }

    /// Replaces only the consumer. A stale cursor cannot rewind or skip the suffix.
    pub fn observe(
        &self,
        cursor: Option<ObservationCursor>,
    ) -> Result<Observation, ObservationError> {
        let mut s = self.events.lock();
        if cursor.is_some_and(|c| c != s.checkpoint.applied) {
            return Err(ObservationError::Stale);
        }
        let generation = s
            .checkpoint
            .applied
            .generation
            .checked_add(1)
            .ok_or(ObservationError::Stale)?;
        s.checkpoint.applied.generation = generation;
        s.attached = true;
        // Preserve the assigned sequence even if the same optional projection repeatedly failed.
        let mut omitted = false;
        if let Some(entry) = s.events.front_mut() {
            if entry.deliveries >= 2
                && matches!(entry.charge, Some((ObservationPriority::Display, ..)))
            {
                if let RuntimeEventKind::Operations(batch) = &mut entry.event.kind {
                    omitted = !batch.facts.is_empty();
                    batch.facts = vec![];
                }
            }
        }
        if omitted {
            s.checkpoint.omissions = s.checkpoint.omissions.saturating_add(1);
        }
        drop(s);
        if omitted {
            self.events.gap(ObservationGap::Display);
        }
        self.events.ready.notify_waiters();
        Ok(Observation {
            journal: self.events.clone(),
            generation,
            delivered: None,
        })
    }

    /// Legacy single-consumer delivery acknowledges on receipt. Use `observe` for explicit acknowledgement.
    pub async fn recv(&mut self) -> Option<RuntimeEvent> {
        loop {
            let wake = self.events.ready.notified();
            tokio::pin!(wake);
            wake.as_mut().enable();
            match self.try_recv() {
                Ok(event) => return Some(event),
                Err(mpsc::error::TryRecvError::Disconnected) => return None,
                Err(mpsc::error::TryRecvError::Empty) => wake.await,
            }
        }
    }
    pub fn try_recv(&self) -> Result<RuntimeEvent, mpsc::error::TryRecvError> {
        use mpsc::error::TryRecvError::*;
        let mut s = self.events.lock();
        if s.attached {
            return Err(Empty);
        }
        let event = s.pop().ok_or(if s.closed { Disconnected } else { Empty })?;
        drop(s);
        self.events.space.notify_waiters();
        self.events.space.notify_one();
        Ok(event)
    }
}

impl Journal {
    fn gap(&self, gap: ObservationGap) {
        self.health.send_if_modified(|h| {
            let changed = h.gap != Some(gap);
            h.gap = Some(gap);
            h.warnings = h.warnings.saturating_add(1);
            h.write_closed |= gap == ObservationGap::Writer;
            h.quarantined |= gap == ObservationGap::Quarantined;
            h.missing_evidence |=
                matches!(gap, ObservationGap::Evidence | ObservationGap::Quarantined);
            changed || h.warnings.is_power_of_two()
        });
    }
}

impl RuntimeEventSender {
    pub fn report_observation_gap(&self, gap: ObservationGap) {
        self.events.gap(gap);
    }
    /// A satisfied dispatch hold does not recover a different operation's lost receipt.
    pub fn reconcile_observation(&self) {
        let unresolved = self.events.lock().checkpoint.missing.is_some();
        self.events.health.send_if_modified(|h| {
            if !h.missing_evidence || h.quarantined || h.write_closed {
                return false;
            }
            h.missing_evidence = unresolved;
            if h.gap == Some(ObservationGap::Evidence) {
                h.gap = Some(ObservationGap::Display);
            }
            true
        });
    }
    pub fn report_link(&self, link: ObservationLink) {
        self.events
            .health
            .send_if_modified(|h| std::mem::replace(&mut h.link, link) != link);
    }
    pub async fn observation_space(&self) {
        self.events.space.notified().await;
    }
    pub fn observation_load(&self) -> ObservationLoad {
        self.events.lock().load
    }

    pub fn omit_observation(&self, mut state: ObservationState, key: Option<Attempt>) {
        let mut s = self.events.lock();
        state
            .decisions
            .retain(|key| s.checkpoint.state.decisions.contains(key));
        s.checkpoint.state = state;
        s.checkpoint.missing = key.or(s.checkpoint.missing);
        s.checkpoint.omissions = s.checkpoint.omissions.saturating_add(1);
    }

    /// Called once under the binding's transition lock. No wait for the consumer,
    /// and no new sequence for a projection discarded before publication.
    pub fn commit_observation(
        &self,
        facts: Vec<Projection>,
        bytes: usize,
        priority: ObservationPriority,
        state: ObservationState,
        receipts: ObservationReceipts<'_>,
        omitted: bool,
    ) -> bool {
        use ObservationPriority::*;
        let ObservationReceipts {
            issued: receipts,
            outstanding,
            max_bytes,
        } = receipts;
        let mut s = self.events.lock();
        let previous = std::mem::replace(&mut s.checkpoint.state, state);
        if omitted {
            s.checkpoint.omissions = s.checkpoint.omissions.saturating_add(1);
        }
        if !receipts.is_empty() {
            use ObservationDisposition::*;
            s.checkpoint.last_receipts = receipts
                .iter()
                .filter_map(|id| {
                    let p = facts
                        .iter()
                        .rev()
                        .find(|p| p.key.is_some_and(|k| k.operation == *id))?;
                    let disposition = match &p.fact {
                        Fact::Refused(Refusal::Uncertain(_)) => Uncertain,
                        Fact::Refused(_) => Refused,
                        Fact::Detached => Detached,
                        Fact::ReplyWritten => Written,
                        _ => Reported,
                    };
                    Some((p.key?, disposition))
                })
                .collect();
        }
        if facts.is_empty() {
            return true;
        }
        let (limit, byte_limit) = priority.limits();
        let count = facts.len();
        let load = ObservationLoad {
            count: s.load.count.saturating_add(count),
            bytes: s.load.bytes.saturating_add(bytes),
        };
        // Only an exact outstanding operation may spend its credit past the
        // watermark. Protect the whole foreground transition until it ends,
        // and keep every other credit even after the end has been published.
        let credited = matches!(priority, Receipt | Stop)
            && facts.iter().any(|p| {
                p.key.is_some_and(|key| {
                    receipts.contains(&key.operation) && previous.pending.contains(&key)
                })
            });
        let settlement = credited && s.checkpoint.state.foreground.is_none();
        if s.closed
            || (!credited && (load.count > limit || load.bytes > byte_limit))
            || !load.fits(outstanding, max_bytes, settlement)
        {
            s.checkpoint.omissions = s.checkpoint.omissions.saturating_add(1);
            if !matches!(priority, Display | Evidence) {
                s.checkpoint
                    .state
                    .decisions
                    .retain(|key| previous.decisions.contains(key));
                s.checkpoint.missing = facts.iter().find_map(|f| f.key).or(s.checkpoint.missing);
            }
            return false;
        }
        if s.checkpoint.missing.is_some_and(|key| {
            receipts.contains(&key.operation)
                && facts.iter().any(|p| p.key == Some(key))
                && !s.checkpoint.state.pending.contains(&key)
        }) {
            s.checkpoint.missing = None;
        }
        let sequence = s.checkpoint.batch_sequence + 1;
        s.push(
            RuntimeEvent {
                binding: self.binding,
                operation: None,
                kind: RuntimeEventKind::Operations(Batch { sequence, facts }),
            },
            Some((priority, count, bytes)),
        );
        drop(s);
        self.events.ready.notify_waiters();
        true
    }
}
