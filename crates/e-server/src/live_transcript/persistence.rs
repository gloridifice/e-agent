use super::*;
use storage::context::TurnCoverage;

pub(super) struct Admission {
    pub id: RecordId,
    pub model: Option<storage::UsedModel>,
    pub returns: Vec<TaskReturn>,
}

pub(super) struct SettlementWrite {
    pub usage: Option<(
        e_runtime::usage_stats::Turn,
        Vec<e_runtime::usage_stats::Call>,
    )>,
}

impl LiveTranscript {
    pub(crate) fn history_incomplete(&self) -> bool {
        self.history_gap
    }

    pub(crate) fn mark_history_gap(&mut self) {
        self.history_gap = true;
        self.disable_native_proof();
    }

    pub(crate) fn native_settled(&self) -> bool {
        self.foreground_retired()
            || self
                .native_input
                .as_ref()
                .is_some_and(|input| input.settlement.is_some())
    }

    pub(crate) fn steer_write_pending(&self) -> bool {
        self.pending_steer
            .as_ref()
            .is_some_and(|input| input.receipt.is_some())
    }

    pub(crate) fn persistence_pending(&self) -> bool {
        self.steer_write_pending()
            || self
                .native_input
                .as_ref()
                .is_some_and(|input| input.admission.is_some() || input.settlement.is_some())
    }

    pub(crate) fn settling_input_returns(&self) -> bool {
        self.native_input
            .as_ref()
            .is_some_and(|input| input.returns.is_some() && input.settlement.is_some())
    }

    pub(crate) fn into_pending_history(mut self) -> Option<Self> {
        if !self.persistence_pending() {
            return None;
        }
        // Drop live projection and prompt buffers; the write path needs only the
        // original delivery evidence and records waiting behind it.
        self.activities = Default::default();
        self.history_tools = HashSet::new();
        self.partial_replies = Vec::new();
        self.pi_inputs = VecDeque::new();
        self.context = None;
        self.discard_native_evidence();
        if let Some(input) = &mut self.native_input {
            input.wire_text = String::new();
            input.usage = None;
        }
        Some(self)
    }

    pub(crate) async fn reconcile_history(&mut self) -> storage::Result<()> {
        if self.persistence_pending() {
            self.persist_steer(true).await?;
            self.persist_input(true).await?;
        }
        Ok(())
    }

    pub(super) async fn persist_steer(&mut self, retry: bool) -> storage::Result<()> {
        let Some(input) = &self.pending_steer else {
            return Ok(());
        };
        let Some(receipt) = input.receipt else {
            return Ok(());
        };
        let delivery = &input.delivery;
        let recorded = if retry {
            match (receipt, self.input_state(delivery, &input.run).await?) {
                (SteerReceipt::Consumed, DeliveryState::Accepted)
                | (SteerReceipt::Rejected, DeliveryState::Rejected) => true,
                (SteerReceipt::Skipped, DeliveryState::Uncertain) => {
                    self.skip_recorded(delivery).await?
                }
                (_, DeliveryState::Uncertain) => false,
                _ => return Err(storage::Error::Conflict("Steering delivery state changed")),
            }
        } else {
            false
        };
        if !recorded {
            match receipt {
                SteerReceipt::Consumed => {
                    let user = Record {
                        id: input.record.clone(),
                        binding: self.binding.clone(),
                        run: Some(input.run.clone()),
                        native_item: None,
                        content: RecordContent::User {
                            text: input.text.clone(),
                        },
                        attachments: Vec::new(),
                    };
                    self.conversation
                        .accept_input(delivery.clone(), user)
                        .await?;
                }
                SteerReceipt::Skipped => {
                    self.conversation
                        .skip_steer(delivery.clone(), self.binding.clone(), input.run.clone())
                        .await?
                }
                SteerReceipt::Rejected => {
                    self.conversation
                        .transition_delivery(
                            delivery.clone(),
                            DeliveryState::Uncertain,
                            DeliveryState::Rejected,
                        )
                        .await?
                }
            }
        }
        if matches!(receipt, SteerReceipt::Consumed) {
            if self.backend == BackendId::Pi && self.pi_wire_hash.is_some() {
                use sha2::{Digest, Sha256};
                let wire = input.wire_text.as_deref().unwrap_or(&input.text);
                self.pi_steering
                    .push(Sha256::digest(wire.as_bytes()).into());
            }
            self.consumed_steers.push(delivery.clone());
        }
        self.pending_steer = None;
        Ok(())
    }

    // A skip leaves the delivery Uncertain. Only its exclusion on the still-active
    // binding distinguishes an already committed quarantine from a failed write.
    async fn skip_recorded(&self, delivery: &storage::OperationId) -> storage::Result<bool> {
        let mut after = None;
        loop {
            let page = self.conversation.unsettled(after).await?;
            if page.iter().any(|row| row.operation == *delivery) {
                return Ok(false);
            }
            let Some(last) = page.last().filter(|row| row.operation < *delivery) else {
                break;
            };
            after = Some(last.operation.clone());
        }
        if self.conversation.info().await?.active_binding.as_ref() != Some(&self.binding)
            || self.conversation.requires_fresh_binding().await?
        {
            return Err(storage::Error::Conflict("Steering binding retired"));
        }
        Ok(true)
    }

    // Only reconcile local writes. The original dispatch, callbacks and user-visible
    // admission have already happened and must never run again here.
    pub(super) async fn persist_input(&mut self, retry: bool) -> storage::Result<()> {
        let Some(input) = self.native_input.as_ref() else {
            return Ok(());
        };
        if let Some(admission) = &input.admission {
            let accepted = retry
                && self.input_state(&input.delivery, &input.run).await? == DeliveryState::Accepted;
            if !accepted {
                let user = Record {
                    id: admission.id.clone(),
                    binding: self.binding.clone(),
                    run: Some(input.run.clone()),
                    native_item: input.native_anchor.clone(),
                    content: RecordContent::User {
                        text: input.text.clone(),
                    },
                    attachments: input.artifacts.clone(),
                };
                self.conversation
                    .accept_input_with_model(
                        input.delivery.clone(),
                        user,
                        admission.model.clone(),
                        input.context_excluded,
                        admission.returns.clone(),
                    )
                    .await?;
            }
            if let Some(context) = &input.context {
                self.persist_transition(
                    context,
                    DeliveryState::Uncertain,
                    DeliveryState::Consumed,
                    retry,
                )
                .await?;
                self.context = None;
            }
            self.native_input
                .as_mut()
                .expect("admitted input")
                .admission = None;
        }
        let input = self.native_input.as_mut().expect("persisting input");
        if input.state == DeliveryState::Accepted && !input.buffered.is_empty() {
            let run = input.run.clone();
            for (content, full) in std::mem::take(&mut input.buffered) {
                self.save_content(Some(run.clone()), content, full).await;
            }
        }
        let input = self.native_input.as_ref().expect("persisting input");
        let Some(finish) = &input.settlement else {
            return Ok(());
        };
        for delivery in &self.consumed_steers {
            self.persist_transition(
                delivery,
                DeliveryState::Accepted,
                DeliveryState::Settled,
                retry,
            )
            .await?;
        }
        if let Some(context) = &input.context {
            self.persist_transition(
                context,
                DeliveryState::Consumed,
                DeliveryState::Settled,
                retry,
            )
            .await?;
        }
        let coverage = if self.history_gap {
            TurnCoverage::Incomplete
        } else if input.context_excluded || input.record {
            TurnCoverage::Complete
        } else {
            TurnCoverage::CompleteBoundary
        };
        if !retry || self.input_state(&input.delivery, &input.run).await? != DeliveryState::Settled
        {
            self.conversation
                .settle_context_turn(
                    self.binding.clone(),
                    input.delivery.clone(),
                    coverage,
                    matches!(input.outcome, Some(RunOutcome::Completed)),
                    finish.usage.clone(),
                )
                .await?;
        }
        self.settled_native_head = (self.attached_native.is_some()
            && matches!(self.backend, BackendId::Codex | BackendId::Dsh)
            && input.completed_run
            && !input.record
            && !self.history_gap
            && !self.native_proof_disabled
            && matches!(input.outcome, Some(RunOutcome::Completed)))
        .then_some((input.op, input.context_seal));
        self.consumed_steers.clear();
        self.native_input = None;
        Ok(())
    }

    async fn input_state(
        &self,
        delivery: &storage::OperationId,
        expected_run: &RunId,
    ) -> storage::Result<DeliveryState> {
        match self.conversation.delivery(delivery.clone()).await? {
            Some(Delivery {
                binding,
                kind: DeliveryKind::Input { run },
                state,
                ..
            }) if binding == self.binding && run == *expected_run => Ok(state),
            _ => Err(storage::Error::Conflict("Input delivery ownership changed")),
        }
    }

    async fn persist_transition(
        &self,
        operation: &storage::OperationId,
        expected: DeliveryState,
        next: DeliveryState,
        retry: bool,
    ) -> storage::Result<()> {
        if retry {
            let row = self
                .conversation
                .delivery(operation.clone())
                .await?
                .filter(|row| row.binding == self.binding)
                .ok_or(storage::Error::Conflict("Delivery ownership changed"))?;
            if row.state == next {
                return Ok(());
            }
        }
        self.conversation
            .transition_delivery(operation.clone(), expected, next)
            .await
    }

    pub(super) async fn save_content(
        &mut self,
        run: Option<RunId>,
        content: RecordContent,
        full: Option<String>,
    ) -> Option<storage::Watermark> {
        match self.append_context(run, content, full).await {
            Ok(mark) => Some(mark),
            Err(_) => {
                self.mark_history_gap();
                None
            }
        }
    }
}
