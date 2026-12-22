use super::*;
use e_runtime::agent::progress::{Phase, Progress};
use std::time::Duration;

const REFRESH: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_secs(30);

pub(super) struct Activity {
    phase: Option<Phase>,
    since: Instant,
    last: Instant,
    published: Option<Progress>,
    refresh: Option<Instant>,
}

impl Activity {
    pub(super) fn new() -> Self {
        let now = Instant::now();
        Self {
            phase: Some(Phase::Waiting),
            since: now,
            last: now,
            published: None,
            refresh: None,
        }
    }

    pub(super) fn observe(&mut self, phase: Option<Phase>) {
        self.last = Instant::now();
        if self.phase != phase {
            self.phase = phase;
            self.since = self.last;
        }
    }

    fn current(&self, now: Instant) -> Option<Progress> {
        let quiet = now.duration_since(self.last);
        if quiet >= QUIET {
            Some(Progress {
                phase: Phase::Quiet,
                seconds: quiet.as_secs(),
            })
        } else {
            Some(Progress {
                phase: self.phase?,
                seconds: now.duration_since(self.since).as_secs(),
            })
        }
    }
}

impl Active {
    pub(super) fn refresh_due(&self) -> Option<std::time::Instant> {
        self.activity.refresh.map(Instant::into_std)
    }

    pub(super) async fn publish_progress(&mut self, events: &RuntimeEventSender) -> Result<()> {
        let activity = &mut self.activity;
        let now = Instant::now();
        let visible = self.interrupted.is_none()
            && self.terminal.is_none()
            && self.reviews.is_empty()
            && self.tools.values().all(|tool| tool.finished);
        let next = if visible { activity.current(now) } else { None };
        if next.is_some()
            && next.map(|p| p.phase) == activity.published.map(|p| p.phase)
            && activity.refresh.is_some_and(|due| due > now)
        {
            return Ok(());
        }
        activity.refresh = match next {
            Some(_) => Some(now + REFRESH),
            // Public text is its own progress indicator until the stream goes quiet.
            None if visible => Some(activity.last + QUIET),
            None => None,
        };
        if next == activity.published {
            return Ok(());
        }
        activity.published = next;
        events
            .send(
                Some(self.op),
                RuntimeEventKind::Agent(AgentEvent::Session(Progress::event(next))),
            )
            .await
    }
}

#[test]
fn silence_counts_from_last_evidence_not_phase_start() {
    let mut activity = Activity::new();
    activity.observe(Some(Phase::Thinking));
    activity.since -= Duration::from_secs(120);
    let now = activity.last;
    assert_eq!(
        activity.current(now),
        Some(Progress {
            phase: Phase::Thinking,
            seconds: 120
        })
    );
    assert_eq!(
        activity.current(now + QUIET),
        Some(Progress {
            phase: Phase::Quiet,
            seconds: 30
        })
    );
    activity.observe(None);
    assert_eq!(activity.current(activity.last), None);
    assert_eq!(
        activity.current(activity.last + QUIET).unwrap().phase,
        Phase::Quiet
    );
}
