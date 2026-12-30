//! Attach a validated manifest once, then construct a fresh driver for each binding.
mod budget;
mod driver;
mod ledger;
mod link;
pub use e_agent_kernel::recovery::LinkProbe;
pub use link::TransportLink;
mod manifest;
mod outbox;
mod routes;
pub enum Feature<H> {
    Supported(H),
    Unsupported,
}
pub use driver::{Cleanup, Driver};
pub use e_agent_kernel::gate::{Class, Owner, Step};
use e_agent_kernel::gate::{Fault, OperationGate};
use e_runtime::{operation::*, OperationId, RuntimeError, RuntimeErrorKind, RuntimeEventKind};
pub use ledger::{Context, Finish, Frame, OpLease, Restoration};
pub use manifest::*;
pub use routes::*;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    future::Future,
    hash::Hash,
    pin::Pin,
    sync::{Arc, Mutex},
};
use tokio::{
    sync::{mpsc, Notify},
    time::Instant,
};

pub type Rollback<S> = Box<dyn FnOnce(&mut S) + Send>;
pub type Workflow = Pin<Box<dyn Future<Output = Finish> + Send + 'static>>;
pub type Result<T> = std::result::Result<T, RuntimeError>;
fn failure(kind: RuntimeErrorKind, message: &'static str) -> RuntimeError {
    RuntimeError::new(kind, message)
}
fn invalid() -> RuntimeError {
    failure(
        RuntimeErrorKind::Rejected,
        "Stale or invalid native operation",
    )
}
fn uncertain() -> RuntimeError {
    failure(
        RuntimeErrorKind::Uncertain,
        "Native operation requires reconciliation",
    )
}
fn fault(_: Fault) -> RuntimeError {
    uncertain()
}

/// The codec supplies session-qualified, direction-specific identifiers. State is
/// moved into a single driver, never into a shared handler or a process-global cache.
pub trait Protocol: Send + Sync + 'static {
    type State: Send + 'static;
    /// Undo only private domain mutations if the native reducer rejects a frame.
    /// Never include IO, authority or write commitments. Without a rollback the
    /// SDK quarantines a failed mutable reducer instead of reusing dirty state.
    fn checkpoint(_state: &Self::State, _slot: Slot) -> Option<Rollback<Self::State>> {
        None
    }
    /// Expose only the selected domain to a feature transition, never a transport or guard.
    type Domain<'a>;
    fn domain(state: &mut Self::State, slot: Slot) -> Self::Domain<'_>;
    /// A private precondition can narrow common admission, not bypass it.
    fn validate(
        state: &Self::State,
        slot: Slot,
        target: Target,
        scope: Option<&Scope>,
    ) -> std::result::Result<(), Refusal>;
    type Selector: Clone + Eq + Hash + Send + Sync + 'static;
    type Rpc: Clone + Eq + Hash + Send + Sync + 'static;
    type Message: Send + 'static;
    type Baseline: Send + 'static;
    const MAX_FRAME: usize;
    const MAX_RECEIPT: usize;
    /// Upper bound including heap payloads. The adapter owns native payload bounds.
    fn bytes(fact: &Fact) -> usize;
    fn permitted(state: &Self::State, key: Attempt, slot: Slot, step: u64) -> bool;
    /// Optional dispatch feedback for protocols silent until admission. Never proves admission.
    fn prompt_written(
        _domain: Self::Domain<'_>,
        _key: Attempt,
    ) -> Result<Vec<e_runtime::AgentEvent>> {
        Ok(Vec::new())
    }
    /// Take one buffered assistant message from an admitted prompt on worker exit.
    /// This is transcript evidence, not a settlement or cleanup receipt.
    fn retiring_prompt_message(
        _domain: Self::Domain<'_>,
        _key: Attempt,
    ) -> Option<e_runtime::agent::TimelineRecord> {
        None
    }
    /// Independent restoration authority. Validate the exact encoded recovery action
    /// against the saved obligation and current private route. Never a user mutation.
    fn permit_recovery(
        _state: &Self::State,
        _step: Step,
        _baseline: &Self::Baseline,
        _frame: &[u8],
    ) -> bool {
        false
    }
    /// Consume a binding-private, single-use refusal for an exact inbound call.
    /// Recheck that the call still needs a negative response. Never return a grant.
    fn take_refusal(_state: &mut Self::State, _token: u64) -> Result<Option<Vec<u8>>> {
        Err(uncertain())
    }
    /// Release an unsolicited refusal which never reached the writer. Return true
    /// only for a disposable negative, never for a decision or a Stop obligation.
    fn discard_refusal(_state: &mut Self::State, _token: u64) -> bool {
        false
    }
    /// Update the private review queue and project any withdrawal before the local
    /// write disposition. No native success or parent settlement is implied.
    fn reply_written(
        _domain: Self::Domain<'_>,
        _decision: &DecisionKey,
    ) -> Result<Vec<e_runtime::agent::InteractionEvent>> {
        Ok(Vec::new())
    }
    /// Require the cleanup finalizer even for a qualified pre-admission cancellation.
    const REQUIRE_VERIFIED_CANCELLATION: bool = false;
    /// A process group alone may not cover work launched by an unsettled turn.
    const REQUIRE_SETTLED_GROUP: bool = false;
}
