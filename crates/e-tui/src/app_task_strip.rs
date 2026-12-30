use std::time::{Duration, Instant};

use crate::agent::{DelegatedStatus, DelegatedTask};

const CAPACITY: usize = 36;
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
    watch: Option<Watch>,
}

#[derive(Debug)]
struct Watch {
    title: String,
    initial: Duration,
    seen: Instant,
    next: Option<Instant>,
}

impl Watch {
    fn label(&self, now: Instant) -> String {
        let seconds = (self.initial + now.saturating_duration_since(self.seen)).as_secs();
        format!("{} {}:{:02}", self.title, seconds / 60, seconds % 60)
    }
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
            watch: None,
        });
    }

    pub(crate) fn watch(
        &mut self,
        task: &e_runtime::shared_session::ChildTaskStatus,
        now: Instant,
    ) {
        let ms = task.finished_unix_ms.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64
        });
        let watch = Watch {
            title: task.label.chars().take(20).collect(),
            initial: Duration::from_millis(ms.saturating_sub(task.started_unix_ms)),
            seen: now,
            next: (!task.returning()).then(|| now + Duration::from_secs(1)),
        };
        self.start(task.task.clone(), watch.label(now));
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == task.task) {
            entry.task.status = if task.returning() {
                DelegatedStatus::WatchQueued
            } else {
                DelegatedStatus::Watching
            };
            entry.watch = Some(watch);
        }
    }

    pub(crate) fn is_watch(&self, id: &str) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.id == id && entry.watch.is_some())
    }

    pub(crate) fn remove(&mut self, id: &str) {
        self.entries.retain(|entry| entry.id != id);
        self.stop_retry_clock_if_idle();
    }

    pub(crate) fn queue_return(&mut self, id: &str, now: Instant) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
            if let Some(watch) = &mut entry.watch {
                entry.task.label = watch.label(now);
                watch.next = None;
            }
            entry.task.status = DelegatedStatus::WatchQueued;
            entry.expires = None;
            self.stop_retry_clock_if_idle();
        }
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
        if entry.watch.is_some() {
            self.remove(id);
            return None;
        }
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
            .filter_map(|entry| entry.expires.or_else(|| entry.watch.as_ref()?.next))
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
        let mut changed = advance || before != self.entries.len();
        for entry in &mut self.entries {
            if let Some(watch) = entry
                .watch
                .as_mut()
                .filter(|w| w.next.is_some_and(|due| due <= now))
            {
                entry.task.label = watch.label(now);
                watch.next = Some(now + Duration::from_secs(1));
                changed = true;
            }
        }
        changed
    }
}
