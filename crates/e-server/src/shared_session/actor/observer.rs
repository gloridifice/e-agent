use super::*;
use e_runtime::{
    shared_session::{ObservationReason as Reason, ObservationStatus as Status},
    ObservationGap, ObservationHealth, ObservationLink as Link,
};

pub(super) struct Reader {
    stream: Option<e_runtime::Observation>,
    pending: Option<(u64, usize)>,
    health: watch::Receiver<ObservationHealth>,
}

impl Reader {
    pub(super) fn new(worker: &RuntimeHandle) -> Self {
        Self {
            stream: None,
            pending: None,
            health: worker.observation_health(),
        }
    }

    pub(super) fn health(&self) -> ObservationHealth {
        *self.health.borrow()
    }

    pub(super) async fn next(&mut self, worker: &RuntimeHandle, accept: bool) -> Event {
        tokio::select! {
            Ok(()) = self.health.changed() => Event::Health,
            event = Self::read(&mut self.stream, &mut self.pending, worker), if accept => event,
        }
    }

    async fn read(
        stream: &mut Option<e_runtime::Observation>,
        pending: &mut Option<(u64, usize)>,
        worker: &RuntimeHandle,
    ) -> Event {
        if stream.is_none() {
            *stream = worker.observe(None).ok();
        }
        let Some(reader) = stream else {
            return std::future::pending().await;
        };
        match reader.recv().await {
            Ok(Some(update)) => {
                *pending = Some((update.sequence, update.retained_bytes));
                Event::Native(Some(update.event))
            }
            Ok(None) => Event::Native(None),
            Err(_) => {
                *stream = None;
                *pending = None;
                Event::ReaderGap
            }
        }
    }

    pub(super) fn pending_source(
        &mut self,
        worker: &RuntimeHandle,
    ) -> anyhow::Result<Option<RuntimeEvent>> {
        use futures_util::FutureExt;
        ensure!(
            self.pending.is_none(),
            "Source observation is not committed"
        );
        match Self::read(&mut self.stream, &mut self.pending, worker).now_or_never() {
            Some(Event::Native(Some(event))) => Ok(Some(event)),
            None => Ok(None),
            _ => anyhow::bail!("Source observation is unavailable"),
        }
    }

    pub(super) fn pending_bytes(&self) -> usize {
        self.pending.map_or(0, |(_, bytes)| bytes)
    }

    pub(super) fn applied(&mut self) {
        if let (Some(reader), Some((sequence, _))) = (&mut self.stream, self.pending.take()) {
            if reader.ack(sequence).is_err() {
                // Reattach at the owner's cursor. The actor also fences applied batches.
                self.stream = None;
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Omission {
    Display,
    History,
    Decision,
    Delivery,
}

#[derive(Default)]
pub(super) struct Observation {
    pub(super) commands: crate::storage::tracking::Commands,
    preview_reported: bool,
    warned: u8,
    local: Option<Reason>,
    reported: Status,
    terminal: Status,
    persistence_pending: bool,
}

impl Actor {
    pub(super) fn preview_omission(&mut self) {
        if self.observer.preview_reported {
            return;
        }
        let status = Status::Degraded {
            reason: Reason::Preview,
            count: 1,
        };
        // A timeline warning must not replace the current health or follow a snapshot.
        if self.broadcast(Update::Agent(status.event())).is_ok() {
            self.observer.preview_reported = true;
            if let Some(registry) = self.registry.upgrade() {
                registry.log_observation(self.backend, status);
            }
        }
    }

    pub(super) fn omission(&mut self, reason: Omission) {
        let bit = 1 << reason as u8;
        if self.observer.warned & bit != 0 {
            return;
        }
        self.observer.warned |= bit;
        self.observer.local = Some(match reason {
            Omission::Display => Reason::Projection,
            Omission::History => Reason::Storage,
            Omission::Decision => Reason::UnsupportedRequest,
            Omission::Delivery => Reason::MissingEvidence,
        });
    }

    pub(super) fn observation_status(&self) -> Status {
        if self.bindings.cleanup_unconfirmed() {
            return Status::CleanupUnverified;
        }
        let Some(health) = self.bindings.health() else {
            if self.observer.terminal == Status::Clear && self.retired_history.is_some() {
                return Status::Degraded {
                    reason: Reason::Storage,
                    count: 1,
                };
            }
            return self.observer.terminal;
        };
        let count = (health.warnings.min(u32::MAX as u64) as u32)
            .saturating_add(self.observer.warned.count_ones());
        match health.link {
            Link::Recovering { attempt, limit, .. } => {
                return Status::Reconnecting {
                    attempt,
                    max: limit,
                }
            }
            Link::CleanupUnconfirmed => return Status::CleanupUnverified,
            Link::Stopped => return Status::Stopped,
            _ => (),
        }
        if self.observer.persistence_pending {
            return Status::Degraded {
                reason: Reason::Storage,
                count: count.max(1),
            };
        }
        if health.link == Link::Restored && !health.write_closed && !health.quarantined {
            return Status::Restored { omitted: count };
        }
        let reason = self.observer.local.or_else(|| {
            health.gap.map(|gap| match gap {
                ObservationGap::Record => Reason::InvalidRecord,
                ObservationGap::Display => Reason::Projection,
                ObservationGap::Evidence
                | ObservationGap::Operation
                | ObservationGap::Writer
                | ObservationGap::Quarantined => Reason::MissingEvidence,
            })
        });
        reason.map_or(Status::Clear, |reason| Status::Degraded {
            reason,
            count: count.max(1),
        })
    }

    pub(super) fn reset_observation(&mut self, last: Option<ObservationHealth>) {
        self.observer = Observation {
            // Clients discard binding-scoped notices on detach, even if they saw the final
            // health update before the last journal entry was acknowledged.
            reported: if last.is_some() {
                Status::Clear
            } else {
                self.observer.reported
            },
            persistence_pending: self.observer.persistence_pending
                && self.retired_history.is_some(),
            terminal: match last.map(|h| h.link) {
                Some(Link::Stopped) => Status::Stopped,
                Some(Link::CleanupUnconfirmed) => Status::CleanupUnverified,
                _ => Status::Clear,
            },
            ..Default::default()
        };
    }

    pub(super) fn history_conflict(&mut self) {
        self.observer.persistence_pending = false;
        self.omission(Omission::Delivery);
        let _ = self.broadcast(Update::Failure(
            "The previous native receipt conflicts with saved history. The original delivery was not retried.".into(),
        ));
    }

    pub(super) fn publish_observation(&mut self) {
        if self
            .log
            .as_ref()
            .is_some_and(LiveTranscript::history_incomplete)
        {
            self.omission(Omission::History);
        }
        let pending = self.history_pending();
        if self.observer.persistence_pending != pending {
            self.observer.persistence_pending = pending;
            let message = if pending {
                "Could not save a native receipt. Dependent work is held until history storage recovers."
            } else {
                "The pending receipt was saved. No native input was repeated."
            };
            let _ = self.broadcast(Update::Notice(message.into()));
        }
        let status = self.observation_status();
        if let (
            Status::Degraded {
                reason: old,
                count: previous,
            },
            Status::Degraded { reason, count },
        ) = (self.observer.reported, status)
        {
            if old == reason && count.ilog2() == previous.ilog2() {
                return;
            }
        }
        if status != self.observer.reported && self.broadcast(Update::Agent(status.event())).is_ok()
        {
            self.observer.reported = status;
            if let Some(registry) = self.registry.upgrade() {
                registry.log_observation(self.backend, status);
            }
        }
    }
}
