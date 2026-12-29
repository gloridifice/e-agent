use super::*;
use e_runtime::operation::{Attempt, Batch, Fact, Projection, Refusal};

impl Actor {
    pub(super) fn reset_dispatch(&mut self) {
        self.invalidate_private("Native binding retired");
        self.private = None;
        self.review = None;
        self.stop_attempt = None;
        self.batch_sequence = 0;
        self.scheduler.callback_steer = None;
        self.scheduler.set_foreground(None);
    }

    // Validate before even preparing tool artifacts. Recheck after asynchronous publication.
    pub(super) fn scope_batch(&self, binding: Binding, batch: &mut Batch) -> anyhow::Result<()> {
        batch.validate(binding, self.batch_sequence)?;
        let mut foreground = self.scheduler.foreground;
        let mut keep = 0;
        for i in 0..batch.facts.len() {
            let Projection { key, fact } = &batch.facts[i];
            if matches!(fact, Fact::Reserved | Fact::NativeRun) {
                let key = key.context("Missing run identity")?;
                ensure!(
                    key.run.is_some() && foreground.is_none(),
                    "Overlapping native run"
                );
                let owned = if matches!(fact, Fact::NativeRun) {
                    self.tasks.delivering()
                } else {
                    self.log
                        .as_ref()
                        .is_some_and(|log| log.owns(Some(key.operation)))
                        || self
                            .operations
                            .control()
                            .is_some_and(|c| c.operation == key.operation)
                };
                ensure!(owned, "Unowned foreground operation");
                foreground = Some(key);
            } else if let Some(attempt) = *key {
                if let Some(owner) = foreground {
                    if (attempt.run.is_some() || attempt.operation == owner.operation)
                        && attempt.run != owner.run
                    {
                        continue;
                    }
                } else if attempt.run.is_some()
                    && !matches!(fact, Fact::Refused(_))
                    && Some(attempt.operation) != self.stop_attempt
                {
                    continue;
                }
            }
            batch.facts.swap(i, keep);
            keep += 1;
        }
        batch.facts.truncate(keep);
        Ok(())
    }

    pub(super) async fn reduce_batch(
        &mut self,
        binding: Binding,
        mut batch: Batch,
    ) -> anyhow::Result<()> {
        self.scope_batch(binding, &mut batch)?;
        self.batch_sequence = batch.sequence;
        let mut end = None;
        let mut failure = None;
        for Projection { key, fact } in batch.facts {
            match fact {
                Fact::Reserved | Fact::NativeRun => self.scheduler.set_foreground(key),
                Fact::ReadinessChanged {
                    condition,
                    revision,
                    ready,
                } => self
                    .scheduler
                    .readiness(key.unwrap(), condition, revision, ready),
                Fact::SteerNonRecallable => self.steer_non_recallable(key.unwrap())?,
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
                    let key = key.unwrap();
                    if let Refusal::Uncertain(error) = reason {
                        if self.scheduler.steer() == Some(key.operation)
                            && self.scheduler.foreground.and_then(|k| k.run) == key.run
                        {
                            self.log
                                .as_mut()
                                .context("Missing steering transcript")?
                                .leave_steer_uncertain(key.operation)?;
                        }
                        failure = Some(if self.owns_route_control(Some(key.operation)) {
                            anyhow::anyhow!("{} did not confirm the requested model and reasoning effort: {error}",self.backend.name())
                        } else {
                            error.into()
                        });
                    } else {
                        self.refused(key, reason).await?;
                    }
                }
                Fact::RouteConfirmed(model) => {
                    let operation = key.unwrap().operation;
                    if !self.record_readback(operation, Ok(model.clone())) {
                        self.confirm_route(operation, Some(&model)).await?;
                    }
                }
                Fact::ControlAccepted => self.accept_control(key.unwrap().operation, false),
                Fact::ControlUnconfirmed => {
                    if self
                        .operations
                        .control()
                        .is_some_and(|c| c.operation == key.unwrap().operation)
                    {
                        self.control_unconfirmed("Native control state is unconfirmed")?;
                    }
                }
                Fact::ReplyWritten => {
                    self.finish_continuation(key.unwrap().operation, None)?;
                }
                Fact::Evidence(kind) => {
                    let operation = key.map(|k| k.operation);
                    if let RuntimeEventKind::SteerWithdrawalUnconfirmed { target } = *kind {
                        if self.scheduler.withdrawal_attempt() == operation
                            && self.scheduler.steer() == Some(target)
                        {
                            self.lost_withdrawal();
                            self.broadcast(Update::Notice(
                                "The run stopped without confirming withdrawal.".into(),
                            ))?;
                        }
                        continue;
                    }
                    if let Some(owner) = key {
                        if let RuntimeEventKind::Agent(AgentEvent::Interaction(event)) =
                            kind.as_ref()
                        {
                            if self.observe_review(owner, event)? {
                                continue;
                            }
                        }
                        match kind.as_ref() {
                            RuntimeEventKind::Agent(AgentEvent::GeneratedText { id, .. })
                                if *id != owner.operation.0 =>
                            {
                                continue
                            }
                            RuntimeEventKind::Agent(AgentEvent::Mcp(_)) => {
                                self.finish_continuation(owner.operation, None)?;
                            }
                            RuntimeEventKind::NativeControlFinished => {
                                self.accept_control(owner.operation, true)
                            }
                            _ => (),
                        }
                    }
                    if operation.is_some() && operation == self.scheduler.callback_steer {
                        if key.and_then(|k| k.run) != self.scheduler.foreground.and_then(|k| k.run)
                        {
                            continue;
                        }
                        match *kind {
                            RuntimeEventKind::SteerConsumed(_) => {
                                self.scheduler.callback_steer = None;
                                self.enter_steered_callback().await?;
                            }
                            RuntimeEventKind::SteerDeferred => {
                                self.scheduler.defer_callback(None);
                                self.release_callback().await?;
                            }
                            RuntimeEventKind::SteerUnresolved => {
                                self.fail_callback_steer().await?;
                            }
                            _ => self.evidence_event(binding, operation, *kind).await?,
                        }
                        continue;
                    }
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
                        && matches!(
                            *kind,
                            RuntimeEventKind::NativeControlFinished
                                | RuntimeEventKind::Agent(AgentEvent::Interaction(
                                    InteractionEvent::CommandResult { .. }
                                ))
                        )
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
                Fact::BranchOffered(_) => anyhow::bail!("Unrequested native branch offer"),
            }
        }
        if let Some(owner) = end.filter(|key| Some(*key) == self.scheduler.foreground) {
            self.scheduler.set_foreground(None);
            // A terminal run cannot supply missing callback evidence later.
            if self.scheduler.callback_steer.is_some() {
                self.fail_callback_steer().await?;
            }
            if self.tasks.owns_delivery(Some(owner.operation)) {
                self.finish_task_delivery(false).await?;
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        self.reconsider()
    }

    async fn refused(&mut self, key: Attempt, reason: Refusal) -> anyhow::Result<()> {
        let op = Some(key.operation);
        if self.stop_attempt == op || self.scheduler.interrupt_operation() == op {
            self.work.user_stop = false;
            self.stop_attempt = None;
            if self.scheduler.interrupt_operation() == op {
                self.fail_handoff(&message(&reason), false);
            }
            self.operations.retire_cancellation();
            return self.broadcast(Update::Failure(message(&reason)));
        }
        let callback = self.scheduler.callback_steer == op;
        if callback || self.scheduler.steer() == op {
            if !callback && self.scheduler.foreground.and_then(|k| k.run) != key.run {
                return Ok(());
            }
            if !callback {
                self.lost_withdrawal();
                self.log
                    .as_mut()
                    .context("Missing steer transcript")?
                    .rejection(op, RuntimeErrorKind::Rejected)
                    .await?
                    .context("Unowned steering refusal")?;
            }
            if let Refusal::Failed(error) = reason {
                if callback {
                    return self.fail_callback_steer().await;
                }
                self.scheduler.finish_flight();
                self.fail_submission(&error.to_string(), false);
                return Ok(());
            }
            if callback {
                self.scheduler.defer_callback(Some(&reason));
                return self.release_callback().await;
            }
            self.scheduler.refused(&reason)?;
            return self.publish_queue();
        }
        if self.owns_prompt(op) && self.operations.record().is_none() {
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
        let detail = message(&reason);
        if self.refuse_control(key.operation, &reason).await? {
            return Ok(());
        }
        if self.answer_refused(key.operation, &detail)?
            || self.finish_continuation(key.operation, Some(detail.clone()))?
        {
            return Ok(());
        }
        if self.owns_route_control(op) {
            self.fail_route_control(&detail, false);
        } else if self
            .operations
            .mcp()
            .is_some_and(|owner| owner.operation == key.operation)
        {
            self.clear_mcp(Some(&detail))?;
        } else if self.bot_wake(op) && !self.tasks.owns_delivery(op) {
            self.log
                .as_mut()
                .context("Missing Bot result transcript")?
                .rejection(op, RuntimeErrorKind::Rejected)
                .await?
                .context("Unconfirmed Bot result rejection")?;
            self.broadcast(Update::Failure(
                "Bot result was not accepted; inspect task status. It will not be replayed.".into(),
            ))?;
        } else if self.tasks.owns_delivery(op) {
            self.log
                .as_mut()
                .context("Missing callback delivery")?
                .rejection(op, RuntimeErrorKind::Rejected)
                .await?
                .context("Unconfirmed callback rejection")?;
            self.finish_task_delivery(false).await?;
        } else if !self.record_readback(key.operation, Err(detail.clone()))
            && !self
                .record_rejected(
                    op,
                    &e_runtime::RuntimeError::new(RuntimeErrorKind::Rejected, detail),
                )
                .await?
        {
            self.finish_text(key.operation.0, None).await;
        }
        Ok(())
    }
}

pub(super) fn message(reason: &Refusal) -> String {
    match reason {
        Refusal::Unsupported => "This worker does not support the requested action".into(),
        Refusal::Unavailable { reason, .. } => format!("Native action unavailable: {reason:?}"),
        Refusal::Failed(error) | Refusal::Uncertain(error) => error.to_string(),
    }
}
