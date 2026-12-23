use super::*;
use e_runtime::shared_session::{SubmissionProgress, SwitchNotice};
use scheduler::{Cancellation, Conditions, Decision, Recovery};

impl Actor {
    pub(super) async fn submit_ordinary(
        &mut self,
        id: u64,
        owner: Option<(u64, u64)>,
        text: String,
        route: Route,
        delivery: PromptDelivery,
    ) -> anyhow::Result<Option<ServerMessage>> {
        use e_runtime::shared_session::RecoveryState;
        // Live settlement barriers hold dispatch, not admission to the waiting queue.
        ensure!(
            self.recovery_state() != RecoveryState::CleanupUnconfirmed,
            "Cannot verify that the previous native work stopped"
        );
        let entry = self.prepare_submission(text, route, delivery, None)?;
        if owner.is_some_and(|(client, _)| self.subscriptions.scope(client).is_some()) {
            self.remember_prompt(&entry.text, entry.text.len()).await?;
        }
        if self.bindings.awaiting_send() {
            ensure!(
                !self.scheduler.has_unsent_record(),
                "Cancel queued commands tied to the previous binding before continuing"
            );
            let binding = match &self.lease {
                Some(lease) => lease
                    .unsettled(None)
                    .await?
                    .first()
                    .map(|d| d.binding.clone()),
                None => None,
            };
            if binding.is_some()
                || self.dsh_recovery == recovery::DshRecovery::ForceEnded
                || self
                    .scheduler
                    .head()
                    .is_some_and(|item| item.phase == SubmissionPhase::Uncertain)
            {
                self.scheduler.set_recovery(Recovery { id, entry, binding });
                return Ok(Some(ServerMessage::RecoveryRequired { id }));
            }
        }
        self.enqueue_ordinary(entry, owner)?;
        Ok(None)
    }

    pub(super) async fn confirm_recovery(
        &mut self,
        request: u64,
        proceed: bool,
        owner: (u64, u64),
    ) -> anyhow::Result<()> {
        let pending = self
            .scheduler
            .take_recovery()
            .filter(|pending| pending.id == request && self.bindings.awaiting_send())
            .context("This recovery request is no longer active")?;
        if !proceed {
            return Ok(());
        }
        self.require_no_local_shell()?;
        ensure!(
            !self.native_children_unverified,
            "Cannot verify that native collaboration stopped"
        );
        ensure!(
            !self.bindings.cleanup_unconfirmed(),
            "Cannot verify that the previous native work stopped"
        );
        if let Some(binding) = pending.binding {
            let lease = self.lease.as_ref().context("Missing recovery lease")?;
            if self.dsh_recovery == recovery::DshRecovery::CleanupVerified {
                lease.retire_stopped_dsh(binding).await?;
            } else {
                lease.retire_failed_binding(binding, true).await?;
            }
        }
        self.enqueue_ordinary(pending.entry, Some(owner))?;
        self.broadcast(Update::Notice("Continuing with a fresh native session. Previous work was not retried; its outcome remains unknown.".into()))
    }

    pub(super) fn prepare_submission(
        &self,
        text: String,
        route: Route,
        mut delivery: PromptDelivery,
        record: Option<e_runtime::shared_session::SubmittedRecord>,
    ) -> anyhow::Result<Submission> {
        if record.is_some() {
            records::validate(&text, &self.live)?;
        } else {
            validate_prompt(&text)?;
        }
        self.require_no_local_shell()?;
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
            "Waiting for DSH ACP cancellation and process-tree teardown"
        );
        if self.live.compacting()
            || self.operations.control().is_some()
            || self.operations.mcp().is_some()
        {
            delivery = PromptDelivery::AfterTurn;
        }
        Ok(Submission {
            id: self.scheduler.next_id(self.bindings.awaiting_send())?,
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
        ensure!(
            self.recovery_state() == e_runtime::shared_session::RecoveryState::Ready,
            "resolve recovery before uploading attachments"
        );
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
        let undo = self.scheduler.insert(entry, false)?;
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
        self.bindings.confirm_send();
        self.scheduler
            .remember_trust_owner(id, cursor.then_some(owner));
        Ok(())
    }

    fn enqueue_ordinary(
        &mut self,
        entry: Submission,
        owner: Option<(u64, u64)>,
    ) -> anyhow::Result<()> {
        let id = entry.id;
        let frontend = owner.and_then(|_| self.subscriptions.frontend());
        let owner = owner.filter(|_| entry.route.backend == BackendId::Cursor);
        self.enqueue_submission(entry)?;
        self.dsh_recovery = recovery::DshRecovery::Normal;
        self.scheduler.remember_frontend(id, frontend);
        self.scheduler.remember_trust_owner(id, owner);
        Ok(())
    }

    pub(super) fn enqueue_submission(&mut self, entry: Submission) -> anyhow::Result<()> {
        #[cfg(feature = "acceptance")]
        crate::acceptance::send(&entry.route)?;
        let undo = self
            .scheduler
            .insert(entry, self.bindings.awaiting_send())?;
        self.publish_change(undo)?;
        self.bindings.confirm_send();
        Ok(())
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
        phase: SubmissionPhase,
        progress: SubmissionProgress,
    ) -> anyhow::Result<()> {
        if self.scheduler.begin(phase, progress) {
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
        if self.tasks.owns_delivery(operation)
            && matches!(&event, AgentEvent::Timeline(TimelineEvent::Append(record))
                if matches!(record.fact, e_runtime::agent::TimelineFact::UserMessage { .. }))
        {
            return Ok(());
        }
        let owned = match self.backend {
            BackendId::Pi => owned_echo,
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

    pub(super) fn phase(&mut self, phase: SubmissionPhase) -> anyhow::Result<()> {
        if self.scheduler.phase(phase) {
            self.publish_queue()?;
        }
        Ok(())
    }

    pub(super) fn cancel_unadmitted_dsh(&mut self) -> anyhow::Result<()> {
        let id = self
            .scheduler
            .head()
            .context("Missing cancelled DSH submission")?
            .id;
        self.scheduler.remove(id);
        self.publish_queue()
    }

    pub(super) fn fail_submission(&mut self, error: &str, uncertain: bool) {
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
        let current = self.scheduler.ordinary(id).filter(|entry| entry.editable());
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
            Cancellation::Withdraw(target) => {
                self.operation = self
                    .operation
                    .checked_add(1)
                    .context("Native operation IDs exhausted")?;
                let operation = OperationId(self.operation);
                ensure!(
                    !self.bindings.cleanup_unconfirmed(),
                    "Native process cleanup could not be verified"
                );
                self.bindings
                    .worker()
                    .context("No active worker")?
                    .command_sender()
                    .try_send(CommandEnvelope {
                        operation,
                        command: RuntimeCommand::CancelSteer { target },
                    })
                    .map_err(|_| anyhow::anyhow!("Native request queue is unavailable"))?;
                self.scheduler.begin_withdrawal(operation);
                return self.phase(SubmissionPhase::CancellingSteer);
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
        self.scheduler.consume()?;
        self.finish_start(None);
        self.publish_queue()
    }

    fn route_matches(&self, route: &Route) -> bool {
        route.backend == self.backend
            && match &route.model {
                Some(expected) => self.live_model.as_ref().is_some_and(|current| {
                    confirms(current, expected)
                        && !(self.using_explicit_dsh_effort && expected.reasoning_effort.is_none())
                }),
                None => self.using_backend_default,
            }
    }

    pub(super) async fn dispatch_queued(&mut self) -> anyhow::Result<()> {
        if self.bindings.awaiting_send() {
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
                && self
                    .scheduler
                    .head()
                    .is_some_and(|entry| entry.phase == SubmissionPhase::Dispatched);
            if self.bindings.worker().is_none() {
                self.bindings.require_send();
            }
            self.fail_submission(&format!("Submission was not retried: {error}"), uncertain);
        }
        Ok(())
    }

    pub(super) fn stale_preparation(&self) -> bool {
        self.preparing_prompts != self.prompts.key(self.scheduler.head_frontend())
    }

    pub(super) fn needs_refresh(&self) -> bool {
        self.binding().is_some()
            && self.scheduler.head().is_some_and(|s| {
                s.record.is_none()
                    && !matches!(
                        s.phase,
                        SubmissionPhase::Failed
                            | SubmissionPhase::Uncertain
                            | SubmissionPhase::Dispatched
                            | SubmissionPhase::Steering
                            | SubmissionPhase::CancellingSteer
                    )
            })
            && (self.compacted_binding == self.binding()
                || self.applied_prompts != self.prompts.key(self.scheduler.head_frontend()))
    }

    async fn advance_submission(&mut self, idle: bool) -> anyhow::Result<()> {
        let head = self
            .scheduler
            .head()
            .context("Missing scheduled submission")?;
        let refresh = self.needs_refresh();
        if refresh
            && (!idle
                || self.tasks.has_callback_work()
                || self.tasks.delivering()
                || !self.tasks.decisions.is_empty())
        {
            if head.phase == SubmissionPhase::Queued {
                self.phase(SubmissionPhase::Waiting)?;
            }
            return Ok(());
        }
        let decision = self.scheduler.next(Conditions {
            bound: self.binding().map(|_| self.backend),
            idle,
            running: self.status == AgentStatus::Running,
            dispatch: self.facts().check(Operation::Dispatch).is_ok(),
            route_matches: self.route_matches(&head.route),
            can_interrupt: self.backend != BackendId::Dsh
                && !self.antigravity_work_unconfirmed()
                && self.log.as_ref().is_some_and(LiveTranscript::admitted),
            can_steer: !refresh
                && (self.scheduler.foreground.is_some() || self.evidence.steering().is_ok())
                && self.log.as_ref().is_some_and(LiveTranscript::can_steer),
            collaboration_unconfirmed: self.native_children_unverified,
            child_decision: !self.tasks.decisions.is_empty(),
        })?;
        match decision {
            Decision::Hold => return Ok(()),
            Decision::Wait => {
                if head.phase == SubmissionPhase::Queued {
                    self.phase(SubmissionPhase::Waiting)?;
                }
                return Ok(());
            }
            Decision::Record => return self.start_record(&head.clone()).await,
            Decision::Steer => return self.send_submission(&head.clone(), true).await,
            _ => (),
        }
        let head = head.clone();
        let decision = if refresh { Decision::Switch } else { decision };
        ensure!(
            worktrees::available(&self.cwd, self.checkout.as_ref()).await?,
            "Saved workspace is unavailable or changed"
        );
        if !matches!(decision, Decision::Activate | Decision::Interrupt) && !self.verified_idle() {
            if head.phase == SubmissionPhase::Queued {
                self.phase(SubmissionPhase::Waiting)?;
            }
            return Ok(());
        }
        let decision = if !refresh && self.needs_refresh() {
            if !self.verified_idle()
                || self.tasks.has_callback_work()
                || self.tasks.delivering()
                || !self.tasks.decisions.is_empty()
            {
                return self.phase(SubmissionPhase::Waiting);
            }
            Decision::Switch
        } else {
            decision
        };
        match decision {
            Decision::Interrupt => {
                self.begin_submission(
                    SubmissionPhase::Interrupting,
                    SubmissionProgress::Switching,
                )?;
                let operation = self.dispatch(AgentRequest::Interrupt).await?;
                self.scheduler.interrupted(head.id, operation, self.backend);
                Ok(())
            }
            Decision::Activate => {
                self.begin_submission(SubmissionPhase::Preparing, SubmissionProgress::Starting)?;
                self.activate(head.route, false).await
            }
            Decision::Switch => {
                self.begin_submission(SubmissionPhase::Preparing, SubmissionProgress::Switching)?;
                self.begin_switch(head.route, head.id, false).await
            }
            Decision::Send => self.send_submission(&head, false).await,
            Decision::Configure if self.dsh_default_reset(&head.route) => {
                self.begin_submission(SubmissionPhase::Preparing, SubmissionProgress::Switching)?;
                self.begin_switch(head.route, head.id, true).await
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

    async fn send_submission(&mut self, head: &Submission, steer: bool) -> anyhow::Result<()> {
        let prompt = PromptInput::text(head.text.clone());
        let request = if steer {
            AgentRequest::Steer { prompt }
        } else {
            AgentRequest::Input { prompt }
        };
        let operation = self.dispatch_submission(head.id, request).await?;
        if steer {
            self.scheduler.steering(operation);
            return self.phase(
                if self.scheduler.foreground.is_some() || self.evidence.clear_only {
                    SubmissionPhase::Steering
                } else {
                    SubmissionPhase::Dispatched
                },
            );
        }
        self.scheduler.sent(operation, head.id, head.text.clone());
        self.first_title(&head.text);
        self.begin_submission(SubmissionPhase::Dispatched, SubmissionProgress::Sending)?;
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
        self.begin_submission(SubmissionPhase::Configuring, SubmissionProgress::Sending)?;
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
                fence: None,
                deadline: Some(
                    e_agent_kernel::timing::route_confirmation_budget(
                        self.backend,
                        Instant::now().into_std(),
                    )
                    .deadline()
                    .into(),
                ),
            }))?;
        if self.backend == BackendId::Pi {
            match self
                .dispatch(AgentRequest::CapturePromptState {
                    record_id: operation.0,
                })
                .await
            {
                Ok(fence) => {
                    self.operations
                        .route_mut()
                        .expect("owned model control")
                        .fence = Some(fence)
                }
                Err(error) => self.fail_route_control(&error.to_string(), true),
            }
        }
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

    pub(super) async fn confirm_live_model(
        &mut self,
        operation: Option<OperationId>,
        event: &AgentEvent,
    ) -> anyhow::Result<()> {
        let Some(control) = self.operations.route() else {
            return Ok(());
        };
        let confirmed = match event {
            AgentEvent::Interaction(InteractionEvent::PromptStateCaptured {
                record_id,
                session_id,
                result,
            }) if self.backend == BackendId::Pi
                && *record_id == control.operation.0
                && self.matches_session(session_id) =>
            {
                result.as_ref().ok()
            }
            AgentEvent::Catalog(CatalogEvent::Models { current, .. })
                if self.backend != BackendId::Pi && operation == Some(control.operation) =>
            {
                current.as_ref()
            }
            _ => return Ok(()),
        };
        self.confirm_route(control.operation, confirmed).await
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
            && self.operations.route().is_some_and(|control| {
                Some(control.operation) == operation || control.fence == operation
            })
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
