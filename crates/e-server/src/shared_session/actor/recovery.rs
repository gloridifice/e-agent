use super::*;
use e_runtime::shared_session::RecoveryState;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum DshRecovery {
    #[default]
    Normal,
    Held,
    CleanupVerified,
    ForceEnded,
}

impl Actor {
    pub(super) fn recovery_state(&self) -> RecoveryState {
        if self.bindings.cleanup_unconfirmed()
            || self.dsh_recovery == DshRecovery::Held
            || (self.bindings.awaiting_send() && self.native_children_unverified)
        {
            RecoveryState::CleanupUnconfirmed
        } else if self.bindings.awaiting_send() {
            RecoveryState::FreshSend
        } else if self.antigravity_work_unconfirmed()
            || self
                .operations
                .route()
                .is_some_and(|control| control.submission.is_none() && control.deadline.is_none())
            || self
                .scheduler
                .head()
                .is_some_and(|head| head.phase == SubmissionPhase::Uncertain)
        {
            RecoveryState::NeedsEnd
        } else {
            RecoveryState::Ready
        }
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
        self.retire("Conversation work was force ended; native completion was not confirmed")
            .await;
        if !self.bindings.cleanup_unconfirmed()
            && !self.native_children_unverified
            && self.dsh_recovery == DshRecovery::CleanupVerified
        {
            if let Some(binding) = force_dsh {
                self.lease
                    .as_ref()
                    .context("Missing DSH conversation lease")?
                    .retire_stopped_dsh(binding)
                    .await?;
                self.dsh_recovery = DshRecovery::ForceEnded;
            }
        }
        ensure!(
            self.recovery_state() == RecoveryState::FreshSend,
            "Previous work could not be verified as stopped. You can close this tab without deleting history."
        );
        Ok(())
    }
}
