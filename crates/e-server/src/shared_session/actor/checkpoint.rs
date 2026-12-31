use super::*;
use crate::{history::context, storage::context::MAX_SUMMARY_BYTES};

impl Actor {
    pub(super) async fn invalidate_native_head(
        &mut self,
        scope_changed: bool,
    ) -> crate::storage::Result<()> {
        if let Some(log) = &mut self.log {
            if scope_changed {
                log.disable_native_proof();
            }
            log.invalidate_native_head().await?;
        }
        Ok(())
    }

    fn native_proof_healthy(&self) -> bool {
        !self.temporary
            && self.bot.is_none()
            && self.assignment.is_none()
            && !self.bindings.cleanup_unconfirmed()
            && !self.bindings.link_held()
            && !self.bindings.health().is_some_and(|health| {
                health.missing_evidence
                    || health
                        .gap
                        .is_some_and(|gap| gap != e_runtime::ObservationGap::Display)
            })
            && !self.native_children_unverified
            && self.stop_attempt.is_none()
            && self.operations.cancellation().is_none()
    }

    pub(super) async fn publish_settled_native_head(&mut self, operation: Option<OperationId>) {
        let eligible = self.native_proof_healthy()
            && self.review.is_none()
            && self.approval.is_none()
            && self.question.is_none()
            && self.follow_up_question.is_none()
            && !self.tasks.delivering()
            && !self.tasks.repairing_returns();
        let Some(log) = &mut self.log else { return };
        let Some((native, seal)) = log.take_settled_native_head(operation.filter(|_| eligible))
        else {
            return;
        };
        if log.publish_native_head(native, Some(seal)).await.is_err() {
            let _ = log.invalidate_native_head().await;
            self.omission(Omission::History);
        }
    }

    pub(super) async fn save_pi_head(&mut self, callback: Option<[u8; 32]>) {
        let healthy = self.native_proof_healthy();
        let Some(log) = self.log.as_mut() else { return };
        if !healthy || !log.switch_ready() || log.history_incomplete() {
            log.discard_pi_run_proof();
            return;
        }
        if pi::save_native(
            self.lease.as_ref().expect("active lease"),
            &self.cwd,
            log,
            callback,
        )
        .await
        .is_err()
        {
            log.discard_pi_run_proof();
            let _ = log.invalidate_native_head().await;
            if let Some(registry) = self.registry.upgrade() {
                registry.log_continuation(
                    self.backend,
                    false,
                    super::super::diagnostics::ContinuationReason::PublicationFailed,
                    std::time::Duration::ZERO,
                    0,
                );
            }
        }
    }

    pub(super) async fn advance_native_checkpoint(&mut self) {
        if self.native_compaction.is_none()
            || self.live.compacting()
            || self.status != AgentStatus::Idle
            || (self.backend == BackendId::Pi && !self.bindings.idle_confirmed())
            || self.operations.control().is_some()
            || !self.log.as_ref().is_some_and(LiveTranscript::switch_ready)
        {
            return;
        }
        let evidence = self.native_compaction.take().expect("pending compaction");
        if self
            .log
            .as_ref()
            .is_some_and(LiveTranscript::history_incomplete)
        {
            self.omission(Omission::History);
            return;
        }
        // Manual compaction can settle without a prompt or RunFinished.
        if self
            .log
            .as_ref()
            .is_some_and(|log| log.pi_compaction.is_some())
            && !self.tasks.coordinator.awaiting_receipt()
        {
            self.save_pi_head(None).await;
        }
        if let Err(error) = self.native_checkpoint(evidence).await {
            let _ = self.broadcast(Update::Failure(format!(
                "Native compaction finished, but no conversation checkpoint was saved: {error}. Original history remains available."
            )));
        }
    }

    async fn native_checkpoint(
        &mut self,
        evidence: e_runtime::NativeCompaction,
    ) -> anyhow::Result<()> {
        let owner = self
            .log
            .as_ref()
            .context("Missing application transcript")?
            .task_parent()
            .0;
        let lease = self.lease.as_ref().context("Missing conversation lease")?;
        let identity = evidence
            .identity
            .context("The completed native compaction has no stable receipt")?;
        if lease
            .matches_native_checkpoint(owner.clone(), identity, None)
            .await?
        {
            return Ok(());
        }
        if let Some(native) = evidence.reusable.filter(|native| {
            !native.text.trim().is_empty() && native.text.len() <= MAX_SUMMARY_BYTES
        }) {
            let source = lease
                .compaction_source(owner.clone(), Some(native.retained_user.clone()))
                .await;
            match source {
                Ok(source) => {
                    let prior_matches = match &native.prior {
                        Some((id, text)) => match &source.previous {
                            Some(cp) if cp.summary == *text => {
                                lease
                                    .matches_native_checkpoint(owner.clone(), *id, Some(cp.covered))
                                    .await?
                            }
                            _ => false,
                        },
                        None => true,
                    };
                    if prior_matches
                        && context::matches_native_prefix(lease, &source, &native).await?
                    {
                        lease
                            .commit_checkpoint(owner, source, native.text, Some(identity))
                            .await?;
                        return self.broadcast(Update::Notice("Conversation checkpoint saved. New bindings can use it; original history remains available.".into()));
                    }
                }
                Err(crate::storage::Error::Missing(_) | crate::storage::Error::Conflict(_)) => (),
                Err(error) => return Err(error.into()),
            }
        }
        let turns = context::fallback_turns().await;
        if lease.commit_omission(owner, identity, turns).await? {
            self.broadcast(Update::Notice(format!("Conversation history fallback: keeping up to {turns} recent turns and all later messages. Original records remain available.")))?;
        }
        Ok(())
    }
}
