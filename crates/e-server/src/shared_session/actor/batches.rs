use super::*;
use crate::storage::ReturnEvidence;
use e_runtime::operation::{Attempt, Batch, Fact, HoldReason, Projection, Refusal};

#[cfg(test)]
pub(super) mod tests;

#[derive(Default)]
struct BatchEnd {
    owner: Option<Attempt>,
    confirmed: bool,
}

impl Actor {
    pub(super) fn reset_dispatch(&mut self) {
        self.invalidate_private("Native binding retired");
        self.private = None;
        self.review = None;
        self.stop_attempt = None;
        self.batch_sequence = 0;
        self.reset_observation(None);
        self.tasks.retire_attempt();
        self.scheduler.reset_binding();
    }

    fn scope_batch(&self, binding: Binding, batch: &mut Batch) -> anyhow::Result<()> {
        batch.validate(binding, self.batch_sequence)?;
        let mut foreground = self.scheduler.foreground();
        let mut keep = 0;
        for i in 0..batch.facts.len() {
            let Projection { key, fact } = &batch.facts[i];
            if matches!(fact, Fact::Reserved | Fact::NativeRun) {
                let key = key.context("Missing run identity")?;
                if key.run.is_none() || foreground.is_some() {
                    continue;
                }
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
                if !owned {
                    continue;
                }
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
        let mut end = BatchEnd::default();
        for projection in batch.facts {
            if self
                .reduce_projection(binding, projection, &mut end)
                .await
                .is_err()
            {
                let _ = self.invalidate_native_head(true).await;
                self.omission(Omission::Delivery);
            }
        }
        self.batch_sequence = batch.sequence;
        let mut settled = None;
        if let Some(owner) = end.owner.filter(|key| self.scheduler.release_run(*key)) {
            if end.confirmed
                && self
                    .log
                    .as_ref()
                    .is_some_and(LiveTranscript::native_settled)
                && self.status == AgentStatus::Running
                && self.review.is_none()
                && !self.antigravity_work_unconfirmed()
                && (self.backend != BackendId::Pi || self.bindings.idle_confirmed())
            {
                self.status = AgentStatus::Idle;
                self.broadcast(Update::Agent(AgentEvent::Session(SessionEvent::Status(
                    AgentStatus::Idle,
                ))))?;
            }
            // A run end can overtake a queued Steering attempt. Its own refusal
            // still determines whether the payload ever reached the writer.
            if self.tasks.owns_delivery(Some(owner.operation)) {
                self.finish_task_delivery(false).await?;
            } else if end.confirmed {
                settled = Some(owner.operation);
            }
        }
        let result = self.reconsider();
        if result.is_ok() && end.owner.is_some() {
            self.publish_settled_native_head(settled).await;
        }
        result
    }

    async fn reduce_projection(
        &mut self,
        binding: Binding,
        Projection { key, fact }: Projection,
        end: &mut BatchEnd,
    ) -> anyhow::Result<()> {
        match fact {
            Fact::Reserved | Fact::NativeRun => self
                .scheduler
                .reserve_run(key.context("Missing run identity")?),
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
            Fact::Refused(_) if key.map(|k| k.operation) == self.scheduler.withdrawal_attempt() => {
                self.withdrawal_result(key.unwrap(), fact).await?
            }
            Fact::Refused(reason) => {
                let key = key.unwrap();
                if Some(key) == self.scheduler.foreground() {
                    if let Some(log) = &mut self.log {
                        log.discard_native_evidence();
                    }
                }
                if let Refusal::Uncertain(error) = reason {
                    if self.owns_route_control(Some(key.operation)) {
                        self.fail_route_control(
                            "Native worker did not confirm the requested route; no input was sent",
                            true,
                        );
                        self.hold_returns();
                        return Ok(());
                    }
                    if self.tasks.callback_attempt() == Some(key) {
                        return self.fail_callback_steer().await;
                    }
                    if self.scheduler.steer_attempt() == Some(key) {
                        return self.unconfirmed_steer(key.operation);
                    }
                    return Err(error.into());
                } else {
                    self.refused(key, reason).await?;
                    if Some(key) == self.scheduler.foreground() {
                        end.owner = Some(key);
                    }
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
                if let RuntimeEventKind::NativeContextSeal(seal) = kind.as_ref() {
                    if let Some(key) = key.filter(|key| {
                        key.run.is_some() && Some(*key) == self.scheduler.foreground()
                    }) {
                        if let Some(log) = &mut self.log {
                            log.record_native_seal(key.operation, *seal);
                        }
                    }
                    return Ok(());
                }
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
                    return Ok(());
                }
                if let Some(owner) = key {
                    if let RuntimeEventKind::Agent(AgentEvent::Interaction(event)) = kind.as_ref() {
                        match self.observe_review(owner, event) {
                            Ok(true) => return Ok(()),
                            Ok(false) => (),
                            Err(_) => {
                                self.omission(Omission::Decision);
                                return Ok(());
                            }
                        }
                    }
                    match kind.as_ref() {
                        RuntimeEventKind::Agent(AgentEvent::GeneratedText { id, .. })
                            if *id != owner.operation.0 =>
                        {
                            return Ok(())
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
                if matches!(*kind, RuntimeEventKind::SteerSkipped) {
                    ensure!(self.backend == BackendId::Pi, "Unexpected steering timeout");
                }
                if key.is_some() && key == self.tasks.callback_attempt() {
                    if key.and_then(|k| k.run) != self.scheduler.foreground().and_then(|k| k.run) {
                        return Ok(());
                    }
                    match *kind {
                        RuntimeEventKind::SteerConsumed(_) => {
                            self.enter_steered_callback().await?;
                        }
                        RuntimeEventKind::SteerDeferred => {
                            self.scheduler.defer_callback(None);
                            self.release_callback(ReturnEvidence::SameEndpointOnly)
                                .await?;
                        }
                        RuntimeEventKind::SteerSkipped => {
                            self.skip_callback_steer().await?;
                        }
                        RuntimeEventKind::SteerUnresolved => {
                            self.fail_callback_steer().await?;
                        }
                        _ => self.evidence_event(binding, operation, *kind).await?,
                    }
                    return Ok(());
                }
                if matches!(
                    *kind,
                    RuntimeEventKind::SteerDeferred
                        | RuntimeEventKind::SteerConsumed(_)
                        | RuntimeEventKind::SteerUnresolved
                        | RuntimeEventKind::SteerSkipped
                ) && (key.is_none() || key != self.scheduler.steer_attempt())
                {
                    return Ok(());
                }
                if matches!(*kind, RuntimeEventKind::SteerUnresolved)
                    && self.scheduler.discarded.is_none()
                {
                    if let Some(steer) = self.scheduler.steer() {
                        return self.unconfirmed_steer(steer);
                    }
                }
                if operation.is_some()
                    && operation == self.scheduler.steer()
                    && matches!(
                        *kind,
                        RuntimeEventKind::SteerConsumed(_)
                            | RuntimeEventKind::SteerDeferred
                            | RuntimeEventKind::SteerUnresolved
                            | RuntimeEventKind::SteerSkipped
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
                    return Ok(());
                }
                let mut receipt = false;
                if key.is_some() && key == self.scheduler.foreground() {
                    match kind.as_ref() {
                        RuntimeEventKind::Agent(AgentEvent::Interaction(
                            InteractionEvent::PromptSettlement {
                                request_id,
                                session_id,
                                confirmed,
                            },
                        )) => {
                            // Pi RunFinished and a proven pre-admission cancellation may
                            // have already retired this operation's transcript input.
                            if !self.log.as_ref().is_some_and(|log| {
                                log.matches(operation, request_id, session_id)
                                    || (log.session() == session_id && log.foreground_retired())
                            }) {
                                return Ok(());
                            }
                            receipt = *confirmed;
                            if !receipt {
                                if let Some(log) = &mut self.log {
                                    log.discard_native_evidence();
                                }
                            }
                        }
                        RuntimeEventKind::NativeControlFinished => end.owner = key,
                        _ => (),
                    }
                }
                self.evidence_event(binding, operation, *kind).await?;
                if receipt
                    && self
                        .log
                        .as_ref()
                        .is_some_and(|log| !log.awaiting_admission(operation.unwrap()))
                {
                    end.owner = key;
                    end.confirmed = true;
                }
            }
            Fact::Detached if key == self.scheduler.foreground() => end.owner = key,
            Fact::Detached => (),
            Fact::BranchOffered(_) => self.omission(Omission::Display),
        }
        Ok(())
    }

    fn unconfirmed_steer(&mut self, operation: OperationId) -> anyhow::Result<()> {
        self.log
            .as_mut()
            .context("Missing steering transcript")?
            .leave_steer_uncertain(operation)?;
        self.lost_withdrawal();
        self.scheduler.finish_flight();
        self.hold_returns();
        self.fail_submission(
            "Steering consumption is unknown. The message was not resent.",
            true,
        );
        Ok(())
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
        // The SDK cannot report either refusal after a possible write. A native
        // SteerDeferred, in contrast, came from the original endpoint.
        let unwritten = matches!(reason, Refusal::Unavailable { .. } | Refusal::Unsupported);
        let callback = self.tasks.callback_attempt() == Some(key);
        if callback || self.scheduler.steer_attempt() == Some(key) {
            if callback {
                if !unwritten {
                    return self.fail_callback_steer().await;
                }
                self.scheduler.defer_callback(Some(&reason));
                return self.release_callback(ReturnEvidence::Unwritten).await;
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
            if unwritten {
                ensure!(
                    self.withdraw_unwritten(key.operation, false).await?,
                    "Native prompt refusal after admission"
                );
            } else {
                self.log
                    .as_mut()
                    .context("Missing native transcript")?
                    .rejection(op, RuntimeErrorKind::Rejected)
                    .await?
                    .context("Native prompt refusal after admission")?;
            }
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
            if unwritten && self.bot.is_none() && self.assignment.is_none() {
                ensure!(
                    self.withdraw_unwritten(key.operation, true).await?,
                    "Unconfirmed callback rejection"
                );
                self.release_idle_callback().await?;
                // Health updates can overtake the refusal. A repaired link can take
                // a fresh offer; a persistent worker hold must not cause a retry loop.
                let repaired = matches!(
                    reason,
                    Refusal::Unavailable {
                        reason: HoldReason::Recovery,
                        ..
                    }
                ) && self
                    .bindings
                    .health()
                    .is_some_and(|h| h.link == e_runtime::ObservationLink::Restored);
                if !self.bindings.link_held() && !repaired {
                    self.hold_returns();
                    self.broadcast(Update::Failure(detail))?;
                }
            } else {
                self.log
                    .as_mut()
                    .context("Missing callback delivery")?
                    .rejection(op, RuntimeErrorKind::Rejected)
                    .await?
                    .context("Unconfirmed callback rejection")?;
                self.finish_task_delivery(false).await?;
            }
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
