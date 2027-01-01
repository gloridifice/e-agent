use super::*;
use e_runtime::shared_session::{RecoveryState, SubmissionProgress, SwitchNotice};
use scheduler::{Cancellation, Conditions, Decision, Delivery};

impl Actor {
    pub(super) async fn submit_ordinary(
        &mut self,
        owner: Option<(u64, u64)>,
        text: String,
        route: Route,
        delivery: PromptDelivery,
    ) -> anyhow::Result<()> {
        let entry = self.prepare_submission(text, route, delivery, None)?;
        if let Some((client, _)) = owner {
            if self.subscriptions.scope(client).is_some() {
                self.remember_prompt(&entry.text, entry.text.len()).await?;
            }
            self.prepare_controller_send().await?;
        } else {
            self.require_no_local_shell()?;
            ensure!(
                self.retired_history.is_none()
                    && matches!(
                        self.recovery_state(),
                        RecoveryState::Ready | RecoveryState::FreshSend
                    ),
                "Controller recovery required"
            );
            if self.bindings.awaiting_send() {
                ensure!(
                    self.dsh_recovery.automatic()
                        && !self.scheduler.has_unsent_record()
                        && !self.scheduler.uncertain()
                        && match &self.lease {
                            Some(lease) => lease.unsettled(None).await?.is_empty(),
                            None => true,
                        },
                    "Controller recovery required"
                );
            }
        }
        self.enqueue_ordinary(entry, owner, false)?;
        self.resolve_follow_up("superseded")
    }

    pub(super) async fn submit_independent(
        &mut self,
        text: String,
        route: Route,
        local_origin: bool,
    ) -> anyhow::Result<()> {
        self.submit_ordinary(None, text, route, PromptDelivery::AfterTurn)
            .await?;
        if local_origin {
            let id = self.scheduler.last_queued_id();
            self.scheduler
                .remember_memory_origin(id, memory::Origin::Independent);
        }
        Ok(())
    }

    pub(super) async fn submit_follow_up(
        &mut self,
        text: String,
        owner: (u64, u64),
    ) -> anyhow::Result<()> {
        let route = Route {
            backend: self.backend,
            model: self.live_model.clone(),
        };
        self.require_no_local_shell()?;
        let entry = self.prepare_submission(text, route, PromptDelivery::Asap, None)?;
        if self.subscriptions.scope(owner.0).is_some() {
            self.remember_prompt(&entry.text, entry.text.len()).await?;
        }
        self.enqueue_ordinary(entry, Some(owner), true)
    }

    async fn prepare_controller_send(&mut self) -> anyhow::Result<()> {
        self.reconcile_history()
            .await
            .context("Cannot save the previous native receipt; nothing was sent")?;
        let recovery = self.recovery_state();
        match recovery {
            RecoveryState::Ready => return Ok(()),
            // Live ACP background work blocks dispatch, not queue admission.
            RecoveryState::NeedsEnd
                if self.antigravity_work_unconfirmed()
                    && self.bindings.worker().is_some()
                    && !matches!(self.status, AgentStatus::Idle | AgentStatus::Error) =>
            {
                return Ok(());
            }
            _ => {}
        }
        let queue_only = recovery == RecoveryState::NeedsEnd
            && !self.bindings.link_held()
            && self.holds_record_restoration();
        ensure!(
            self.scheduler.foreground().is_none()
                && self.stop_attempt.is_none()
                && (!self.operations.busy() || self.orphaned_route() || queue_only)
                && !self.bindings.starting()
                && !self.bindings.switching()
                && self.review.is_none()
                && self.question.is_none()
                && self.approval.is_none()
                && self.follow_up_question.is_none()
                && self.workspace_trust.is_none()
                && !self.history_access.reviewing()
                && self.tasks.decisions.is_empty()
                && !self.tasks.delivering()
                && self.btw.is_empty(),
            "Another operation or decision is still active"
        );
        if self.bindings.worker().is_some() {
            ensure!(
                self.scheduler.prompt().is_none()
                    && !self.steering_in_flight()
                    && matches!(self.status, AgentStatus::Idle | AgentStatus::Error),
                "The native worker is still running"
            );
            if queue_only {
                return Ok(());
            }
            self.retire("Previous native operation was not confirmed; it will not be retried")
                .await;
        }
        if let Some(lease) = &self.lease {
            if let Some(old) = lease.unsettled(None).await?.first() {
                lease.retire_for_new_input(old.binding.clone()).await?;
            }
        }
        if self.scheduler.discard_unsent_records() {
            self.publish_queue()?;
            self.broadcast(Update::Failure(
                "Commands tied to the retired binding were not sent".into(),
            ))?;
        }
        self.bindings.require_send();
        Ok(())
    }

    fn accept_controller_send(&mut self, id: u64) {
        self.scheduler.remember_controller_send(id);
        if self.bindings.awaiting_send() {
            self.bindings.fresh_after_retirement();
            self.native_children_unverified = false;
            self.dsh_recovery = Box::new(recovery::Normal);
        }
    }

    pub(super) async fn retire_recovery_binding(
        &self,
        binding: Option<crate::storage::BindingId>,
    ) -> anyhow::Result<()> {
        ensure!(
            self.bindings.awaiting_send() && self.retired_history.is_none(),
            "Recovery state changed"
        );
        self.require_no_local_shell()?;
        ensure!(
            !self.native_children_unverified,
            "Cannot verify that native collaboration stopped"
        );
        ensure!(
            !self.bindings.cleanup_unconfirmed(),
            "Cannot verify that the previous native work stopped"
        );
        if let Some(binding) = binding {
            let lease = self.lease.as_ref().context("Missing recovery lease")?;
            if self.dsh_recovery.can_retire_stopped() {
                lease.retire_stopped_dsh(binding).await?;
            } else {
                lease.retire_failed_binding(binding, true).await?;
            }
        }
        Ok(())
    }

    pub(super) fn prepare_submission(
        &self,
        text: String,
        route: Route,
        mut delivery: PromptDelivery,
        record: Option<e_runtime::shared_session::SubmittedRecord>,
    ) -> anyhow::Result<Submission> {
        if record.is_some() {
            self.require_no_local_shell()?;
            records::validate(&text, &self.live)?;
        } else {
            validate_prompt(&text)?;
            ensure!(
                !self.operations.shell(),
                "Wait for the controller's local shell to finish"
            );
        }
        ensure!(
            route.model.as_ref().is_none_or(|model| {
                [&model.provider, &model.model]
                    .into_iter()
                    .chain(model.reasoning_effort.iter())
                    .all(|part| {
                        !part.trim().is_empty()
                            && part.len() <= 256
                            && !part.chars().any(char::is_control)
                    })
            }),
            "Invalid model route"
        );
        ensure!(
            self.operations.cancellation().is_none(),
            "Waiting for ACP cancellation and process-tree teardown"
        );
        if self.live.compacting()
            || self.operations.control().is_some()
            || self.operations.mcp().is_some()
        {
            delivery = PromptDelivery::AfterTurn;
        }
        Ok(Submission {
            id: self
                .scheduler
                .next_id(self.bindings.awaiting_send() || self.scheduler.awaiting_user())?,
            route,
            delivery,
            text,
            record,
            phase: SubmissionPhase::Queued,
            agent_transition: false,
            display: None,
        })
    }

    pub(super) async fn submit_files(
        &mut self,
        files: crate::remote_resources::PendingSubmission,
        owner: (u64, u64),
        route: Route,
        delivery: PromptDelivery,
    ) -> anyhow::Result<()> {
        let entry = self.prepare_submission(files.message().to_owned(), route, delivery, None)?;
        let id = entry.id;
        let cursor = entry.route.backend == BackendId::Cursor;
        let scope = self
            .subscriptions
            .scope(owner.0)
            .context("not a remote subscription")?;
        scope.check(Some(self.id.as_str())).await?;
        ensure!(
            self.subscriptions.owns_live(owner.0, owner.1),
            "controller retired"
        );
        // The actor cannot process another command between this reservation and publication.
        self.prepare_controller_send().await?;
        let undo = self
            .scheduler
            .insert(entry, self.operations.record().is_none())?;
        let accepted = async {
            self.subscriptions
                .check_queue_frame(Update::Submissions(self.submission_projection()))?;
            files.accept().await
        }
        .await;
        if let Err(error) = accepted {
            self.scheduler.rollback(undo);
            return Err(error);
        }
        self.publish_change(undo)?;
        self.accept_controller_send(id);
        self.scheduler
            .remember_trust_owner(id, cursor.then_some(owner));
        self.resolve_follow_up("superseded")
    }

    fn enqueue_ordinary(
        &mut self,
        entry: Submission,
        owner: Option<(u64, u64)>,
        answer: bool,
    ) -> anyhow::Result<()> {
        let id = entry.id;
        let direct = owner.is_some() && !answer;
        let frontend = owner.and_then(|_| self.subscriptions.frontend());
        let local = owner.is_some_and(|(client, _)| !self.subscriptions.remote(client));
        let owner = owner.filter(|_| entry.route.backend == BackendId::Cursor);
        self.insert_submission(entry, answer, direct)?;
        if local {
            self.scheduler
                .remember_memory_origin(id, memory::Origin::Controller);
        }
        if direct {
            self.accept_controller_send(id);
        } else {
            self.bindings.confirm_send();
        }
        self.scheduler.remember_frontend(id, frontend);
        self.scheduler.remember_trust_owner(id, owner);
        Ok(())
    }

    pub(super) fn enqueue_submission(&mut self, entry: Submission) -> anyhow::Result<()> {
        self.insert_submission(entry, false, false)
    }

    fn insert_submission(
        &mut self,
        entry: Submission,
        answer: bool,
        direct: bool,
    ) -> anyhow::Result<()> {
        #[cfg(feature = "acceptance")]
        crate::acceptance::send(&self.cwd, &entry.route)?;
        let undo = self.scheduler.insert_ordered(
            entry,
            (direct || self.bindings.awaiting_send()) && self.operations.record().is_none(),
            answer,
            direct,
        )?;
        self.publish_change(undo)
    }

    fn publish_change(&mut self, undo: scheduler::Undo) -> anyhow::Result<()> {
        if let Err(error) = self.publish_queue() {
            self.scheduler.rollback(undo);
            return Err(error);
        }
        self.scheduler.commit(undo);
        Ok(())
    }

    pub(super) fn submission_projection(&self) -> Vec<Submission> {
        self.scheduler.project(self.binding().map(|_| self.backend))
    }

    pub(super) fn publish_queue(&mut self) -> anyhow::Result<()> {
        self.broadcast(Update::Submissions(self.submission_projection()))
    }

    pub(super) fn begin_submission(
        &mut self,
        change: scheduler::Change,
        progress: SubmissionProgress,
    ) -> anyhow::Result<()> {
        if self.scheduler.begin(change, progress) {
            self.publish_queue()?;
        }
        Ok(())
    }

    pub(super) async fn submission_ready(&mut self, notice: Option<String>) -> anyhow::Result<()> {
        let notice = if let Some(text) = notice {
            let sequence = if text == e_runtime::prompt::REFRESH_NOTICE {
                0
            } else {
                self.lease
                    .as_ref()
                    .context("Missing live lease")?
                    .watermark()
                    .await?
                    .sequence()
            };
            Some(SwitchNotice { sequence, text })
        } else {
            None
        };
        if let Some(notice) = self.scheduler.ready(notice) {
            self.broadcast(Update::Notice(notice.text))?;
        }
        self.publish_queue()
    }

    pub(super) fn broadcast_submission_event(
        &mut self,
        operation: Option<OperationId>,
        owned_echo: bool,
        event: AgentEvent,
    ) -> anyhow::Result<()> {
        if (self.tasks.owns_delivery(operation) || self.bot_wake(operation))
            && matches!(&event, AgentEvent::Timeline(TimelineEvent::Append(record))
                if matches!(record.fact, e_runtime::agent::TimelineFact::UserMessage { .. }))
        {
            return Ok(());
        }
        let owned = match self.backend {
            BackendId::Pi => {
                owned_echo || (operation.is_some() && operation == self.scheduler.echo_operation())
            }
            _ => operation.is_some() && self.scheduler.echo_operation() == operation,
        };
        if owned {
            if let Some(submission) = self.scheduler.take_echo(&event) {
                let AgentEvent::Timeline(TimelineEvent::Append(record)) = event else {
                    unreachable!()
                };
                return self.broadcast(Update::SubmissionEcho { submission, record });
            }
        }
        self.broadcast(Update::Agent(event))
    }

    pub(super) fn change_head(&mut self, change: scheduler::Change) -> anyhow::Result<()> {
        if self.scheduler.transition(change) {
            self.publish_queue()?;
        }
        Ok(())
    }

    pub(super) fn cancel_unadmitted(&mut self) -> anyhow::Result<()> {
        self.scheduler.finish_flight();
        self.scheduler.clear_echo();
        let id = self
            .scheduler
            .head()
            .context("Missing cancelled submission")?
            .id;
        self.scheduler.remove(id);
        self.publish_queue()
    }

    pub(super) fn fail_submission(&mut self, error: &str, uncertain: bool) {
        self.work.main_run |= self.scheduler.head().is_some();
        self.work.note(if uncertain {
            work::Outcome::Uncertain
        } else {
            work::Outcome::Failed
        });
        self.finish_start(Some(error));
        if let Some(id) = self
            .scheduler
            .discarded
            .filter(|id| self.scheduler.head().is_some_and(|head| head.id == *id))
        {
            self.scheduler.remove(id);
            let _ = self.publish_queue();
            let _ = self.broadcast(Update::Failure(error.to_owned()));
            return;
        }
        if !self.scheduler.fail(error, uncertain) {
            let _ = self.broadcast(Update::Failure(error.to_owned()));
            return;
        }
        if let Err(error) = self.publish_queue() {
            eprintln!("Cannot publish submission state: {error}");
        }
    }

    pub(super) async fn edit_submission(
        &mut self,
        client: u64,
        id: u64,
        mut expected: String,
        mut text: String,
    ) -> anyhow::Result<()> {
        use crate::shared_session::remote::{expand_edit, retained_body_len};
        let current = self
            .scheduler
            .ordinary(id)
            .filter(|_| self.scheduler.editable(id));
        let body_len = if self.subscriptions.scope(client).is_some() {
            validate_prompt(&text)?;
            let current = current.context("missing queued prompt")?;
            let len = text.len();
            expand_edit(
                &current.text,
                &mut expected,
                &mut text,
                self.resources.get(),
            )?;
            Some(len)
        } else {
            current
                .filter(|entry| entry.text == expected)
                .and_then(|entry| retained_body_len(&entry.text, &text, self.resources.get()))
        };
        if let Some(len) = body_len {
            self.remember_prompt(&text, len).await?;
        }
        let binding = self.binding();
        let undo = self.scheduler.edit(id, &expected, text, |entry, text| {
            if let Some(record) = &entry.record {
                ensure!(Some(record.binding) == binding, "Record binding changed");
                records::validate(text, &self.live)?;
                ensure!(
                    record.restore_route || text.starts_with('/'),
                    "Expected a direct native command"
                );
            } else {
                validate_prompt(text)?;
            }
            Ok(())
        })?;
        self.publish_change(undo)
    }

    pub(super) async fn discard_main_input(&mut self) -> anyhow::Result<()> {
        self.scheduler.discard_waiting_tail();
        if self.workspace_trust.is_some() {
            self.fail_workspace_trust("Workspace trust cancelled; the message was not sent")
                .await;
        }
        let Some(id) = self.scheduler.head().map(|entry| entry.id) else {
            return Ok(());
        };
        if self.scheduler.steer().is_some()
            || self.scheduler.prompt().is_some()
            || self.operations.record().is_some()
        {
            self.scheduler.discarded = Some(id);
        } else {
            if let Some(control) = self.operations.route_mut() {
                control.submission = None;
            }
            self.scheduler.remove(id);
            if let Err(error) = self.bindings.cancel_preparation().await {
                self.broadcast(Update::Failure(error.to_string()))?;
            }
        }
        self.publish_queue()
    }

    pub(super) async fn cancel_submission(&mut self, id: u64) -> anyhow::Result<()> {
        if self
            .workspace_trust
            .as_ref()
            .is_some_and(|pending| pending.key.submission == id)
        {
            self.fail_workspace_trust("Cursor workspace trust cancelled; the message was not sent")
                .await;
            return Ok(());
        }
        let cleanup = match self.scheduler.cancellation(id)? {
            Cancellation::Withdraw(_) => {
                anyhow::bail!("Use the explicit steering withdrawal action")
            }
            Cancellation::Head => {
                ensure!(
                    self.backend != BackendId::Dsh || !self.bindings.starting(),
                    "Wait for DSH ACP startup before cancelling its prompt"
                );
                ensure!(
                    self.operations.record().is_none(),
                    "Wait for Record restoration before removing its submission"
                );
                ensure!(
                    self.operations.route().is_none(),
                    "Wait for native model confirmation before cancelling"
                );
                self.bindings.cancel_preparation().await
            }
            Cancellation::Waiting => Ok(()),
        };
        self.scheduler.remove(id);
        self.publish_queue()?;
        cleanup?;
        Ok(())
    }

    pub(super) fn fail_handoff(&mut self, error: &str, uncertain: bool) {
        if self.scheduler.fail_interrupt() {
            self.fail_submission(error, uncertain);
        }
    }

    pub(super) fn consumed_submission(&mut self) -> anyhow::Result<()> {
        self.observe_assignment_admission();
        self.scheduler.consume()?;
        self.finish_start(None);
        self.publish_queue()
    }

    pub(super) fn route_matches(&self, head: &Submission) -> bool {
        head.route.backend == self.backend
            && (!self.assignment_default(head)
                || (self.using_assignment_default && self.live_model == self.send_model))
            && match &head.route.model {
                Some(expected) => self.live_model.as_ref().is_some_and(|current| {
                    confirms(current, expected)
                        && !(self.using_explicit_acp_effort && expected.reasoning_effort.is_none())
                }),
                None => self.using_backend_default,
            }
    }

    pub(super) async fn dispatch_queued(&mut self) -> anyhow::Result<()> {
        if self.bindings.awaiting_send()
            || self.retired_history.is_some()
            || self.scheduler.waiting_for_send()
            || (self.scheduler.awaiting_user() && !self.tasks.decisions.is_empty())
            || self
                .assignment
                .as_ref()
                .is_some_and(|job| job.has_children())
        {
            return Ok(());
        }
        let idle = self.verified_idle();
        if idle {
            self.scheduler.settle_interrupt();
        }
        if self.scheduler.is_empty()
            || self.bindings.starting()
            || self.bindings.switching()
            || self.operations.route().is_some()
        {
            return Ok(());
        }
        if let Err(error) = self.advance_submission(idle).await {
            if self.workspace_trust.is_some() {
                self.fail_workspace_trust(&error.to_string()).await;
                return Ok(());
            }
            if self.operations.record().is_some() {
                return self.hold_record(format!("Record preparation could not be confirmed: {error}. Cancel to reconcile; the body will not be replayed."));
            }
            let uncertain = self.log.as_ref().is_some_and(|log| !log.switch_ready())
                && self.scheduler.dispatched();
            if self.bindings.worker().is_none() {
                self.bindings.require_send();
            }
            self.fail_submission(&format!("Submission was not retried: {error}"), uncertain);
        }
        Ok(())
    }

    pub(super) fn stale_preparation(&self) -> bool {
        self.memory.preparing != self.wants_memory()
            || self.preparing_prompts
                != self
                    .prompts
                    .key(self.scheduler.head_frontend(), self.bot_id())
    }

    pub(super) fn needs_refresh(&self) -> bool {
        let Some(head) = self.scheduler.head() else {
            return false;
        };
        self.binding().is_some()
            && head.route.backend == self.backend
            && head.record.is_none()
            && self.scheduler.schedulable()
            && (self.memory.applied != self.wants_memory()
                || (self.scheduler.foreground().is_some()
                    && self
                        .memory
                        .run
                        .as_ref()
                        .is_some_and(|run| Some(run.authorization) != self.memory_authorization()))
                || self.compacted_binding == self.binding()
                || (self.assignment_default(head) && !self.route_matches(head))
                || self.applied_prompts
                    != self
                        .prompts
                        .key(self.scheduler.head_frontend(), self.bot_id()))
    }

    async fn advance_submission(&mut self, idle: bool) -> anyhow::Result<()> {
        let head = self
            .scheduler
            .head()
            .context("Missing scheduled submission")?;
        let refresh = self.needs_refresh();
        if refresh
            && (!idle
                || (self.tasks.has_owned_jobs() && !self.scheduler.awaiting_user())
                || self.tasks.delivering()
                || !self.tasks.decisions.is_empty())
        {
            self.change_head(scheduler::Change::Wait)?;
            return Ok(());
        }
        let route_matches = self.route_matches(head);
        let dispatch = if !idle
            && route_matches
            && head.route.backend == self.backend
            && head.delivery == PromptDelivery::Asap
            && self.tasks.entered_steer()
        {
            Operation::SteerAfterCallback
        } else {
            Operation::Dispatch
        };
        let decision = self.scheduler.next(Conditions {
            bound: self.binding().map(|_| self.backend),
            idle,
            running: self.status == AgentStatus::Running,
            dispatch: self.facts().check(dispatch).is_ok(),
            route_matches,
            can_interrupt: !matches!(self.backend, BackendId::Dsh | BackendId::Omp)
                && !self.antigravity_work_unconfirmed()
                && self.log.as_ref().is_some_and(LiveTranscript::admitted),
            can_steer: !self.scheduler.awaiting_user() && self.can_steer(),
            collaboration_unconfirmed: self.native_children_unverified,
            child_decision: !self.tasks.decisions.is_empty(),
        })?;
        match decision {
            Decision::Hold => return Ok(()),
            Decision::Wait => {
                self.change_head(scheduler::Change::Wait)?;
                return Ok(());
            }
            Decision::Record => return self.start_record(&head.clone()).await,
            Decision::Steer => return self.send_submission(&head.clone(), Delivery::Steer).await,
            _ => (),
        }
        let head = head.clone();
        let decision = if refresh { Decision::Switch } else { decision };
        ensure!(
            worktrees::available(&self.cwd, self.checkout.as_ref()).await?,
            "Saved workspace is unavailable or changed"
        );
        if !matches!(decision, Decision::Activate | Decision::Interrupt) && !self.verified_idle() {
            self.change_head(scheduler::Change::Wait)?;
            return Ok(());
        }
        let decision = if !refresh && self.needs_refresh() {
            if !self.verified_idle()
                || (self.tasks.has_owned_jobs() && !self.scheduler.awaiting_user())
                || self.tasks.delivering()
                || !self.tasks.decisions.is_empty()
            {
                return self.change_head(scheduler::Change::Requeue);
            }
            Decision::Switch
        } else {
            decision
        };
        // Neither a live setter without effort nor a resumed Pi session resets prior effort.
        let fresh_default = self.assignment_default(&head);
        match decision {
            Decision::Interrupt => {
                self.begin_submission(scheduler::Change::Interrupt, SubmissionProgress::Switching)?;
                let operation = self.dispatch(AgentRequest::Interrupt).await?;
                self.scheduler.interrupted(head.id, operation, self.backend);
                Ok(())
            }
            Decision::Activate => {
                self.begin_submission(scheduler::Change::Prepare, SubmissionProgress::Starting)?;
                self.activate(head.route, fresh_default, false).await
            }
            Decision::Switch => {
                self.begin_submission(scheduler::Change::Prepare, SubmissionProgress::Switching)?;
                self.begin_switch(head.route, head.id, fresh_default, false)
                    .await
            }
            Decision::Send => self.send_submission(&head, Delivery::Input).await,
            Decision::Configure if self.acp_default_reset(&head.route) => {
                self.begin_submission(scheduler::Change::Prepare, SubmissionProgress::Switching)?;
                self.begin_switch(head.route, head.id, true, false).await
            }
            Decision::Configure => self.prepare_live_model(&head).await,
            _ => unreachable!(),
        }
    }

    pub(super) async fn dispatch_submission(
        &mut self,
        id: u64,
        request: AgentRequest,
    ) -> anyhow::Result<OperationId> {
        let span = self.scheduler.dispatch_timing(id);
        let result = self.dispatch(request).await;
        if let Some(span) = span {
            span.finish(result.is_ok());
        }
        result
    }

    async fn send_submission(
        &mut self,
        head: &Submission,
        delivery: Delivery,
    ) -> anyhow::Result<()> {
        self.check_assignment_dispatch(head).await?;
        let started = Instant::now();
        let Some(operation) = self
            .dispatch_delivery(
                delivery,
                PromptInput::text(head.text.clone()),
                Some(head.id),
            )
            .await?
        else {
            return Ok(());
        };
        if delivery == Delivery::Steer {
            self.scheduler.steering(operation);
            return self.change_head(scheduler::Change::Steer);
        }
        if self
            .log
            .as_mut()
            .is_some_and(LiveTranscript::reused_live_for_send)
        {
            self.log_continuation(
                self.backend,
                false,
                super::super::diagnostics::ContinuationReason::Live,
                started,
            );
        }
        self.scheduler.sent(operation, head.id, head.text.clone());
        self.first_title(&head.text);
        self.begin_submission(scheduler::Change::Dispatch, SubmissionProgress::Sending)?;
        Ok(())
    }

    async fn prepare_live_model(&mut self, head: &Submission) -> anyhow::Result<()> {
        let target = head
            .route
            .model
            .as_ref()
            .context("Cannot confirm a backend default on this active binding")?;
        let ModelSelection {
            provider,
            model,
            reasoning_effort,
        } = target.clone();
        self.begin_submission(scheduler::Change::Configure, SubmissionProgress::Sending)?;
        let operation = self
            .dispatch(AgentRequest::ModelSet {
                provider,
                model,
                reasoning_effort,
            })
            .await?;
        self.operations
            .start(Barrier::Route(operations::RouteControl {
                submission: Some(head.id),
                requested: target.clone(),
                operation,
                deadline: Some(
                    e_agent_kernel::timing::route_confirmation_budget(
                        self.backend,
                        Instant::now().into_std(),
                    )
                    .deadline()
                    .into(),
                ),
            }))?;
        Ok(())
    }

    pub(super) fn fail_route_control(&mut self, error: &str, uncertain: bool) {
        if let Some(mut control) = self.operations.take_route() {
            if let Some(submission) = control.submission {
                if self
                    .scheduler
                    .head()
                    .is_some_and(|entry| entry.id == submission)
                {
                    self.fail_submission(error, uncertain);
                    return;
                }
            } else if uncertain {
                // The prompt was discarded. Only the native model change remains held.
                control.deadline = None;
                let _ = self.operations.start(Barrier::Route(control));
            } else {
                let _ = self.broadcast(Update::Agent(AgentEvent::Session(
                    SessionEvent::ControlPending(false),
                )));
            }
            let _ = self.broadcast(Update::Failure(error.to_owned()));
        }
    }

    pub(super) async fn confirm_route(
        &mut self,
        operation: OperationId,
        confirmed: Option<&ModelSelection>,
    ) -> anyhow::Result<()> {
        let Some(control) = self.operations.route().filter(|c| c.operation == operation) else {
            return Ok(());
        };
        let discarded = control.submission.is_none();
        if let Some(model) = confirmed.filter(|model| confirms(model, &control.requested)) {
            let route = Route {
                backend: self.backend,
                model: Some(model.clone()),
            };
            self.lease
                .as_ref()
                .context("Missing live lease")?
                .save_shared_route(serde_json::to_string(&route)?)
                .await?;
            let control = self.operations.take_route().expect("owned route control");
            self.publish_confirmed_route(route, Some(&control.requested))?;
            if discarded {
                self.broadcast(Update::Agent(AgentEvent::Session(
                    SessionEvent::ControlPending(false),
                )))?;
            }
        } else {
            self.fail_route_control(
                "Native binding did not confirm the requested model and effort",
                confirmed.is_none(),
            );
        }
        Ok(())
    }

    pub(super) fn owns_route_control(&self, operation: Option<OperationId>) -> bool {
        operation.is_some()
            && self
                .operations
                .route()
                .is_some_and(|control| Some(control.operation) == operation)
    }
}

pub(super) fn confirms(current: &ModelSelection, requested: &ModelSelection) -> bool {
    requested.provider == current.provider
        && requested.model == current.model
        && requested
            .reasoning_effort
            .as_ref()
            .is_none_or(|effort| current.reasoning_effort.as_ref() == Some(effort))
}
