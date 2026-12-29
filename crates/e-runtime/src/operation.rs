//! Local worker vocabulary. Not part of either client protocol.
use crate::{agent::ModelSelection, Binding, OperationId, RuntimeError, RuntimeEventKind};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RunKey(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DispatchSlot {
    Prompt,
    Interrupt,
    Steer,
    Withdraw,
    ClearAsap,
    ModelGet,
    ModelSet,
    Ping,
    Capture,
    Command,
    Compact,
    CompactionRoute,
    Reload,
    ToolDecision,
    Confirmation,
    Answers,
    CancelQuestions,
    McpGet,
    McpSave,
    McpAction,
    McpReload,
    Continuation,
    Generate,
    History,
    ExportHistory,
    Branch,
    Attach,
    ListSessions,
    NewInput,
    HostToolResponse,
}

/// The first fault survives teardown even when the event channel is full or closed.
#[derive(Clone, Copy, Debug)]
pub struct DispatchFailure {
    pub at: std::time::SystemTime,
    pub binding: Binding,
    pub operation: Option<OperationId>,
    pub run: Option<RunKey>,
    pub slot: Option<DispatchSlot>,
    pub stage: &'static str,
}

pub type DispatchDiagnostics = Arc<std::sync::OnceLock<DispatchFailure>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Target {
    #[default]
    BindingOnly,
    Run(RunKey),
    Prompt(OperationId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Attempt {
    pub binding: Binding,
    pub run: Option<RunKey>,
    pub operation: OperationId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DecisionKind {
    Tool,
    BackgroundTool,
    Confirmation,
    Questions,
    HostTool,
    Mcp,
    McpOpenUrl,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DecisionKey {
    pub owner: Attempt,
    pub kind: DecisionKind,
    pub request: String,
}

impl DecisionKey {
    /// This identity belongs to the binding, not a foreground operation.
    pub fn background_tool(binding: Binding, request: String) -> Self {
        Self {
            owner: Attempt {
                binding,
                run: None,
                operation: OperationId(0),
            },
            kind: DecisionKind::BackgroundTool,
            request,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Decision(DecisionKey),
    Withdraw { target: OperationId, group: bool },
    Control,
    Reconcile { owner: OperationId },
}

/// The issuer retains the revoker. A witness is linear and never reissued.
#[derive(Debug)]
pub struct Revoker(Arc<AtomicU64>);
#[derive(Debug)]
pub struct Authorization {
    sequence: Arc<AtomicU64>,
    expected: u64,
    binding: Binding,
    operation: OperationId,
    scope: Scope,
}
impl Revoker {
    pub fn issue(binding: Binding, operation: OperationId, scope: Scope) -> (Self, Authorization) {
        let sequence = Arc::new(AtomicU64::new(0));
        (
            Self(sequence.clone()),
            Authorization {
                sequence,
                expected: 0,
                binding,
                operation,
                scope,
            },
        )
    }
    pub fn revoke(&self) {
        self.0.store(u64::MAX, Ordering::Release);
    }
    pub fn revoked(&self) -> bool {
        self.0.load(Ordering::Acquire) == u64::MAX
    }
}
impl Authorization {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn valid_for(&self, binding: Binding, operation: OperationId) -> bool {
        self.binding == binding
            && self.operation == operation
            && self.sequence.load(Ordering::Acquire) == self.expected
    }
    pub fn commit(&mut self, key: Attempt) -> bool {
        if self.binding != key.binding
            || self.operation != key.operation
            || self.expected >= u64::MAX - 1
        {
            return false;
        }
        if self
            .sequence
            .compare_exchange(
                self.expected,
                self.expected + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            return false;
        }
        self.expected += 1;
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Condition {
    NativeTarget,
    Steering,
    Route,
    Foreground,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldReason {
    NoForeground,
    RouteBusy,
    Busy,
    NotReady(Condition),
    Stopping,
    Recovery,
    Overload,
}
#[derive(Debug, Clone)]
pub enum Refusal {
    Unsupported,
    Unavailable {
        reason: HoldReason,
        observed_revision: u64,
    },
    Failed(RuntimeError),
    Uncertain(RuntimeError),
}

/// The artifact owner retains the receiver. Only a successful claim transfers
/// cleanup responsibility; dropping a batch or closing the receiver cannot do so.
#[derive(Debug, Clone)]
pub struct BranchOffer {
    key: Attempt,
    continuation: crate::NativeContinuation,
    claim: Arc<std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>>,
}
impl BranchOffer {
    pub fn new(
        key: Attempt,
        continuation: crate::NativeContinuation,
    ) -> (Self, tokio::sync::oneshot::Receiver<()>) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        (
            Self {
                key,
                continuation,
                claim: Arc::new(std::sync::Mutex::new(Some(tx))),
            },
            rx,
        )
    }
    pub fn key(&self) -> Attempt {
        self.key
    }
    pub fn payload_bytes(&self) -> usize {
        self.continuation
            .resume_ref
            .capacity()
            .saturating_add(self.continuation.source_id.capacity())
    }
    pub fn claim(&self, key: Attempt) -> Option<crate::NativeContinuation> {
        if key != self.key {
            return None;
        }
        let tx = self.claim.lock().ok()?.take()?;
        tx.send(()).ok()?;
        Some(self.continuation.clone())
    }
}

#[derive(Debug, Clone)]
pub enum Fact {
    Reserved,
    /// An observed native-origin run, not a response to a submitted prompt.
    NativeRun,
    ReadinessChanged {
        condition: Condition,
        revision: u64,
        ready: bool,
    },
    ReviewRequired {
        target: OperationId,
        group: bool,
    },
    /// A live steer cannot be recalled. This does not prove consumption.
    SteerNonRecallable,
    WithdrawalAccepted {
        target: OperationId,
    },
    Withdrawn {
        target: OperationId,
    },
    ControlAccepted,
    /// A correlated negative readback leaves the accepted control under its recovery lease.
    ControlUnconfirmed,
    /// A one-way decision was flushed locally. Not a native acknowledgement.
    ReplyWritten,
    /// The foreground ended without a native idle fence. Do not schedule a successor.
    Detached,
    BranchOffered(BranchOffer),
    RouteConfirmed(ModelSelection),
    Refused(Refusal),
    /// Existing evidence, never another operation batch.
    Evidence(Box<RuntimeEventKind>),
}
impl Fact {
    pub fn evidence(kind: RuntimeEventKind) -> Self {
        Self::Evidence(Box::new(kind))
    }
    pub fn as_evidence(&self) -> Option<&RuntimeEventKind> {
        if let Self::Evidence(kind) = self {
            Some(kind)
        } else {
            None
        }
    }
}
#[derive(Debug, Clone)]
pub struct Projection {
    /// None only for unsolicited binding evidence, never for a request outcome.
    pub key: Option<Attempt>,
    pub fact: Fact,
}

/// One channel item is a complete reduction. Consumers reschedule only after the last fact.
#[derive(Debug, Clone)]
pub struct Batch {
    pub sequence: u64,
    pub facts: Vec<Projection>,
}

impl Batch {
    /// Fence the complete transition before any consumer applies a fact.
    pub fn checked(
        self,
        binding: Binding,
        previous: &mut u64,
    ) -> Result<Vec<Projection>, RuntimeError> {
        self.validate(binding, *previous)?;
        *previous = self.sequence;
        Ok(self.facts)
    }
    pub fn validate(&self, binding: Binding, previous: u64) -> Result<(), RuntimeError> {
        if previous.checked_add(1) != Some(self.sequence)
            || self.facts.iter().any(|p| {
                p.key.is_some_and(|key| key.binding != binding)
                    || (p.key.is_none() && !matches!(p.fact, Fact::Evidence(_)))
                    || matches!(p.fact.as_evidence(), Some(RuntimeEventKind::Operations(_)))
            })
        {
            return Err(RuntimeError::new(
                crate::RuntimeErrorKind::Uncertain,
                "Invalid or incomplete worker transition",
            ));
        }
        Ok(())
    }
}
