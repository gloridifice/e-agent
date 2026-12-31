use super::{super::Omission, Actor, TaskId, TaskReturn, Tasks, Update};
use crate::{
    delegation::{CallbackReceipt, TerminalWrite},
    live_transcript::ReturnWithdrawal,
    storage::{BindingId, Record, RecordContent, RecordId, Watermark},
};
use anyhow::Context;
use std::{collections::VecDeque, time::Duration};
use tokio::time::Instant;

struct ProducerWrite {
    terminal: TerminalWrite,
    retry_at: Instant,
    wake_budget: u8,
    retire: bool,
    grouped: bool,
}

struct BatchWrite {
    id: RecordId,
    binding: BindingId,
    rows: Vec<TaskReturn>,
}

struct SilenceWrite {
    remove: Option<Watermark>,
    add: Option<(BindingId, TaskId)>,
}

#[derive(Default)]
pub(super) struct CallbackWrites {
    // Each failed terminal transition still occupies a child or command admission slot.
    producers: VecDeque<ProducerWrite>,
    // Each receipt still owns at least one Delivered row under the store's outstanding task limit.
    receipts: VecDeque<CallbackReceipt>,
    withdrawal: Option<ReturnWithdrawal>,
    pub(super) refresh: bool,
    pub(super) retiring: bool,
    batches: VecDeque<BatchWrite>,
    silence: Option<SilenceWrite>,
    trailing: Option<Watermark>,
}

impl CallbackWrites {
    pub(super) fn defer_producer(&mut self, terminal: TerminalWrite, retire: bool, grouped: bool) {
        self.producers.push_back(ProducerWrite {
            terminal,
            retry_at: Instant::now(),
            wake_budget: 5,
            retire,
            grouped,
        });
    }

    pub(super) fn repairing_producers(&self) -> bool {
        self.producers.iter().any(|p| p.wake_budget > 0)
    }

    pub(super) fn producer_ids(&self) -> impl Iterator<Item = &TaskId> {
        self.producers.iter().map(|p| &p.terminal.id)
    }

    pub(super) fn retire_producer(&mut self, id: &TaskId) {
        if let Some(write) = self.producers.iter_mut().find(|p| p.terminal.id == *id) {
            write.retire = true;
        }
    }

    pub(super) fn settling(&self) -> bool {
        self.retiring || self.withdrawal.is_some() || !self.receipts.is_empty()
    }

    pub(super) fn releasing(&self) -> bool {
        self.withdrawal.is_some() || self.receipts.iter().any(CallbackReceipt::releases)
    }

    fn silent_batch(&self) -> Option<&TaskId> {
        self.silence.as_ref()?.add.as_ref().map(|(_, batch)| batch)
    }

    fn silence_waits_for_receipt(&self) -> bool {
        self.silent_batch()
            .is_some_and(|batch| self.receipts.iter().any(|r| &r.batch == batch))
    }
}

impl Tasks {
    pub(in crate::shared_session::actor) fn repairing_returns(&self) -> bool {
        self.offer_retry.is_some()
            || self.writes.refresh
            || self.writes.settling()
            || self.writes.repairing_producers()
            || self.watches.writing()
    }
}

impl Actor {
    pub(in crate::shared_session::actor) async fn withdraw_unwritten(
        &mut self,
        operation: e_runtime::OperationId,
        callback: bool,
    ) -> anyhow::Result<bool> {
        let log = self.log.as_mut().context("Missing native transcript")?;
        let Some(write) = log.take_unwritten_return(operation, callback)? else {
            return Ok(log
                .rejection(Some(operation), e_runtime::RuntimeErrorKind::Rejected)
                .await?
                .is_some());
        };
        // Only one input can own a return claim. A pending withdrawal fences the next one.
        self.tasks.writes.withdrawal = Some(write);
        let owned = self.persist_withdrawal().await;
        self.refresh_after_writes().await;
        Ok(owned)
    }

    async fn persist_withdrawal(&mut self) -> bool {
        let Some(write) = &self.tasks.writes.withdrawal else {
            return true;
        };
        match write
            .commit(self.lease.as_ref().expect("input lease"))
            .await
        {
            Ok(dismissed) => {
                self.tasks.writes.refresh |= matches!(write, ReturnWithdrawal::Bundle(..));
                self.tasks.writes.withdrawal = None;
                if self.discard_callbacks(dismissed).is_err() {
                    self.omission(Omission::Display);
                }
            }
            Err(crate::storage::Error::Conflict(_)) => {
                self.tasks.writes.withdrawal = None;
                self.omission(Omission::Delivery);
                return false;
            }
            Err(_) => self.omission(Omission::History),
        }
        true
    }

    pub(super) async fn commit_callback(
        &mut self,
        mut receipt: CallbackReceipt,
    ) -> anyhow::Result<bool> {
        let discarded = std::mem::take(&mut receipt.discarded);
        let committed = self.persist_callback_receipt(receipt).await;
        self.refresh_after_writes().await;
        self.discard_callbacks(discarded)?;
        Ok(committed)
    }

    async fn persist_callback_receipt(&mut self, receipt: CallbackReceipt) -> bool {
        let lease = self.lease.as_ref().expect("callback lease");
        match receipt.commit(lease).await {
            Ok(dismissed) => {
                if let Some(callback) = receipt.pi_callback {
                    self.save_pi_head(Some(callback)).await;
                }
                if receipt.releases() {
                    self.tasks.writes.refresh = true;
                    if self.discard_callbacks(dismissed).is_err() {
                        self.omission(Omission::Display);
                    }
                }
                return true;
            }
            // A retired or changed attempt cannot be settled against a newer claim.
            Err(crate::storage::Error::Conflict(_)) => {
                if self.tasks.writes.silent_batch() == Some(&receipt.batch) {
                    self.tasks.writes.silence = None;
                }
                if self
                    .tasks
                    .callback
                    .as_ref()
                    .is_some_and(|c| c.batch == receipt.batch)
                {
                    self.fail_callback_display();
                }
                self.omission(Omission::Delivery);
            }
            Err(_) => {
                self.tasks.writes.receipts.push_back(receipt);
                self.omission(Omission::History);
            }
        }
        false
    }

    fn callback_binding(&self) -> BindingId {
        self.log
            .as_ref()
            .expect("callback transcript")
            .task_parent()
            .0
    }

    pub(super) async fn save_callback_batch(&mut self, rows: &[TaskReturn]) {
        // Display failures must not hold native work. Bound the backlog even if the
        // ledger keeps settling callbacks while the transcript is unavailable.
        const MAX_BATCHES: usize = 32;
        let Some(id) = (self.tasks.writes.batches.len() < MAX_BATCHES)
            .then(RecordId::random)
            .and_then(Result::ok)
        else {
            self.fail_callback_display();
            self.omission(Omission::History);
            return;
        };
        self.tasks.writes.batches.push_back(BatchWrite {
            id,
            binding: self.callback_binding(),
            rows: rows.to_vec(),
        });
        self.flush_callback_history().await;
    }

    pub(super) async fn update_callback_silence(&mut self, batch: Option<TaskId>) {
        let remove = self.tasks.writes.trailing;
        let add = batch.map(|batch| (self.callback_binding(), batch));
        self.tasks.writes.silence =
            (remove.is_some() || add.is_some()).then_some(SilenceWrite { remove, add });
        self.flush_callback_history().await;
    }

    pub(in crate::shared_session::actor) fn seal_callback_sequence(&mut self) {
        self.tasks.writes.trailing = None;
        self.tasks.writes.silence = None;
    }

    async fn flush_callback_history(&mut self) {
        let Some(lease) = &self.lease else { return };
        let writes = &mut self.tasks.writes;
        while let Some(batch) = writes.batches.front() {
            let record = Record {
                id: batch.id.clone(),
                binding: batch.binding.clone(),
                run: None,
                native_item: None,
                content: RecordContent::CallbackBatch {
                    rows: batch.rows.clone(),
                },
                attachments: Vec::new(),
            };
            if lease.append(record).await.is_err() {
                self.omission(Omission::History);
                return;
            }
            writes.batches.pop_front();
        }
        let Some(silence) = &writes.silence else {
            return;
        };
        if writes.silence_waits_for_receipt() {
            return;
        }
        let remove = silence.remove;
        let Ok(add) = lease
            .update_callback_silence(remove, silence.add.clone())
            .await
        else {
            self.omission(Omission::History);
            return;
        };
        writes.trailing = add;
        writes.silence = None;
        if self
            .broadcast(Update::CallbackSilence {
                remove: remove.map(Watermark::sequence),
                add: add.map(Watermark::sequence),
            })
            .is_err()
        {
            self.omission(Omission::Display);
        }
    }

    async fn refresh_after_writes(&mut self) {
        if self.tasks.writes.refresh && self.refresh_returns().await.is_err() {
            self.omission(Omission::History);
        }
    }

    pub(super) async fn reconcile_producers(&mut self, closing: bool) {
        for _ in 0..self.tasks.writes.producers.len() {
            let mut write = self.tasks.writes.producers.pop_front().unwrap();
            if !closing && Instant::now() < write.retry_at {
                self.tasks.writes.producers.push_back(write);
                continue;
            }
            let id = &write.terminal.id;
            match write.terminal.retry().await {
                Ok(()) => {
                    if write.retire {
                        let lease = self.lease.as_ref().expect("task lease");
                        if lease.retire_task_result(id.clone()).await.is_err() {
                            self.tasks.stopping.insert(id.as_str().into());
                        } else {
                            self.tasks.stopping.remove(id.as_str());
                            continue;
                        }
                    } else {
                        self.tasks.writes.refresh = true;
                        if !write.grouped || self.reconcile_batch_displays(id).await.is_ok() {
                            continue;
                        }
                    }
                }
                Err(crate::storage::Error::Conflict(_)) => {
                    self.tasks.stopping.remove(id.as_str());
                    let _ = self.discard_callbacks(vec![id.clone()]);
                    self.omission(Omission::Delivery);
                    continue;
                }
                Err(_) => {}
            }
            self.omission(Omission::History);
            // Bound automatic wakes and the idle hold. Keep the evidence for later
            // actor activity and a final local attempt before the lease is released.
            write.wake_budget = write.wake_budget.saturating_sub(1);
            if write.wake_budget == 0 && self.assignment.is_some() && !write.retire {
                // The assignment can now settle as uncertain. A late save cannot wake its successor.
                write.retire = true;
                let _ = self.discard_callbacks(vec![id.clone()]);
            }
            write.retry_at = Instant::now() + Duration::from_secs(2);
            self.tasks.writes.producers.push_back(write);
            if !closing {
                break;
            }
        }
    }

    pub(in crate::shared_session::actor) async fn reconcile_callback_writes(&mut self) {
        if self
            .tasks
            .offer_retry
            .is_some_and(|at| Instant::now() >= at)
        {
            self.tasks.offer_retry = None;
        }
        self.reconcile_producers(false).await;
        // Rotate a failed write once per wakeup without starving unrelated settlements.
        self.persist_withdrawal().await;
        for _ in 0..self.tasks.writes.receipts.len() {
            let receipt = self.tasks.writes.receipts.pop_front().unwrap();
            if !self.persist_callback_receipt(receipt).await {
                break;
            }
        }
        self.reconcile_watches().await;
        self.refresh_after_writes().await;
        // Retiring Delivered rows first would invalidate the original attempt evidence.
        if self.tasks.writes.retiring
            && self.tasks.writes.receipts.is_empty()
            && self.tasks.writes.withdrawal.is_none()
            && self.finish_return_retirement().await.is_err()
        {
            self.omission(Omission::History);
        }
        self.flush_callback_history().await;
    }
}
