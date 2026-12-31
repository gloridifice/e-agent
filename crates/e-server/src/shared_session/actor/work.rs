//! A receiver identifies one busy interval, not the actor's latest status sample.
use super::*;
use e_runtime::shared_session::RecoveryState;

#[derive(Clone)]
pub(in crate::shared_session) enum Phase {
    Unavailable,
    Idle,
    Busy(watch::Receiver<Option<End>>),
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Outcome {
    #[default]
    Completed,
    Failed,
    UserInterrupted,
    Uncertain,
}

#[derive(Clone, Copy)]
pub(in crate::shared_session) struct End {
    pub(super) outcome: Outcome,
    pub(super) through: Option<u64>,
    pub(super) at: Instant,
}

#[derive(Default)]
pub(super) struct Work {
    sender: Option<watch::Sender<Option<End>>>,
    outcome: Outcome,
    pub(super) user_stop: bool,
    pub(super) main_run: bool,
}

impl Work {
    pub(super) fn note(&mut self, outcome: Outcome) {
        self.outcome = self.outcome.max(outcome);
    }

    pub(super) fn finish_run(&mut self, outcome: Option<RunOutcome>) {
        self.note(match outcome {
            Some(RunOutcome::Completed) => Outcome::Completed,
            Some(RunOutcome::Interrupted) if self.user_stop => Outcome::UserInterrupted,
            Some(RunOutcome::Interrupted | RunOutcome::Failed) => Outcome::Failed,
            None => Outcome::Uncertain,
        });
        self.user_stop = false;
    }
}

impl Actor {
    pub(super) async fn publish_work(
        &mut self,
        phase: &watch::Sender<Phase>,
        split: bool,
    ) -> Option<e_runtime::session_activity::Outcome> {
        use e_runtime::session_activity::Outcome as ResultKind;
        let head = self.scheduler.head().map(|s| s.phase);
        let blocked = matches!(
            head,
            Some(SubmissionPhase::Failed | SubmissionPhase::Uncertain)
        );
        let recovery = self.recovery_state();
        let unknown = matches!(
            recovery,
            RecoveryState::CleanupUnconfirmed | RecoveryState::NeedsEnd
        );
        let pending = split
            || self.tasks.in_progress()
            || (!self.scheduler.awaiting_user() && self.tasks.real_work())
            || self.assignment.is_some()
            || self.scheduler.foreground().is_some()
            || self.bindings.starting()
            || self.bindings.switching()
            || self.approval.is_some()
            || self.review.is_some()
            || self.question.is_some()
            || self.follow_up_question.is_some()
            || self.history_access.reviewing()
            || !self.tasks.decisions.is_empty()
            || self.workspace_trust.is_some()
            || self.operations.shell()
            || self.live.compacting()
            || (!unknown
                && !blocked
                && ((head.is_some() && !self.scheduler.waiting_for_send())
                    || self.operations.busy()
                    || (self.bindings.worker().is_some()
                        && !self.verified_idle()
                        && self.status != AgentStatus::Error)));
        if pending {
            if self.work.sender.is_none() {
                let (tx, rx) = watch::channel(None);
                self.work.sender = Some(tx);
                phase.send_replace(Phase::Busy(rx));
            }
            return None;
        }
        let mut work = std::mem::take(&mut self.work);
        let unavailable = unknown
            || self.native_children_unverified
            || self.live.settlement_unconfirmed()
            || recovery == RecoveryState::FreshSend
            || blocked
            || self.status == AgentStatus::Error;
        if unknown
            || self.native_children_unverified
            || self.live.settlement_unconfirmed()
            || head == Some(SubmissionPhase::Uncertain)
        {
            work.note(Outcome::Uncertain);
        } else if unavailable {
            work.note(Outcome::Failed);
        }
        // Close admission before reading the watermark. No next event can run in between.
        phase.send_if_modified(|current| {
            if matches!(
                (&*current, unavailable),
                (Phase::Idle, false) | (Phase::Unavailable, true)
            ) {
                return false;
            }
            *current = if unavailable {
                Phase::Unavailable
            } else {
                Phase::Idle
            };
            true
        });
        let result = match work.outcome {
            _ if !work.main_run || work.user_stop => None,
            Outcome::Completed => Some(ResultKind::Completed),
            Outcome::Failed => Some(ResultKind::Failed),
            Outcome::UserInterrupted | Outcome::Uncertain => None,
        };
        if let Some(tx) = work.sender.filter(|tx| tx.receiver_count() > 0) {
            let at = Instant::now();
            let through = match &self.lease {
                Some(lease) => lease.watermark().await.ok().map(Watermark::sequence),
                None => None,
            };
            let outcome = if through.is_some() {
                work.outcome
            } else {
                Outcome::Uncertain
            };
            tx.send_replace(Some(End {
                outcome,
                through,
                at,
            }));
        }
        result
    }
}
