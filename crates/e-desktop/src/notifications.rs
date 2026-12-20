use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Local,
    Service,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Transient,
    Input,
    Draft,
    Dictation,
    Device,
    Stop,
    Startup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Info,
    Success,
    Warning,
    Error,
}

impl Level {
    fn lifetime(self) -> Duration {
        Duration::from_secs(match self {
            Self::Info => 4,
            Self::Success => 3,
            Self::Warning => 6,
            Self::Error => 10,
        })
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct Notification {
    pub source: Source,
    pub kind: Kind,
    pub level: Level,
    pub chat: Option<u64>,
    pub text: String,
}

impl Notification {
    pub fn new(
        source: Source,
        kind: Kind,
        level: Level,
        chat: Option<u64>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            source,
            kind,
            level,
            chat,
            text: text.into(),
        }
    }
}

pub(crate) struct Feedback {
    pub notice: Notification,
    pub expires: Option<Instant>,
}

impl Feedback {
    pub fn new(notice: Notification, now: Instant) -> Self {
        let expires = (notice.kind == Kind::Dictation).then(|| now + Duration::from_secs(5));
        Self { notice, expires }
    }

    pub fn active(&self, now: Instant) -> bool {
        self.expires.is_none_or(|deadline| now < deadline)
    }
}

const BURST: Duration = Duration::from_secs(2);
const WAITING: usize = 24;
pub(crate) const MAX_VISIBLE: usize = 4;
pub(crate) const FADE: Duration = Duration::from_millis(140);

#[derive(Clone, Copy)]
enum Clock {
    Waiting(Duration),
    Visible(Instant),
    Hovered(Duration),
}

pub(crate) struct Toast {
    pub id: u64,
    pub notice: Notification,
    pub label: Option<String>,
    pub count: u32,
    pub shown: Option<Instant>,
    last: Instant,
    clock: Clock,
}

pub(crate) struct Exit {
    pub toast: Toast,
    pub position: usize,
    pub since: Instant,
}

#[derive(Default)]
pub(crate) struct Queue {
    entries: VecDeque<Toast>,
    slots: usize,
    next: u64,
    pub exits: Vec<Exit>,
}

impl Queue {
    pub fn push(&mut self, notice: Notification, label: Option<String>, now: Instant) {
        if let Some(toast) = self.entries.iter_mut().rev().find(|toast| {
            toast.last + BURST >= now
                && !matches!(toast.clock, Clock::Visible(deadline) if deadline <= now)
                && toast.notice == notice
        }) {
            toast.count = toast.count.saturating_add(1);
            toast.last = now;
            let duration = notice.level.lifetime();
            toast.clock = match toast.clock {
                Clock::Waiting(_) => Clock::Waiting(duration),
                Clock::Hovered(_) => Clock::Hovered(duration),
                Clock::Visible(_) => Clock::Visible(now + duration),
            };
            return;
        }
        self.next += 1;
        let clock = Clock::Waiting(notice.level.lifetime());
        self.entries.push_back(Toast {
            id: self.next,
            notice,
            label,
            count: 1,
            shown: None,
            last: now,
            clock,
        });
        // A render establishes which cards actually fit. Leave room for that first frame.
        self.trim(self.slots.max(MAX_VISIBLE));
    }

    pub fn visible(&self) -> impl DoubleEndedIterator<Item = &Toast> + ExactSizeIterator {
        self.entries.iter().take(self.slots)
    }

    pub fn advance(&mut self, slots: usize, now: Instant) {
        let shown = self.visible().len();
        for i in (0..shown).rev() {
            if matches!(self.entries[i].clock, Clock::Visible(deadline) if deadline <= now) {
                self.remove(i, shown - 1 - i, now);
            }
        }
        self.slots = slots;
        self.trim(slots);
        for (i, toast) in self.entries.iter_mut().enumerate() {
            match (i < slots, toast.clock) {
                (true, Clock::Waiting(left)) => {
                    toast.shown = Some(now);
                    toast.clock = Clock::Visible(now + left);
                }
                (false, Clock::Visible(deadline)) => {
                    toast.shown = None;
                    toast.clock = Clock::Waiting(deadline.saturating_duration_since(now));
                }
                (false, Clock::Hovered(left)) => {
                    toast.shown = None;
                    toast.clock = Clock::Waiting(left);
                }
                _ => {}
            }
        }
        self.exits
            .retain(|exit| exit.since + FADE > now && exit.position < slots);
    }

    fn trim(&mut self, slots: usize) {
        while self.entries.len() > slots + WAITING {
            self.entries.remove(slots);
        }
    }

    pub fn hover(&mut self, id: u64, over: bool, now: Instant) -> bool {
        let Some(toast) = self
            .entries
            .iter_mut()
            .take(self.slots)
            .find(|toast| toast.id == id)
        else {
            return false;
        };
        toast.clock = match (over, toast.clock) {
            (true, Clock::Visible(deadline)) if deadline > now => Clock::Hovered(deadline - now),
            (false, Clock::Hovered(left)) => Clock::Visible(now + left),
            _ => return false,
        };
        true
    }

    pub fn dismiss(&mut self, id: u64, now: Instant) {
        let (shown, index) = {
            let mut visible = self.visible();
            (visible.len(), visible.position(|toast| toast.id == id))
        };
        if let Some(i) = index {
            self.remove(i, shown - 1 - i, now);
        }
    }

    fn remove(&mut self, i: usize, position: usize, now: Instant) {
        let toast = self.entries.remove(i).unwrap();
        if self.exits.len() == MAX_VISIBLE {
            self.exits.remove(0);
        }
        self.exits.push(Exit {
            toast,
            position,
            since: now,
        });
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.visible()
            .filter_map(|toast| match toast.clock {
                Clock::Visible(deadline) => Some(deadline),
                _ => None,
            })
            .min()
    }
}

#[cfg(test)]
mod tests;
