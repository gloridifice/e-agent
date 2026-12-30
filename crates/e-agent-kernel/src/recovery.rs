use e_runtime::{
    operation::Attempt, shared_session::RecoveryState, Binding, RuntimeError, RuntimeErrorKind,
};
use std::time::{Duration, Instant};

const RETRY_WAITS: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_secs(2),
    Duration::from_secs(5),
];
pub const LINK_ATTEMPTS: u8 = RETRY_WAITS.len() as u8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkProbe {
    pub binding: Binding,
    pub work: Option<Attempt>,
    pub episode: u64,
    pub attempt: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Connected,
    Waiting(Instant),
    Probing,
    Exhausted,
    Retired,
}

/// Only the transport owner reports loss and supplies qualified peer evidence.
/// An observation gap or an operation timeout is deliberately not an input.
pub struct LinkRecovery {
    probe: LinkProbe,
    phase: Phase,
}

impl LinkRecovery {
    pub fn new(binding: Binding) -> Self {
        Self {
            probe: LinkProbe {
                binding,
                work: None,
                episode: 0,
                attempt: 0,
            },
            phase: Phase::Connected,
        }
    }
    pub fn lost(&mut self, now: Instant, work: Option<Attempt>) -> Option<LinkProbe> {
        if self.phase != Phase::Connected || work.is_some_and(|k| k.binding != self.probe.binding) {
            return None;
        }
        self.probe.episode = self.probe.episode.checked_add(1)?;
        self.probe.work = work;
        self.probe.attempt = 1;
        self.phase = Phase::Waiting(now + RETRY_WAITS[0]);
        Some(self.probe)
    }
    pub fn deadline(&self) -> Option<Instant> {
        match self.phase {
            Phase::Waiting(d) => Some(d),
            _ => None,
        }
    }
    pub fn start(&mut self, now: Instant) -> Option<LinkProbe> {
        if self.deadline()? > now {
            return None;
        }
        self.phase = Phase::Probing;
        Some(self.probe)
    }
    pub fn failed(&mut self, probe: LinkProbe, now: Instant) -> Option<LinkProbe> {
        if self.phase != Phase::Probing || probe != self.probe {
            return None;
        }
        if let Some(wait) = RETRY_WAITS.get(probe.attempt as usize) {
            self.probe.attempt += 1;
            self.phase = Phase::Waiting(now + *wait);
            Some(self.probe)
        } else {
            self.phase = Phase::Exhausted;
            None
        }
    }
    /// `confirmed` identifies the native work seen on a usable, authenticated
    /// original link (also for a qualified end), not a cached worker snapshot.
    pub fn restored(
        &mut self,
        probe: LinkProbe,
        binding: Binding,
        confirmed: Option<Attempt>,
    ) -> bool {
        if probe != self.probe
            || binding != probe.binding
            || confirmed != probe.work
            || !matches!(self.phase, Phase::Probing | Phase::Exhausted)
        {
            return false;
        }
        self.phase = Phase::Connected;
        true
    }
    pub fn ended(&mut self, key: Attempt) -> bool {
        if matches!(self.phase, Phase::Connected | Phase::Retired) || self.probe.work != Some(key) {
            return false;
        }
        self.phase = Phase::Connected;
        true
    }
    pub fn claim_stop(
        &mut self,
        probe: LinkProbe,
        binding: Binding,
        work: Option<Attempt>,
        still_lost: bool,
    ) -> bool {
        if self.phase != Phase::Exhausted
            || !still_lost
            || probe != self.probe
            || binding != probe.binding
            || work != probe.work
        {
            return false;
        }
        self.retire();
        true
    }
    pub fn retire(&mut self) {
        self.phase = Phase::Retired;
    }
}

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
