use e_runtime::{shared_session::RecoveryState, RuntimeError, RuntimeErrorKind};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LaunchIntent {
    Normal,
    AwaitingSend,
    Fresh,
}

#[derive(Clone, Copy, Default)]
pub struct Recovery {
    cleanup_unconfirmed: bool,
}

impl Recovery {
    pub fn cleanup_unconfirmed(self) -> bool {
        self.cleanup_unconfirmed
    }

    pub fn hold_cleanup(&mut self) {
        self.cleanup_unconfirmed = true;
    }

    /// A verified cleanup does not settle the original operation. A missing proof is sticky;
    /// a different worker's successful shutdown cannot clear it.
    pub fn record_cleanup(&mut self, result: Result<(), &RuntimeError>) {
        if result.is_err_and(|error| error.kind == RuntimeErrorKind::CleanupUnconfirmed) {
            self.hold_cleanup();
        }
    }

    pub fn confirm_send(self, intent: &mut LaunchIntent) {
        if !self.cleanup_unconfirmed && *intent == LaunchIntent::AwaitingSend {
            *intent = LaunchIntent::Fresh;
        }
    }

    pub fn state(
        self,
        intent: LaunchIntent,
        other_cleanup_hold: bool,
        unresolved_work: bool,
    ) -> RecoveryState {
        if self.cleanup_unconfirmed || other_cleanup_hold {
            RecoveryState::CleanupUnconfirmed
        } else if intent == LaunchIntent::AwaitingSend {
            RecoveryState::FreshSend
        } else if unresolved_work {
            RecoveryState::NeedsEnd
        } else {
            RecoveryState::Ready
        }
    }
}
