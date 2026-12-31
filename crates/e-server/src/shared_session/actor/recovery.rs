use super::*;
use e_runtime::shared_session::RecoveryState;

#[cfg(test)]
mod tests;

pub(super) type DshRecovery = Box<dyn DshDisposition>;
pub(super) trait DshDisposition: Send + Sync + 'static {
    fn automatic(&self) -> bool {
        false
    }
    fn holds_cleanup(&self) -> bool {
        false
    }
    fn verified(&self) -> Option<DshRecovery> {
        None
    }
    fn can_retire_stopped(&self) -> bool {
        false
    }
}
pub(super) struct Normal;
pub(super) struct Held;
struct CleanupVerified;
struct ForceEnded;
impl DshDisposition for Normal {
    fn automatic(&self) -> bool {
        true
    }
}
impl DshDisposition for Held {
    fn holds_cleanup(&self) -> bool {
        true
    }
    fn verified(&self) -> Option<DshRecovery> {
        Some(Box::new(CleanupVerified))
    }
}
impl DshDisposition for CleanupVerified {
    fn can_retire_stopped(&self) -> bool {
        true
    }
}
impl DshDisposition for ForceEnded {}

// The retired transcript can finish local writes, but is never a live operation owner.
pub(super) struct RetiredHistory {
    log: LiveTranscript,
    hold_until: Instant,
    defer_returns: bool,
}

impl Actor {
    pub(super) fn history_pending(&self) -> bool {
        self.retired_history.is_some()
            || self
                .log
                .as_ref()
                .is_some_and(LiveTranscript::persistence_pending)
    }

    pub(super) fn history_holds_shutdown(&self) -> bool {
        self.retired_history
            .as_ref()
            .is_some_and(|history| Instant::now() < history.hold_until)
    }

    pub(super) async fn mark_failed_binding(&mut self) -> crate::storage::Result<()> {
        if let (Some(lease), Some(log)) = (&self.lease, &self.log) {
            if self.backend == BackendId::Dsh
                && !lease
                    .unsettled(None)
                    .await
                    .is_ok_and(|entries| entries.is_empty())
            {
                self.dsh_recovery = Box::new(Held);
            }
            if !log.persistence_pending() {
                lease
                    .retire_failed_binding(log.task_parent().0, false)
                    .await?;
            }
        }
        Ok(())
    }

    pub(super) fn retire_transcript(&mut self) {
        if let Some(log) = self
            .log
            .take()
            .and_then(LiveTranscript::into_pending_history)
        {
            debug_assert!(self.retired_history.is_none());
            self.retired_history = Some(Box::new(RetiredHistory {
                log,
                hold_until: Instant::now() + HISTORY_RETRY * 5,
                defer_returns: false,
            }));
        }
    }

    pub(super) async fn retire_parent_returns(&mut self) -> anyhow::Result<()> {
        if let Some(history) = self
            .retired_history
            .as_mut()
            .filter(|h| h.log.settling_input_returns() && !self.tasks.delivering())
        {
            // Revoke the endpoint now. Retiring its Delivered rows before the atomic
            // input settlement would invalidate the original claim.
            self.tasks.coordinator.retire_parent();
            self.tasks.receiver_deadline = None;
            history.defer_returns = true;
            return Ok(());
        }
        self.retire_returns().await
    }

    pub(super) async fn reconcile_history(&mut self) -> anyhow::Result<()> {
        let Some(history) = &mut self.retired_history else {
            if let Some(log) = &mut self.log {
                log.reconcile_history().await?;
            }
            return Ok(());
        };
        let lease = self.lease.as_ref().expect("retired transcript lease");
        let binding = history.log.task_parent().0;
        if lease.info().await?.active_binding.as_ref() != Some(&binding) {
            self.retired_history = None;
            self.history_conflict();
            anyhow::bail!("The history binding changed");
        }
        let defer_returns = history.defer_returns;
        match history.log.reconcile_history().await {
            Ok(()) => lease.retire_failed_binding(binding, false).await?,
            // An invalidated attempt cannot be reconstructed or settled against a new claim.
            Err(crate::storage::Error::Conflict(_)) => self.history_conflict(),
            Err(error) => return Err(error.into()),
        }
        self.retired_history = None;
        if defer_returns {
            self.retire_returns().await?;
        }
        Ok(())
    }

    pub(super) fn orphaned_route(&self) -> bool {
        self.operations
            .route()
            .is_some_and(|control| control.submission.is_none() && control.deadline.is_none())
    }

    pub(super) fn recovery_state(&self) -> RecoveryState {
        let cleanup_hold = self.dsh_recovery.holds_cleanup()
            || (self.bindings.awaiting_send() && self.native_children_unverified);
        let unresolved_work = self.antigravity_work_unconfirmed()
            || self.orphaned_route()
            || self
                .scheduler
                .head()
                .is_some_and(|head| head.phase == SubmissionPhase::Uncertain);
        self.bindings.recovery_state(cleanup_hold, unresolved_work)
    }

    pub(super) fn publish_recovery(&mut self) -> anyhow::Result<()> {
        let state = self.recovery_state();
        if self.reported_recovery.is_none()
            && state == RecoveryState::Ready
            && self.bindings.worker().is_none()
        {
            return Ok(());
        }
        if self.reported_recovery != Some(state) {
            self.broadcast(Update::Agent(state.event()))?;
            self.reported_recovery = Some(state);
        }
        Ok(())
    }

    pub(super) async fn force_end(&mut self) -> anyhow::Result<()> {
        ensure!(
            !self.operations.shell(),
            "Stop the frontend's local shell first"
        );
        let tasks_live = self.tasks.coordinator.has_live_children();
        ensure!(
            self.bindings.worker().is_some() || tasks_live || !self.btw.is_empty(),
            "No live conversation work to force end"
        );
        let force_dsh = if self.backend == BackendId::Dsh {
            self.log.as_ref().map(|log| log.task_parent().0)
        } else {
            None
        };
        self.suppress_returns().await?;
        self.scheduler.discard_waiting_tail();
        if self.scheduler.prompt().is_none()
            && self.scheduler.steer().is_none()
            && self.operations.record().is_none()
        {
            if let Some(head) = self.scheduler.head().filter(|head| {
                !matches!(
                    head.phase,
                    SubmissionPhase::Dispatched | SubmissionPhase::Uncertain
                )
            }) {
                self.scheduler.remove(head.id);
            }
        }
        self.btw.stop();
        if let Some(worker) = self.bindings.worker() {
            worker.request_shutdown();
        }
        while let Some(result) = self.btw.next().await {
            self.finish_btw(result).await;
        }
        self.btw = Default::default();
        self.stop_tasks().await?;
        self.retire("Conversation work was force ended; native completion was not confirmed")
            .await;
        if !self.bindings.cleanup_unconfirmed()
            && !self.native_children_unverified
            && self.dsh_recovery.can_retire_stopped()
        {
            if let Some(binding) = force_dsh {
                self.lease
                    .as_ref()
                    .context("Missing DSH conversation lease")?
                    .retire_stopped_dsh(binding)
                    .await?;
                self.dsh_recovery = Box::new(ForceEnded);
            }
        }
        ensure!(
            self.recovery_state() == RecoveryState::FreshSend,
            "Previous work could not be verified as stopped. A new message will not retry it."
        );
        Ok(())
    }
}
