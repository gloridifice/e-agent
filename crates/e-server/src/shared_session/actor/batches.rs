use super::*;
use e_runtime::operation::{Attempt, Batch, Fact, Projection, Refusal};

impl Actor {
    pub(super) fn reset_dispatch(&mut self) {
        self.invalidate_private("Native binding retired");
        self.private = None;
        self.stop_attempt = None;
        self.batch_sequence = 0;
        self.scheduler.set_foreground(None);
    }

    pub(super) async fn reduce_batch(
        &mut self,
        binding: Binding,
        batch: Batch,
    ) -> anyhow::Result<()> {
        let facts = batch.checked(binding, &mut self.batch_sequence)?;
        let mut end = None;
        for Projection { key, fact } in facts {
            match fact {
                Fact::Reserved | Fact::NativeRun => {
                    let key = key.context("Missing run identity")?;
                    ensure!(
                        key.run.is_some() && self.scheduler.foreground.is_none(),
                        "Overlapping native run"
                    );
                    ensure!(
                        matches!(fact, Fact::NativeRun) && self.tasks.delivering()
                            || self
                                .log
                                .as_ref()
                                .is_some_and(|log| log.owns(Some(key.operation)))
                            || self.operations.control().is_some(),
                        "Unowned foreground operation"
                    );
                    self.scheduler.set_foreground(Some(key));
                }
                Fact::ReadinessChanged {
                    condition,
                    revision,
                    ready,
                } => self
                    .scheduler
                    .readiness(key.unwrap(), condition, revision, ready),
                Fact::ReviewRequired { .. }
                | Fact::WithdrawalAccepted { .. }
                | Fact::Withdrawn { .. } => self.withdrawal_result(key.unwrap(), fact).await?,
                Fact::Refused(_)
                    if key.map(|k| k.operation) == self.scheduler.withdrawal_attempt() =>
                {
                    self.withdrawal_result(key.unwrap(), fact).await?
                }
                Fact::Refused(reason) => {
                    if key == self.scheduler.foreground {
                        end = key;
                    }
                    self.refused(key.unwrap(), reason).await?;
                }
                Fact::Evidence(kind) => {
                    let operation = key.map(|k| k.operation);
                    if matches!(
                        *kind,
                        RuntimeEventKind::SteerDeferred
                            | RuntimeEventKind::SteerConsumed(_)
                            | RuntimeEventKind::SteerUnresolved
                    ) && (operation != self.scheduler.steer()
                        || key.and_then(|k| k.run) != self.scheduler.foreground.and_then(|k| k.run))
                    {
                        continue;
                    }
                    if operation.is_some()
                        && operation == self.scheduler.steer()
                        && matches!(
                            *kind,
                            RuntimeEventKind::SteerConsumed(_)
                                | RuntimeEventKind::SteerDeferred
                                | RuntimeEventKind::SteerUnresolved
                        )
                    {
                        self.lost_withdrawal();
                    }
                    if operation.is_some()
                        && operation == self.stop_attempt
                        && matches!(*kind, RuntimeEventKind::NativeControlFinished)
                    {
                        self.stop_attempt = None;
                        continue;
                    }
                    if key.is_some()
                        && key == self.scheduler.foreground
                        && matches!(
                            *kind,
                            RuntimeEventKind::Agent(AgentEvent::Interaction(
                                InteractionEvent::PromptSettlement { .. }
                            )) | RuntimeEventKind::NativeControlFinished
                        )
                    {
                        end = key;
                    }
                    self.evidence_event(binding, operation, *kind).await?;
                }
                Fact::Detached => end = key,
                _ => anyhow::bail!("Unexpected worker operation result"),
            }
        }
        if end.is_some() && end == self.scheduler.foreground {
            self.scheduler.set_foreground(None);
        }
        Ok(())
    }

    async fn refused(&mut self, key: Attempt, reason: Refusal) -> anyhow::Result<()> {
        let op = Some(key.operation);
        if self.stop_attempt == op || self.scheduler.interrupt_operation() == op {
            self.stop_attempt = None;
            if self.scheduler.interrupt_operation() == op {
                self.fail_handoff(&message(&reason), matches!(reason, Refusal::Uncertain(_)));
            }
            if let Refusal::Uncertain(error) = reason {
                return Err(error.into());
            }
            self.operations.retire_cancellation();
            return self.broadcast(Update::Failure(message(&reason)));
        }
        if self.scheduler.steer() == op {
            if self.scheduler.foreground.and_then(|k| k.run) != key.run {
                return Ok(());
            }
            if let Refusal::Uncertain(error) = reason {
                return Err(error.into());
            }
            self.lost_withdrawal();
            self.log
                .as_mut()
                .context("Missing steer transcript")?
                .rejection(op, RuntimeErrorKind::Rejected)
                .await?
                .context("Unowned steering refusal")?;
            if let Refusal::Failed(error) = reason {
                self.scheduler.finish_flight();
                self.fail_submission(&error.to_string(), false);
                return Ok(());
            }
            self.scheduler.refused(&reason)?;
            return self.publish_queue();
        }
        if self.owns_prompt(op) && self.operations.record().is_none() {
            if let Refusal::Uncertain(error) = reason {
                return Err(error.into());
            }
            self.log
                .as_mut()
                .context("Missing native transcript")?
                .rejection(op, RuntimeErrorKind::Rejected)
                .await?
                .context("Native prompt refusal after admission")?;
            self.scheduler.finish_flight();
            self.scheduler.clear_echo();
            self.fail_submission(&message(&reason), false);
            return Ok(());
        }
        anyhow::bail!("{}", message(&reason))
    }
}

pub(super) fn message(reason: &Refusal) -> String {
    match reason {
        Refusal::Unsupported => "This worker does not support the requested action".into(),
        Refusal::Unavailable { reason, .. } => format!("Native action unavailable: {reason:?}"),
        Refusal::Failed(error) | Refusal::Uncertain(error) => error.to_string(),
    }
}
