use std::time::{Duration, Instant};

use crate::agent::{DelegatedStatus, DelegatedTask};

const CAPACITY: usize = 12;
const SETTLED_DISPLAY: Duration = Duration::from_secs(2);
pub(crate) const RETRY_FRAMES: [&str; 4] = ["|", "/", "-", "\\"];

#[derive(Debug, Default)]
pub(crate) struct AppTaskStrip {
    entries: Vec<Entry>,
    retry_frame: usize,
    retry_due: Option<Instant>,
}

#[derive(Debug)]
struct Entry {
    id: String,
    task: DelegatedTask,
    expires: Option<Instant>,
}

impl AppTaskStrip {
    pub(crate) fn start(&mut self, id: String, label: String) {
        if self.entries.iter().any(|entry| entry.id == id) {
            return;
        }
        if self.entries.len() >= CAPACITY {
            let Some((oldest, _)) = self
                .entries
                .iter()
                .enumerate()
                .filter_map(|(idx, entry)| Some((idx, entry.expires?)))
                .min_by_key(|&(_, expires)| expires)
            else {
                return;
            };
            self.entries.remove(oldest);
        }
        let slot = (0..CAPACITY)
            .find(|slot| !self.entries.iter().any(|entry| entry.task.slot == *slot))
            .expect("bounded task strip has an available slot");
        self.entries.push(Entry {
            id,
            task: DelegatedTask {
                slot,
                label,
                status: DelegatedStatus::Running,
            },
            expires: None,
        });
    }

    pub(crate) fn set_retrying(&mut self, id: &str, retrying: bool, next_frame: Instant) {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == id && entry.expires.is_none())
        else {
            return;
        };
        if retrying {
            entry.task.status = DelegatedStatus::Retrying;
            self.retry_due.get_or_insert(next_frame);
        } else if entry.task.status == DelegatedStatus::Retrying {
            entry.task.status = DelegatedStatus::Running;
            self.stop_retry_clock_if_idle();
        }
    }

    pub(crate) fn settle(&mut self, id: &str, succeeded: bool, now: Instant) -> Option<usize> {
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == id && entry.expires.is_none())?;
        entry.task.status = if succeeded {
            DelegatedStatus::Done
        } else {
            DelegatedStatus::Failed
        };
        entry.expires = Some(now + SETTLED_DISPLAY);
        let slot = entry.task.slot;
        self.stop_retry_clock_if_idle();
        Some(slot)
    }

    fn stop_retry_clock_if_idle(&mut self) {
        if !self
            .entries
            .iter()
            .any(|entry| entry.task.status == DelegatedStatus::Retrying)
        {
            self.retry_frame = 0;
            self.retry_due = None;
        }
    }

    pub(crate) fn slot(&self, id: &str) -> Option<usize> {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.task.slot)
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = &DelegatedTask> {
        self.entries.iter().map(|entry| &entry.task)
    }

    pub(crate) fn retry_frame(&self) -> &'static str {
        RETRY_FRAMES[self.retry_frame]
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.entries
            .iter()
            .filter_map(|entry| entry.expires)
            .chain(self.retry_due)
            .min()
    }

    pub(crate) fn tick(&mut self, now: Instant, interval: Duration) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|entry| entry.expires.is_none_or(|expires| expires > now));
        let advance = self.retry_due.is_some_and(|due| due <= now);
        if advance {
            self.retry_frame = (self.retry_frame + 1) % RETRY_FRAMES.len();
            self.retry_due = Some(now + interval);
        }
        advance || before != self.entries.len()
    }
}
