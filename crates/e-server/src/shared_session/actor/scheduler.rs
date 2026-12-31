use super::*;
use e_runtime::operation::{Attempt, Condition, HoldReason, Refusal};
use e_runtime::{
    session_diagnostics::{Owner, Phase as Diagnostic, Scope, Span},
    shared_session::{SubmissionDisplay, SwitchNotice, WithdrawalReview},
};

const MAX_QUEUED_PROMPTS: usize = 4;

type Readiness = std::collections::HashMap<Condition, (u64, bool)>;

#[derive(Default)]
struct SteeringPolicy {
    deferred: bool,
    retry: Option<(Condition, u64)>,
    observed: Readiness,
}

impl SteeringPolicy {
    fn allows(&self, readiness: &Readiness) -> bool {
        !self.deferred
            || self.retry.is_some_and(|(condition, revision)| {
                readiness
                    .get(&condition)
                    .is_some_and(|(new, ready)| *ready && *new > revision)
            })
    }

    fn start(&mut self, readiness: &Readiness) {
        self.observed.clone_from(readiness);
        self.deferred = false;
        self.retry = None;
    }

    fn defer(&mut self, reason: Option<&Refusal>) {
        self.deferred = true;
        self.retry = match reason {
            Some(Refusal::Unavailable {
                reason: HoldReason::NotReady(condition),
                observed_revision,
            }) => {
                let initial = self.observed.get(condition).map_or(0, |(rev, _)| *rev);
                Some((*condition, initial.max(*observed_revision)))
            }
            _ => None,
        };
    }
}

#[derive(Default)]
pub(super) struct Scheduler {
    queue: Vec<Submission>,
    pub interrupt_after_steer: bool,
    // Retain correlation for late native evidence, never offer this input again.
    pub discarded: Option<u64>,
    withdrawal: Option<Withdrawal>,
    clearing: Option<(OperationId, Vec<u64>)>,
    last_id: u64,
    await_user: Option<AwaitUser>,
    flight: Option<Flight>,
    echo: Option<(OperationId, u64, String)>,
    deferred: Option<u64>,
    pub foreground: Option<Attempt>,
    readiness: Readiness,
    user_policy: SteeringPolicy,
    callback_policy: SteeringPolicy,
    pub callback_steer: Option<Attempt>,
    interrupt: Option<Interrupt>,
    timings: Vec<SubmissionTiming>,
    admission: Option<Span>,
    trust_owners: Vec<(u64, (u64, u64))>,
    controller_sends: Vec<u64>,
    frontends: Vec<(u64, e_runtime::prompt::Frontend)>,
    local_memory_origins: Vec<(u64, super::memory::Origin)>,
    declined_trust: Option<u64>,
}

struct AwaitUser {
    after: u64,
    selected: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Delivery {
    Input,
    Steer,
}

impl Delivery {
    pub(super) fn request(self, prompt: PromptInput) -> AgentRequest {
        match self {
            Self::Input => AgentRequest::Input { prompt },
            Self::Steer => AgentRequest::Steer { prompt },
        }
    }
}

impl Actor {
    pub(super) async fn dispatch_delivery(
        &mut self,
        mode: Delivery,
        prompt: PromptInput,
        submission: Option<u64>,
    ) -> anyhow::Result<Option<OperationId>> {
        let request = mode.request(prompt);
        let sent = match submission {
            Some(id) => self.dispatch_submission(id, request).await.map(Some),
            None => self.dispatch_native(request, true, None).await,
        };
        match sent {
            // Native failures arrive as facts, never here. A lost link before handoff
            // does not spend the current run's Steering opportunity.
            Ok(operation) => Ok(operation),
            Err(error) if mode == Delivery::Steer && !error.is::<crate::storage::Error>() => {
                if submission.is_some() {
                    self.scheduler.defer_steer(None)?;
                    self.publish_queue()?;
                } else {
                    self.scheduler.defer_callback(None);
                }
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn callback_dispatch(&self) -> Option<Delivery> {
        let facts = self.facts();
        // An assignment's callbacks finish its current brief before any queued input.
        if self
            .assignment
            .as_ref()
            .is_some_and(|job| job.has_children())
        {
            return facts
                .check(Operation::DrainResult)
                .ok()
                .map(|_| Delivery::Input);
        }
        let idle = if self.needs_refresh() {
            Operation::DrainResult
        } else {
            Operation::OfferResult
        };
        if facts.check(idle).is_ok() {
            return Some(Delivery::Input);
        }
        (self.status == AgentStatus::Running
            && self.stop_attempt.is_none()
            && self.operations.cancellation().is_none()
            && self.scheduler.head().is_none()
            && facts
                .check(if self.tasks.entered_steer() {
                    Operation::SteerAfterCallback
                } else {
                    Operation::Dispatch
                })
                .is_ok()
            && self.can_steer()
            && self.scheduler.can_steer_callback())
        .then_some(Delivery::Steer)
    }
}

struct Withdrawal {
    owner: (u64, u64),
    target: Option<OperationId>,
    run: Option<Attempt>,
    expires: Instant,
    review: WithdrawalReview,
    ids: Vec<u64>,
}

struct SubmissionTiming {
    id: u64,
    owner: Owner,
    waiting: Option<Span>,
}

enum Flight {
    Prompt(OperationId),
    Steer(Attempt),
}

struct Interrupt {
    submission: u64,
    operation: OperationId,
    deadline: Option<Instant>,
}

pub(super) struct Conditions {
    pub bound: Option<BackendId>,
    pub idle: bool,
    pub running: bool,
    pub dispatch: bool,
    pub route_matches: bool,
    pub can_interrupt: bool,
    pub can_steer: bool,
    pub collaboration_unconfirmed: bool,
    pub child_decision: bool,
}

pub(super) enum Decision {
    Hold,
    Wait,
    Record,
    Interrupt,
    Steer,
    Activate,
    Switch,
    Send,
    Configure,
}

pub(super) enum Cancellation {
    Withdraw(OperationId),
    Head,
    Waiting,
}

pub(super) enum Undo {
    Insert {
        index: usize,
        replaced: Option<Box<Submission>>,
        previous: u64,
    },
    Edit {
        index: usize,
        previous: String,
    },
}

impl Scheduler {
    pub fn head(&self) -> Option<&Submission> {
        self.queue.first()
    }

    pub fn await_user(&mut self) {
        self.await_user = Some(AwaitUser {
            after: self.last_id,
            selected: None,
        });
    }

    pub fn await_handoff(&mut self) {
        if self.controller_send_at_head() {
            self.await_user = Some(AwaitUser {
                after: self.last_id,
                selected: self.head().map(|s| s.id),
            });
        }
    }

    pub fn awaiting_user(&self) -> bool {
        self.await_user.is_some()
    }

    pub fn waiting_for_send(&self) -> bool {
        self.await_user.as_ref().is_some_and(|gate| {
            gate.selected.is_none() || gate.selected != self.head().map(|s| s.id)
        })
    }

    pub fn admitted_controller_input(&mut self) {
        if !self.waiting_for_send() && self.controller_send_at_head() {
            self.await_user = None;
        }
    }

    pub fn remember_controller_send(&mut self, id: u64) {
        if let Some(gate) = &mut self.await_user {
            if gate
                .selected
                .is_none_or(|s| !self.queue.iter().any(|entry| entry.id == s))
                && id > gate.after
            {
                gate.selected = Some(id);
            }
        }
        self.controller_sends
            .retain(|key| self.queue.iter().any(|entry| entry.id == *key));
        self.controller_sends.push(id);
    }

    pub fn controller_send_at_head(&self) -> bool {
        self.head()
            .is_some_and(|entry| self.controller_sends.contains(&entry.id))
    }

    pub fn remember_frontend(&mut self, id: u64, frontend: Option<e_runtime::prompt::Frontend>) {
        self.frontends
            .retain(|(key, _)| self.queue.iter().any(|s| s.id == *key));
        if let Some(kind) = frontend {
            self.frontends.push((id, kind));
        }
    }

    pub fn remember_memory_origin(&mut self, id: u64, origin: super::memory::Origin) {
        self.local_memory_origins
            .retain(|(key, _)| self.queue.iter().any(|s| s.id == *key));
        self.local_memory_origins.push((id, origin));
    }

    pub fn memory_origin(&self) -> Option<super::memory::Origin> {
        let head = self.head()?;
        self.local_memory_origins
            .iter()
            .find_map(|(id, origin)| (*id == head.id).then_some(*origin))
    }

    pub fn head_frontend(&self) -> Option<e_runtime::prompt::Frontend> {
        let id = self.head()?.id;
        self.frontends
            .iter()
            .find_map(|(key, kind)| (*key == id).then_some(*kind))
    }

    pub fn remember_trust_owner(&mut self, submission: u64, owner: Option<(u64, u64)>) {
        self.trust_owners
            .retain(|(id, _)| self.queue.iter().any(|entry| entry.id == *id));
        if let Some(owner) = owner {
            self.trust_owners.push((submission, owner));
        }
    }

    pub fn trust_owner(&self, submission: u64) -> Option<(u64, u64)> {
        self.trust_owners
            .iter()
            .find_map(|(id, owner)| (*id == submission).then_some(*owner))
    }

    pub fn pending_count(&self) -> usize {
        self.queue
            .iter()
            .filter(|entry| Some(entry.id) != self.discarded)
            .count()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn only_dispatched_prompt(&self) -> bool {
        self.prompt().is_some()
            && matches!(self.queue.as_slice(), [entry] if entry.phase == SubmissionPhase::Dispatched && entry.record.is_none())
    }

    pub fn project(&self, mut agent: Option<BackendId>) -> Vec<Submission> {
        self.queue
            .iter()
            .filter(|entry| Some(entry.id) != self.discarded)
            .cloned()
            .map(|mut entry| {
                entry.agent_transition = agent.is_some_and(|agent| agent != entry.route.backend);
                agent = Some(entry.route.backend);
                entry
            })
            .collect()
    }

    pub fn ordinary(&self, id: u64) -> Option<&Submission> {
        self.queue
            .iter()
            .find(|entry| entry.id == id && entry.record.is_none())
    }

    pub fn has_unsent_record(&self) -> bool {
        self.queue
            .iter()
            .any(|entry| entry.record.is_some() && entry.display.is_none())
    }

    pub fn discard_unsent_records(&mut self) -> bool {
        let mut discarded = false;
        while let Some(id) = self
            .queue
            .iter()
            .find(|entry| entry.record.is_some() && entry.display.is_none())
            .map(|entry| entry.id)
        {
            self.remove(id);
            discarded = true;
        }
        discarded
    }

    pub fn hold_declined_trust(&mut self, submission: u64) {
        self.declined_trust = Some(submission);
    }

    fn replacing(&self, restart: bool) -> bool {
        self.head().is_some_and(|head| {
            (restart || self.declined_trust == Some(head.id))
                && matches!(
                    head.phase,
                    SubmissionPhase::Failed | SubmissionPhase::Uncertain
                )
        })
    }

    pub fn last_queued_id(&self) -> u64 {
        self.last_id
    }

    pub fn next_id(&self, restart: bool) -> anyhow::Result<u64> {
        ensure!(
            self.queue.len() - usize::from(self.replacing(restart)) < MAX_QUEUED_PROMPTS,
            "The submission queue is full"
        );
        self.last_id
            .checked_add(1)
            .context("Submission IDs exhausted")
    }

    pub fn insert(&mut self, entry: Submission, restart: bool) -> anyhow::Result<Undo> {
        self.insert_ordered(entry, restart, false, true)
    }

    pub fn insert_ordered(
        &mut self,
        entry: Submission,
        restart: bool,
        answer: bool,
        direct: bool,
    ) -> anyhow::Result<Undo> {
        ensure!(entry.id == self.next_id(restart)?, "Stale submission");
        let replaced = self
            .replacing(restart)
            .then(|| Box::new(self.queue.remove(0)));
        let selected = self
            .await_user
            .as_ref()
            .and_then(|g| g.selected)
            .filter(|id| self.queue.iter().any(|s| s.id == *id));
        let recovery = direct && self.awaiting_user() && selected.is_none();
        let index = self
            .queue
            .iter()
            .position(|item| {
                Some(item.id) != selected
                    && item.editable()
                    && (recovery
                        || answer
                        || (entry.delivery == PromptDelivery::Asap
                            && item.delivery == PromptDelivery::AfterTurn))
            })
            .unwrap_or(self.queue.len());
        let previous = std::mem::replace(&mut self.last_id, entry.id);
        self.queue.insert(index, entry);
        Ok(Undo::Insert {
            index,
            replaced,
            previous,
        })
    }

    pub fn commit(&mut self, undo: Undo) {
        if let Undo::Insert {
            index, replaced, ..
        } = undo
        {
            if let Some(entry) = replaced {
                self.timings.retain(|trace| trace.id != entry.id);
            }
            let owner = Owner::new(Scope::Submission);
            if owner.enabled() {
                self.timings.push(SubmissionTiming {
                    id: self.queue[index].id,
                    waiting: Some(owner.span(Diagnostic::QueueWait)),
                    owner,
                });
            }
        }
    }

    pub fn dispatch_timing(&mut self, id: u64) -> Option<Span> {
        let timing = self.timings.iter_mut().find(|trace| trace.id == id)?;
        if let Some(wait) = timing.waiting.take() {
            wait.finish(true);
        }
        Some(timing.owner.span(Diagnostic::Dispatch))
    }

    pub fn admitted(&mut self) {
        if let Some(span) = self.admission.take() {
            span.finish(true);
        }
    }

    fn expect_admission(&mut self) {
        self.admission = self
            .head()
            .and_then(|head| self.timings.iter().find(|trace| trace.id == head.id))
            .map(|trace| trace.owner.span(Diagnostic::Admission));
    }

    pub fn edit(
        &mut self,
        id: u64,
        expected: &str,
        text: String,
        validate: impl FnOnce(&Submission, &str) -> anyhow::Result<()>,
    ) -> anyhow::Result<Undo> {
        self.check_reserved(id)?;
        let (index, entry) = self
            .queue
            .iter_mut()
            .enumerate()
            .find(|(_, entry)| entry.id == id && entry.editable() && entry.text == expected)
            .context("Message changed or no longer waiting. Edit not applied.")?;
        validate(entry, &text)?;
        Ok(Undo::Edit {
            index,
            previous: std::mem::replace(&mut entry.text, text),
        })
    }

    pub fn rollback(&mut self, undo: Undo) {
        match undo {
            Undo::Insert {
                index,
                replaced,
                previous,
            } => {
                self.queue.remove(index);
                self.last_id = previous;
                if let Some(head) = replaced {
                    self.queue.insert(0, *head);
                }
            }
            Undo::Edit { index, previous } => self.queue[index].text = previous,
        }
    }

    pub fn discard_waiting_tail(&mut self) -> bool {
        if self.queue.len() <= 1 {
            return false;
        }
        let head = self.queue[0].id;
        self.queue.truncate(1);
        self.timings.retain(|trace| trace.id == head);
        self.deferred = self.deferred.filter(|id| *id == head);
        true
    }

    fn check_reserved(&self, id: u64) -> anyhow::Result<()> {
        ensure!(
            !self
                .clearing
                .as_ref()
                .is_some_and(|(_, ids)| ids.contains(&id)),
            "Wait for pending withdrawal"
        );
        Ok(())
    }

    pub fn remove_waiting(&mut self, id: u64, expected: &str) -> anyhow::Result<()> {
        self.check_reserved(id)?;
        ensure!(
            self.queue
                .iter()
                .any(|entry| entry.id == id && entry.editable() && entry.text == expected),
            "Message changed or no longer waiting. Not removed."
        );
        self.remove(id);
        Ok(())
    }

    pub fn target(&self, id: u64, delivery: PromptDelivery) -> anyhow::Result<&Submission> {
        self.queue
            .iter()
            .find(|entry| {
                entry.id == id && entry.delivery == delivery && Some(id) != self.discarded
            })
            .context("Message is no longer in this queue")
    }

    fn asap_ids(&self) -> Vec<u64> {
        self.queue
            .iter()
            .filter(|entry| {
                entry.delivery == PromptDelivery::Asap && Some(entry.id) != self.discarded
            })
            .map(|entry| entry.id)
            .collect()
    }

    pub fn review_withdrawal(
        &mut self,
        owner: (u64, u64),
        submission: u64,
        agent: BackendId,
    ) -> anyhow::Result<WithdrawalReview> {
        let ids = self.asap_ids();
        let mut token = [0; 16];
        getrandom::fill(&mut token)
            .map_err(|_| anyhow::anyhow!("Cannot create withdrawal confirmation"))?;
        let review = WithdrawalReview {
            token,
            submission,
            count: ids.len(),
            agent,
        };
        self.withdrawal = Some(Withdrawal {
            owner,
            review,
            ids,
            target: self.steer(),
            run: self.foreground,
            expires: Instant::now() + Duration::from_secs(300),
        });
        Ok(review)
    }

    pub fn confirm_withdrawal(
        &mut self,
        owner: (u64, u64),
        submission: u64,
        token: [u8; 16],
    ) -> anyhow::Result<Vec<u64>> {
        let pending = self
            .withdrawal
            .take()
            .filter(|pending| {
                pending.owner == owner
                    && pending.run == self.foreground
                    && pending.target == self.steer()
                    && Instant::now() < pending.expires
                    && pending.review.token == token
                    && pending.review.submission == submission
                    && pending.ids == self.asap_ids()
            })
            .context("Steering queue changed. Confirm again.")?;
        Ok(pending.ids)
    }

    pub fn invalidate_review(&mut self) {
        self.withdrawal = None;
    }

    pub fn release_group(&mut self) {
        self.clearing = None;
    }

    pub fn begin_withdrawal(&mut self, attempt: OperationId) {
        self.invalidate_review();
        self.clearing = Some((attempt, Vec::new()));
    }

    pub fn clearing(&mut self, ids: Vec<u64>) {
        self.clearing.as_mut().expect("withdrawal dispatched").1 = ids;
    }

    pub fn withdrawal_attempt(&self) -> Option<OperationId> {
        self.clearing.as_ref().map(|(id, _)| *id)
    }

    pub fn cancellation(&self, id: u64) -> anyhow::Result<Cancellation> {
        self.check_reserved(id)?;
        if self.head().is_some_and(|head| head.id == id)
            && self.discarded != Some(id)
            && self.clearing.is_none()
        {
            if let Some(target) = self.steer() {
                return Ok(Cancellation::Withdraw(target));
            }
        }
        ensure!(
            Some(id) != self.discarded
                && self.queue.iter().any(|entry| entry.id == id
                    && !matches!(
                        entry.phase,
                        SubmissionPhase::Configuring
                            | SubmissionPhase::Dispatched
                            | SubmissionPhase::Uncertain
                            | SubmissionPhase::CancellingSteer
                    )),
            "No matching cancellable submission"
        );
        let head = self.head().expect("cancellable entry");
        Ok(if head.id != id || head.editable() {
            Cancellation::Waiting
        } else if head.phase == SubmissionPhase::Steering {
            Cancellation::Withdraw(self.steer().context("Missing steering operation")?)
        } else {
            Cancellation::Head
        })
    }

    pub fn remove(&mut self, id: u64) {
        if self.discarded == Some(id) {
            self.discarded = None;
        }
        self.queue.retain(|entry| entry.id != id);
        if let Some(gate) = &mut self.await_user {
            if gate.selected == Some(id) {
                gate.selected = self.controller_sends.iter().copied().find(|next| {
                    *next > gate.after && self.queue.iter().any(|s| s.id == *next && s.editable())
                });
                if let Some(index) = self.queue.iter().position(|e| Some(e.id) == gate.selected) {
                    self.queue[..=index].rotate_right(1);
                }
            }
        }
        self.timings.retain(|trace| trace.id != id);
        if self.deferred == Some(id) {
            self.deferred = None;
        }
    }

    pub fn consume(&mut self) -> anyhow::Result<()> {
        ensure!(
            self.head()
                .is_some_and(|entry| entry.phase == SubmissionPhase::Dispatched),
            "Unowned submission consumption"
        );
        self.remove(self.queue[0].id);
        Ok(())
    }

    pub fn phase(&mut self, phase: SubmissionPhase) -> bool {
        let Some(head) = self.queue.first_mut() else {
            return false;
        };
        std::mem::replace(&mut head.phase, phase) != phase
    }

    pub fn begin(&mut self, phase: SubmissionPhase, progress: SubmissionProgress) -> bool {
        let head = self.queue.first_mut().expect("scheduled submission");
        if head.display.is_some() {
            return self.phase(phase);
        }
        head.display = Some(SubmissionDisplay {
            progress,
            notice: None,
            failure: None,
        });
        head.phase = phase;
        true
    }

    pub fn ready(&mut self, notice: Option<SwitchNotice>) -> Option<SwitchNotice> {
        let Some(display) = self
            .queue
            .first_mut()
            .and_then(|head| head.display.as_mut())
        else {
            return notice;
        };
        display.progress = SubmissionProgress::Sending;
        display.notice = notice;
        None
    }

    pub fn fail(&mut self, error: &str, uncertain: bool) -> bool {
        let Some(head) = self.queue.first_mut() else {
            return false;
        };
        self.timings.retain(|trace| trace.id != head.id);
        self.admission = None;
        let display = head.display.get_or_insert(SubmissionDisplay {
            progress: SubmissionProgress::Sending,
            notice: None,
            failure: None,
        });
        display.failure = Some(error.chars().take(512).collect());
        head.phase = if uncertain {
            SubmissionPhase::Uncertain
        } else {
            SubmissionPhase::Failed
        };
        true
    }

    pub fn prompt(&self) -> Option<OperationId> {
        match self.flight {
            Some(Flight::Prompt(id)) => Some(id),
            _ => None,
        }
    }

    pub fn steering_in_flight(&self) -> bool {
        self.steer().is_some() || self.callback_steer.is_some()
    }

    pub fn steer(&self) -> Option<OperationId> {
        self.steer_attempt().map(|key| key.operation)
    }

    pub fn steer_attempt(&self) -> Option<Attempt> {
        match self.flight {
            Some(Flight::Steer(attempt)) => Some(attempt),
            _ => None,
        }
    }

    fn steering_key(&self, operation: OperationId) -> Attempt {
        Attempt {
            operation,
            ..self
                .foreground
                .expect("Steering requires a live target run")
        }
    }

    pub fn sent(&mut self, operation: OperationId, id: u64, text: String) {
        self.deferred = None;
        self.flight = Some(Flight::Prompt(operation));
        self.echo = Some((operation, id, text));
        self.expect_admission();
    }

    pub fn set_foreground(&mut self, owner: Option<Attempt>) {
        self.invalidate_review();
        self.foreground = owner;
        self.readiness.clear();
        self.deferred = None;
        self.user_policy = Default::default();
        self.callback_policy = Default::default();
    }

    pub fn can_steer_callback(&self) -> bool {
        self.readiness
            .get(&Condition::Steering)
            .is_some_and(|(_, ready)| *ready)
            && self.flight.is_none()
            && self.interrupt.is_none()
            && self.callback_steer.is_none()
            && self.callback_policy.allows(&self.readiness)
    }

    pub fn steering_callback(&mut self, operation: OperationId) {
        self.callback_policy.start(&self.readiness);
        self.callback_steer = Some(self.steering_key(operation));
    }

    pub fn defer_callback(&mut self, reason: Option<&Refusal>) {
        self.callback_steer = None;
        self.callback_policy.defer(reason);
    }

    pub fn readiness(&mut self, key: Attempt, condition: Condition, revision: u64, ready: bool) {
        if self.foreground == Some(key)
            && self
                .readiness
                .get(&condition)
                .is_none_or(|(old, _)| *old < revision)
        {
            self.readiness.insert(condition, (revision, ready));
        }
    }

    pub fn refused(&mut self, reason: &Refusal) -> anyhow::Result<()> {
        self.defer_steer(None)?;
        self.user_policy.defer(Some(reason));
        Ok(())
    }

    pub fn steering(&mut self, operation: OperationId) {
        self.user_policy.start(&self.readiness);
        self.flight = Some(Flight::Steer(self.steering_key(operation)));
        self.expect_admission();
    }

    pub fn finish_flight(&mut self) -> bool {
        self.invalidate_review();
        self.clearing = None;
        self.admission = None;
        self.flight.take().is_some()
    }

    pub fn echo_operation(&self) -> Option<OperationId> {
        self.echo.as_ref().map(|(op, _, _)| *op)
    }

    pub fn clear_echo(&mut self) {
        self.echo = None;
    }

    pub fn take_echo(&mut self, event: &AgentEvent) -> Option<u64> {
        let (_, submission, expected) = self.echo.as_ref()?;
        let AgentEvent::Timeline(TimelineEvent::Append(record)) = event else {
            return None;
        };
        let e_runtime::agent::TimelineFact::UserMessage {
            text,
            source_kind,
            source,
            ..
        } = &record.fact
        else {
            return None;
        };
        match source_kind.as_deref()? {
            "user" if text == expected => self.echo.take().map(|(_, id, _)| id),
            // A skill's instructions and the following user message share one Record.
            "skill-invocation"
                if self
                    .head()
                    .is_some_and(|head| head.id == *submission && head.record.is_some())
                    && PromptInput::text(expected)
                        .skill_name()?
                        .eq_ignore_ascii_case(source.summary.as_deref()?) =>
            {
                Some(*submission)
            }
            _ => None,
        }
    }

    pub fn defer_steer(&mut self, withdrawn: Option<OperationId>) -> anyhow::Result<()> {
        self.invalidate_review();
        let reviewed = self
            .clearing
            .take()
            .filter(|(attempt, _)| Some(*attempt) == withdrawn);
        let head = self
            .queue
            .first_mut()
            .context("Missing deferred submission")?;
        self.flight = None;
        self.admission = None;
        if self.interrupt_after_steer || Some(head.id) == self.discarded || withdrawn.is_some() {
            let id = head.id;
            self.remove(id);
            if let Some((_, ids)) = reviewed {
                for id in ids {
                    self.remove(id);
                }
            }
        } else {
            self.user_policy.defer(None);
            self.deferred = Some(head.id);
            head.phase = SubmissionPhase::Waiting;
            if let Some(timing) = self.timings.iter_mut().find(|timing| timing.id == head.id) {
                timing.waiting = Some(timing.owner.span(Diagnostic::QueueWait));
            }
        }
        Ok(())
    }

    pub fn interrupted(&mut self, submission: u64, operation: OperationId, backend: BackendId) {
        let budget =
            e_agent_kernel::timing::stop_observation_budget(backend, Instant::now().into_std());
        self.interrupt = Some(Interrupt {
            submission,
            operation,
            deadline: Some(budget.deadline().into()),
        });
    }

    pub fn interrupt_operation(&self) -> Option<OperationId> {
        self.interrupt.as_ref().map(|i| i.operation)
    }

    pub fn interrupt_deadline(&self) -> Option<Instant> {
        self.interrupt.as_ref().and_then(|i| i.deadline)
    }

    pub fn fail_interrupt(&mut self) -> bool {
        let Some(interrupt) = &mut self.interrupt else {
            return false;
        };
        interrupt.deadline.take().is_some()
            && self
                .queue
                .first()
                .is_some_and(|head| head.id == interrupt.submission)
    }

    pub fn settle_interrupt(&mut self) {
        self.interrupt = None;
    }

    pub fn next(&self, conditions: Conditions) -> anyhow::Result<Decision> {
        use Decision::*;
        let Some(head) = self.head() else {
            return Ok(Hold);
        };
        if matches!(
            head.phase,
            SubmissionPhase::Failed
                | SubmissionPhase::Uncertain
                | SubmissionPhase::Dispatched
                | SubmissionPhase::Steering
                | SubmissionPhase::CancellingSteer
        ) {
            return Ok(Hold);
        }
        if !conditions.dispatch || self.interrupt.is_some() {
            return Ok(Wait);
        }
        if head.record.is_some() {
            return Ok(if conditions.idle { Record } else { Wait });
        }
        let Some(source) = conditions.bound else {
            return Ok(Activate);
        };
        let switch = source != head.route.backend;
        if switch {
            ensure!(
                !conditions.collaboration_unconfirmed,
                "Cannot verify that native collaboration is settled"
            );
            if conditions.child_decision {
                return Ok(Wait);
            }
        }
        if conditions.idle {
            return Ok(if switch {
                Switch
            } else if conditions.route_matches {
                Send
            } else {
                Configure
            });
        }
        if head.delivery == PromptDelivery::Asap && conditions.running {
            if switch && conditions.can_interrupt {
                return Ok(Interrupt);
            }
            if head.display.is_none()
                && (self.deferred != Some(head.id) || self.user_policy.allows(&self.readiness))
                && conditions.can_steer
                && conditions.route_matches
            {
                return Ok(Steer);
            }
        }
        Ok(Wait)
    }
}
