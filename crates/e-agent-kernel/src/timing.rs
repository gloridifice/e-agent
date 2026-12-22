use e_runtime::BackendId;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub struct Budget(Instant);

impl Budget {
    pub fn new(now: Instant, limit: Duration) -> Self {
        Self(now + limit)
    }

    pub fn deadline(self) -> Instant {
        self.0
    }

    pub fn remaining(self, now: Instant) -> Duration {
        self.0.saturating_duration_since(now)
    }

    pub fn stage(self, now: Instant, limit: Duration) -> Duration {
        self.remaining(now).min(limit)
    }
}

#[derive(Clone, Copy)]
pub enum StartupStage {
    Initialize,
    Session,
    Control,
}

pub fn startup_budget(backend: BackendId, now: Instant) -> Budget {
    Budget::new(
        now,
        Duration::from_secs(match backend {
            BackendId::Cursor | BackendId::Dsh => 120,
            BackendId::Pi => 75,
            BackendId::Codex | BackendId::Antigravity | BackendId::Claude => 60,
        }),
    )
}

pub fn startup_stage(
    backend: BackendId,
    stage: StartupStage,
    budget: Budget,
    now: Instant,
) -> Duration {
    use BackendId::*;
    use StartupStage::*;
    let seconds = match (backend, stage) {
        (Cursor | Dsh, Initialize) | (Dsh, Session) => 60,
        (Cursor | Dsh, _) => 20,
        (Pi | Codex, _) => 30,
        (Antigravity, _) => 12,
        (Claude, _) => 8,
    };
    budget.stage(now, Duration::from_secs(seconds))
}

pub enum Readiness {
    Initial(Budget),
    Reviewing,
    Reviewed(Budget),
}

impl Readiness {
    pub fn new(backend: BackendId, now: Instant) -> Self {
        Self::Initial(startup_budget(backend, now))
    }

    pub fn deadline(&self) -> Option<Instant> {
        match *self {
            Self::Initial(budget) | Self::Reviewed(budget) => Some(budget.deadline()),
            Self::Reviewing => None,
        }
    }

    pub fn is_live(&self, now: Instant) -> bool {
        self.deadline().is_some_and(|deadline| now < deadline)
    }

    pub fn request_review(&mut self, now: Instant) -> bool {
        if !matches!(*self, Self::Initial(_)) || !self.is_live(now) {
            return false;
        }
        *self = Self::Reviewing;
        true
    }

    pub fn resume_after_review(&mut self, backend: BackendId, now: Instant) -> bool {
        if !matches!(*self, Self::Reviewing) {
            return false;
        }
        *self = Self::Reviewed(startup_budget(backend, now));
        true
    }
}

fn stop_stage(backend: BackendId) -> Duration {
    Duration::from_secs(match backend {
        BackendId::Dsh | BackendId::Claude => 8,
        BackendId::Cursor | BackendId::Antigravity => 15,
        BackendId::Pi | BackendId::Codex => 30,
    })
}

/// Only Codex has two separately timed stop stages: the interrupt RPC and the turn receipt.
#[derive(Clone, Copy)]
pub struct StopClock {
    deadline: Instant,
    codex_settlement: Option<Budget>,
}

impl StopClock {
    pub fn start(backend: BackendId, now: Instant) -> Self {
        let limit = stop_stage(backend);
        Self {
            deadline: now + limit,
            codex_settlement: (backend == BackendId::Codex).then(|| Budget::new(now, limit * 2)),
        }
    }

    pub fn deadline(self) -> Instant {
        self.deadline
    }

    pub fn acknowledge(&mut self, now: Instant) {
        if let Some(budget) = self.codex_settlement.take().filter(|_| now < self.deadline) {
            self.deadline = now + budget.stage(now, stop_stage(BackendId::Codex));
        }
    }
}

/// The owner must give the worker time for its stop protocol, not just a send acknowledgement.
pub fn stop_observation_budget(backend: BackendId, now: Instant) -> Budget {
    let stages = if backend == BackendId::Codex { 3 } else { 1 };
    let limit =
        (stop_stage(backend) * stages + Duration::from_secs(10)).max(Duration::from_secs(25));
    Budget::new(now, limit)
}

pub fn route_confirmation_budget(backend: BackendId, now: Instant) -> Budget {
    Budget::new(
        now,
        Duration::from_secs(match backend {
            BackendId::Cursor | BackendId::Dsh => 45,
            BackendId::Codex => 35,
            _ => 30,
        }),
    )
}

pub struct PromptClock {
    limit: Option<Budget>,
    stop: Option<StopClock>,
}

impl PromptClock {
    pub fn new(backend: BackendId, now: Instant) -> Self {
        Self {
            limit: matches!(backend, BackendId::Cursor | BackendId::Antigravity)
                .then(|| Budget::new(now, Duration::from_secs(30 * 60))),
            stop: None,
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        [
            self.limit.map(Budget::deadline),
            self.stop.map(StopClock::deadline),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    pub fn stopping(&self) -> bool {
        self.stop.is_some()
    }

    pub fn request_stop(&mut self, backend: BackendId, now: Instant) -> bool {
        if self.stopping() {
            return false;
        }
        self.stop = Some(StopClock::start(backend, now));
        true
    }

    pub fn expedite_settlement(&mut self, backend: BackendId, now: Instant) {
        let due = now + stop_stage(backend);
        self.limit = Some(Budget(
            self.limit.map_or(due, |limit| due.min(limit.deadline())),
        ));
    }
}

pub const SIDE_ANSWER_LIMIT: Duration = Duration::from_secs(300);
pub const CODEX_RETRY_LIMIT: Duration = Duration::from_secs(300);
