use super::*;
use e_runtime::operation::{Attempt, Fact, Revoker, Scope, Target};

pub(super) struct Pending {
    pub owner: (u64, u64),
    pub request: Option<u64>,
    pub operation: OperationId,
    pub deadline: Instant,
    pub revoke: Revoker,
    withdrawal: Option<Withdrawal>,
}

struct Withdrawal {
    key: Attempt,
    target: OperationId,
    submission: u64,
    approved: bool,
    prior: SubmissionPhase,
}

impl Pending {
    pub(super) fn new(
        owner: (u64, u64),
        request: u64,
        operation: OperationId,
        revoke: Revoker,
    ) -> Self {
        Self {
            owner,
            request: Some(request),
            operation,
            deadline: Instant::now() + Duration::from_secs(15),
            revoke,
            withdrawal: None,
        }
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.request.map(|_| self.deadline)
    }
}

impl Actor {
    pub(super) fn private_reply(&mut self, error: Option<String>) -> bool {
        let Some(wait) = self.private.as_mut() else {
            return false;
        };
        let Some(id) = wait.request.take() else {
            return false;
        };
        let client = wait.owner.0;
        self.reply(client, id, error);
        true
    }

    pub(super) fn expire_private(&mut self) {
        if self
            .private
            .as_ref()
            .and_then(Pending::deadline)
            .is_some_and(|due| due <= Instant::now())
        {
            self.invalidate_private("Native action timed out; outcome is unconfirmed");
        }
    }

    pub(super) fn invalidate_private(&mut self, reason: &str) {
        self.scheduler.invalidate_review();
        if let Some(wait) = &self.private {
            if wait.withdrawal.is_some() || wait.request.is_some() {
                wait.revoke.revoke();
            }
            self.private_reply(Some(reason.into()));
        }
    }

    pub(super) fn withdraw(
        &mut self,
        owner: (u64, u64),
        id: u64,
        submission: u64,
        confirmation: Option<[u8; 16]>,
    ) -> anyhow::Result<()> {
        ensure!(
            self.private.is_none() && !self.bindings.cleanup_unconfirmed(),
            "Wait for the pending native action"
        );
        let scheduler::Cancellation::Withdraw(target) = self.scheduler.cancellation(submission)?
        else {
            anyhow::bail!("No live steering target")
        };
        let prior = self
            .scheduler
            .target(submission, PromptDelivery::Asap)?
            .phase;
        let run = self
            .scheduler
            .foreground()
            .context("Steering run retired")?;
        let approved = confirmation.is_some();
        let ids = confirmation
            .map(|token| self.scheduler.confirm_withdrawal(owner, submission, token))
            .transpose()?
            .unwrap_or_default();
        let operation = self.next_operation()?;
        let (revoke, auth) = Revoker::issue(
            run.binding,
            operation,
            Scope::Withdraw {
                target,
                group: approved,
            },
        );
        let mut pending = Pending::new(owner, id, operation, revoke);
        pending.withdrawal = Some(Withdrawal {
            key: Attempt { operation, ..run },
            target,
            submission,
            approved,
            prior,
        });
        self.bindings
            .worker()
            .context("No active worker")?
            .command_sender()
            .try_submit(
                CommandEnvelope {
                    operation,
                    command: RuntimeCommand::CancelSteer { target },
                },
                Target::Run(run.run.context("Missing steering run")?),
                Some(auth),
                None,
            )?;
        self.private = Some(pending);
        self.scheduler.begin_withdrawal(operation);
        self.scheduler.clearing(ids);
        self.phase(SubmissionPhase::CancellingSteer)
    }

    pub(super) fn steer_non_recallable(&mut self, key: Attempt) -> anyhow::Result<()> {
        if self.scheduler.steer() != Some(key.operation)
            || key.run != self.scheduler.foreground().and_then(|k| k.run)
        {
            return Ok(());
        }
        if let Some(withdrawal) = self.private.as_mut().and_then(|p| p.withdrawal.as_mut()) {
            if withdrawal.target == key.operation {
                withdrawal.prior = SubmissionPhase::Dispatched;
            }
        } else {
            self.phase(SubmissionPhase::Dispatched)?;
        }
        Ok(())
    }

    pub(super) fn lost_withdrawal(&mut self) {
        if self
            .private
            .as_ref()
            .is_some_and(|w| w.withdrawal.is_some())
        {
            self.invalidate_private("Steering target is no longer pending");
            self.private = None;
        }
    }

    pub(super) async fn withdrawal_result(
        &mut self,
        key: Attempt,
        fact: Fact,
    ) -> anyhow::Result<()> {
        self.expire_private();
        let Some(wait) = self.private.as_ref() else {
            return Ok(());
        };
        let Some(w) = wait
            .withdrawal
            .as_ref()
            .filter(|w| w.key == key && self.scheduler.steer() == Some(w.target))
        else {
            return Ok(());
        };
        let prior = w.prior;
        match fact {
            Fact::WithdrawalAccepted { target } if target == w.target => {
                self.private_reply(None);
                return Ok(());
            }
            Fact::Withdrawn { target } if target == w.target => {
                self.log
                    .as_mut()
                    .context("Missing withdrawal transcript")?
                    .rejection(Some(target), RuntimeErrorKind::Rejected)
                    .await?
                    .context("Missing withdrawal delivery")?;
                self.scheduler.defer_steer(Some(key.operation))?;
                self.private_reply(None);
                self.private = None;
                return self.publish_queue();
            }
            Fact::ReviewRequired {
                target,
                group: true,
            } if target == w.target && !w.approved => {
                let owner = wait.owner;
                if let Some(id) = wait
                    .request
                    .filter(|_| self.subscriptions.owns_live(owner.0, owner.1))
                {
                    let review =
                        self.scheduler
                            .review_withdrawal(owner, w.submission, self.backend)?;
                    self.private = None;
                    self.direct(
                        owner.0,
                        Arc::new(ServerMessage::WithdrawalRequired { id, review }),
                    );
                } else {
                    self.private_reply(Some("Steering review expired".into()));
                }
            }
            Fact::Refused(reason) => {
                let message = super::batches::message(&reason);
                if !self.private_reply(Some(message.clone())) {
                    self.broadcast(Update::Notice(message))?;
                }
            }
            _ => {
                self.private_reply(Some("Steering queue changed. Confirm again.".into()));
            }
        }
        self.private = None;
        self.scheduler.release_group();
        self.phase(prior)
    }
}
