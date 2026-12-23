//! Evidence for a single in-flight steer. The adapter validates native identities
//! before delivering either receipt; the service owns the reviewed queue scope.
use e_runtime::OperationId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Revocation {
    Interrupt,
    Withdrawal(OperationId),
}

#[derive(Debug)]
pub struct SteeringLease {
    operation: OperationId,
    receipts: Receipts,
    revocation: Option<Revocation>,
}

#[derive(Debug, PartialEq, Eq)]
enum Receipts {
    Pending,
    Admitted,
    Echoed,
    Consumed,
}

impl SteeringLease {
    pub fn new(operation: OperationId) -> Self {
        Self {
            operation,
            receipts: Receipts::Pending,
            revocation: None,
        }
    }

    pub fn operation(&self) -> OperationId {
        self.operation
    }

    pub fn admitted(&self) -> bool {
        matches!(self.receipts, Receipts::Admitted | Receipts::Consumed)
    }

    pub fn echoed(&self) -> bool {
        matches!(self.receipts, Receipts::Echoed | Receipts::Consumed)
    }

    pub fn consumed(&self) -> bool {
        self.receipts == Receipts::Consumed
    }

    pub fn admit(&mut self) {
        self.receipts = if self.echoed() {
            Receipts::Consumed
        } else {
            Receipts::Admitted
        };
    }

    pub fn echo(&mut self) {
        self.receipts = if self.admitted() {
            Receipts::Consumed
        } else {
            Receipts::Echoed
        };
    }

    pub fn revoke(&mut self, target: OperationId, cause: Revocation) -> bool {
        if target != self.operation
            || self.revocation.is_some()
            || self.echoed()
            || cause == Revocation::Withdrawal(target)
        {
            return false;
        }
        self.revocation = Some(cause);
        true
    }

    pub fn revocation(&self) -> Option<Revocation> {
        self.revocation
    }
}
