use e_runtime::agent::progress::{Phase, Progress};
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_secs(30);

pub struct Activity {
    phase: Option<Phase>,
    since: Instant,
    last: Instant,
    published: Option<Progress>,
    refresh: Option<Instant>,
}

pub enum Update {
    Unchanged,
    Publish(Option<Progress>),
}

impl Activity {
    pub fn new(now: Instant) -> Self {
        Self {
            phase: Some(Phase::Waiting),
            since: now,
            last: now,
            published: None,
            refresh: None,
        }
    }

    pub fn observe(&mut self, now: Instant, phase: Option<Phase>) {
        self.last = now;
        if self.phase != phase {
            self.phase = phase;
            self.since = now;
        }
    }

    pub fn refresh_due(&self) -> Option<Instant> {
        self.refresh
    }

    pub fn update(&mut self, now: Instant, visible: bool) -> Update {
        let quiet = now.saturating_duration_since(self.last);
        let next = if !visible {
            None
        } else if quiet >= QUIET {
            Some(Progress {
                phase: Phase::Quiet,
                seconds: quiet.as_secs(),
            })
        } else {
            self.phase.map(|phase| Progress {
                phase,
                seconds: now.saturating_duration_since(self.since).as_secs(),
            })
        };
        if next.is_some()
            && next.map(|p| p.phase) == self.published.map(|p| p.phase)
            && self.refresh.is_some_and(|due| due > now)
        {
            return Update::Unchanged;
        }
        self.refresh = match next {
            Some(_) => Some((now + REFRESH).min(if quiet < QUIET {
                self.last + QUIET
            } else {
                now + REFRESH
            })),
            None if visible => Some(self.last + QUIET),
            None => None,
        };
        if next == self.published {
            return Update::Unchanged;
        }
        self.published = next;
        Update::Publish(next)
    }
}
