use super::*;
use e_runtime::shared_session::{
    cancellable_submission, SubmissionDisplay, SubmissionProgress, SwitchNotice,
};

pub(super) struct RouteControl {
    submission: u64,
    operation: OperationId,
    fence: Option<OperationId>,
    pub(super) deadline: Instant,
}

pub(super) struct HandoffInterrupt {
    submission: u64,
    pub(super) operation: OperationId,
    pub(super) deadline: Option<Instant>,
}

pub(super) struct RecoveryRequest {
    id: u64,
    entry: Submission,
    binding: Option<crate::storage::BindingId>,
}

impl Actor {
    pub(super) async fn submit_ordinary(
        &mut self,
        id: u64,
        text: String,
        route: Route,
        delivery: PromptDelivery,
    ) -> anyhow::Result<Option<ServerMessage>> {
        let entry = self.prepare_submission(text, route, delivery, None)?;
        if self.restart == Restart::AwaitingSend {
            ensure!(
                self.worker.is_none(),
                "The previous worker is still attached"
            );
            ensure!(
                !self.native_children_unverified && !self.antigravity_cleanup_unconfirmed,
                "Cannot verify that the previous native work stopped"
            );
            ensure!(
                !self
                    .queue
                    .iter()
                    .any(|item| item.record.is_some() && item.display.is_none()),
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
                || self
                    .queue
                    .first()
                    .is_some_and(|item| item.phase == SubmissionPhase::Uncertain)
            {
                self.recovery_request = Some(RecoveryRequest { id, entry, binding });
                return Ok(Some(ServerMessage::RecoveryRequired { id }));
            }
        }
        self.enqueue_submission(entry)?;
        Ok(None)
    }

    pub(super) async fn confirm_recovery(
        &mut self,
        request: u64,
        proceed: bool,
    ) -> anyhow::Result<()> {
        let pending = self
            .recovery_request
            .take()
            .filter(|pending| {
                pending.id == request
                    && self.restart == Restart::AwaitingSend
                    && self.worker.is_none()
            })
            .context("This recovery request is no longer active")?;
        if !proceed {
            return Ok(());
        }
        self.require_no_local_shell()?;
        if let Some(binding) = pending.binding {
            self.lease
                .as_ref()
                .context("Missing recovery lease")?
                .retire_failed_binding(binding, true)
                .await?;
        }
        self.enqueue_submission(pending.entry)?;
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
        if self.backend == BackendId::Dsh || route.backend == BackendId::Dsh {
            ensure!(
                self.backend == BackendId::Dsh
                    && route.backend == BackendId::Dsh
                    && route.model.is_none(),
                "Shared DSH does not participate in routed handoffs"
            );
            ensure!(
                self.dsh_cancellation.is_none(),
                "Waiting for DSH ACP cancellation and process-tree teardown"
            );
            ensure!(
                self.dsh.is_some(),
                "Saved or retired DSH history is read-only without an eligible shared binding"
            );
            ensure!(
                self.log.as_ref().is_none_or(LiveTranscript::switch_ready),
                "{}",
                if self.log.as_ref().is_some_and(LiveTranscript::admitted) {
                    if self.dsh_settlement {
                        dsh::SETTLING
                    } else {
                        dsh::ADMITTED
                    }
                } else {
                    dsh::UNCONFIRMED
                }
            );
            ensure!(
                delivery == PromptDelivery::Asap && self.queue.is_empty(),
                "Shared DSH only supports ordinary input without a queue"
            );
        } else if self.live.compacting() || self.native_control.is_some() || self.mcp.is_some() {
            delivery = PromptDelivery::AfterTurn;
        }
        ensure!(
            self.queue.len() - usize::from(self.failed_restart_head()) < MAX_QUEUED_PROMPTS,
            "The submission queue is full"
        );
        let id = self
            .submission_id
            .checked_add(1)
            .context("Submission IDs exhausted")?;
        Ok(Submission {
            id,
            route,
            delivery,
            text,
            record,
            phase: SubmissionPhase::Queued,
            agent_transition: false,
            display: None,
        })
    }

    fn failed_restart_head(&self) -> bool {
        self.restart == Restart::AwaitingSend
            && self.queue.first().is_some_and(|head| {
                matches!(
                    head.phase,
                    SubmissionPhase::Failed | SubmissionPhase::Uncertain
                )
            })
    }

    pub(super) fn enqueue_submission(&mut self, entry: Submission) -> anyhow::Result<()> {
        let failed = self.failed_restart_head().then(|| self.queue.remove(0));
        let id = entry.id;
        let insertion = if entry.delivery == PromptDelivery::Asap {
            self.queue
                .iter()
                .position(|entry| {
                    entry.delivery == PromptDelivery::AfterTurn
                        && matches!(
                            entry.phase,
                            SubmissionPhase::Queued | SubmissionPhase::Waiting
                        )
                })
                .unwrap_or(self.queue.len())
        } else {
            self.queue.len()
        };
        self.queue.insert(insertion, entry);
        if let Err(error) = self.publish_queue() {
            self.queue.remove(insertion);
            if let Some(head) = failed {
                self.queue.insert(0, head);
            }
            return Err(error);
        }
        if self.restart == Restart::AwaitingSend {
            self.restart = Restart::Fresh;
        }
        self.submission_id = id;
        Ok(())
    }

    pub(super) fn submission_projection(&self) -> Vec<Submission> {
        let mut agent = self.binding().map(|_| self.backend);
        self.queue
            .iter()
            .cloned()
            .map(|mut entry| {
                entry.agent_transition = agent.is_some_and(|agent| agent != entry.route.backend);
                agent = Some(entry.route.backend);
                entry
            })
            .collect()
    }

    pub(super) fn publish_queue(&mut self) -> anyhow::Result<()> {
        self.broadcast(Update::Submissions(self.submission_projection()))
    }

    pub(super) fn begin_submission(
        &mut self,
        phase: SubmissionPhase,
        progress: SubmissionProgress,
    ) -> anyhow::Result<()> {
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
        self.publish_queue()
    }

    pub(super) async fn submission_ready(&mut self, notice: Option<String>) -> anyhow::Result<()> {
        let notice = if let Some(text) = notice {
            let sequence = self
                .lease
                .as_ref()
                .context("Missing live lease")?
                .watermark()
                .await?
                .sequence();
            Some(SwitchNotice { sequence, text })
        } else {
            None
        };
        if let Some(display) = self
            .queue
            .first_mut()
            .and_then(|head| head.display.as_mut())
        {
            display.progress = SubmissionProgress::Sending;
            display.notice = notice;
        } else if let Some(notice) = notice {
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
        if let Some((expected, submission, text)) = &self.submission_echo {
            let owned = match self.backend {
                BackendId::Pi | BackendId::Dsh => owned_echo,
                _ => operation == Some(*expected),
            };
            if owned
                && matches!(&event, AgentEvent::Timeline(TimelineEvent::Append(record))
                if matches!(&record.fact, e_runtime::agent::TimelineFact::UserMessage { text: actual, source_kind, .. }
                    if actual == text && source_kind.as_deref() == Some("user")))
            {
                let submission = *submission;
                self.submission_echo = None;
                let AgentEvent::Timeline(TimelineEvent::Append(record)) = event else {
                    unreachable!()
                };
                return self.broadcast(Update::SubmissionEcho { submission, record });
            }
        }
        self.broadcast(Update::Agent(event))
    }

    pub(super) fn phase(&mut self, phase: SubmissionPhase) -> anyhow::Result<()> {
        if let Some(head) = self.queue.first_mut() {
            if head.phase != phase {
                head.phase = phase;
                self.publish_queue()?;
            }
        }
        Ok(())
    }

    pub(super) fn fail_submission(&mut self, error: &str, uncertain: bool) {
        self.finish_start(Some(error));
        let dsh_reply = self.dsh_reply.take();
        if let Some(head) = self.queue.first_mut() {
            let display = head.display.get_or_insert(SubmissionDisplay {
                progress: SubmissionProgress::Sending,
                notice: None,
                failure: None,
            });
            display.failure = Some(error.chars().take(512).collect());
        } else {
            let _ = self.broadcast(Update::Failure(error.to_owned()));
            return;
        }
        if let Err(error) = self.phase(if uncertain {
            SubmissionPhase::Uncertain
        } else {
            SubmissionPhase::Failed
        }) {
            eprintln!("Cannot publish submission state: {error}");
        }
        if let Some((client, id)) = dsh_reply {
            self.reply(client, id, Some(error.to_owned()));
            self.queue.clear();
            let _ = self.publish_queue();
        }
    }

    pub(super) fn edit_submission(
        &mut self,
        id: u64,
        expected: String,
        text: String,
    ) -> anyhow::Result<()> {
        let index = self
            .queue
            .iter()
            .position(|entry| entry.id == id && entry.editable() && entry.text == expected)
            .context("Message changed or no longer waiting. Edit not applied.")?;
        if let Some(record) = &self.queue[index].record {
            ensure!(
                Some(record.binding) == self.binding(),
                "Record binding changed"
            );
            records::validate(&text, &self.live)?;
            ensure!(
                record.restore_route || text.starts_with('/'),
                "Expected a direct native command"
            );
        } else {
            validate_prompt(&text)?;
        }
        self.queue[index].text = text;
        if let Err(error) = self.publish_queue() {
            self.queue[index].text = expected;
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn cancel_submission(&mut self, id: u64) -> anyhow::Result<()> {
        ensure!(
            cancellable_submission(&self.queue) == Some(id),
            "No matching cancellable submission"
        );
        let index = self
            .queue
            .iter()
            .position(|entry| entry.id == id)
            .expect("matched submission");
        if index == 0 {
            if self.queue[0].phase == SubmissionPhase::Steering {
                let operation = self.steer.context("Missing staged steering operation")?;
                self.worker
                    .as_ref()
                    .context("No active worker")?
                    .command_sender()
                    .try_send(CommandEnvelope {
                        operation,
                        command: RuntimeCommand::CancelSteer,
                    })
                    .map_err(|_| anyhow::anyhow!("Native request queue is unavailable"))?;
                return self.phase(SubmissionPhase::CancellingSteer);
            }
            ensure!(
                !self.uses_dsh_acp() || self.starting.is_none(),
                "Wait for DSH ACP startup before cancelling its prompt"
            );
            ensure!(
                self.native_record.is_none(),
                "Wait for Record restoration before removing its submission"
            );
            ensure!(
                self.route_control.is_none(),
                "Wait for native model confirmation before cancelling"
            );
            self.switching = None;
            if self.starting.take().is_some() {
                self.pi_idle = None;
                self.worker = None;
            }
        }
        self.queue.remove(index);
        if self.deferred_steer == Some(id) {
            self.deferred_steer = None;
        }
        if let Some((client, id)) = self.dsh_reply.take() {
            self.reply(
                client,
                id,
                Some("Prompt cancelled before dispatch".to_owned()),
            );
        }
        self.publish_queue()
    }

    pub(super) fn fail_handoff(&mut self, error: &str, uncertain: bool) {
        let Some(handoff) = &mut self.handoff_interrupt else {
            return;
        };
        if handoff.deadline.take().is_some()
            && self
                .queue
                .first()
                .is_some_and(|head| head.id == handoff.submission)
        {
            self.fail_submission(error, uncertain);
        }
    }

    pub(super) fn consumed_submission(&mut self) -> anyhow::Result<()> {
        ensure!(
            self.queue
                .first()
                .is_some_and(|entry| entry.phase == SubmissionPhase::Dispatched),
            "Unowned submission consumption"
        );
        self.queue.remove(0);
        self.finish_start(None);
        if let Some((client, id)) = self.dsh_reply.take() {
            self.reply(client, id, None);
        }
        self.publish_queue()
    }

    fn route_matches(&self, route: &Route) -> bool {
        route.backend == self.backend
            && match &route.model {
                Some(expected) => self
                    .live_model
                    .as_ref()
                    .is_some_and(|current| confirms(current, expected)),
                None => self.using_backend_default,
            }
    }

    pub(super) async fn dispatch_queued(&mut self) -> anyhow::Result<()> {
        if self.restart == Restart::AwaitingSend {
            return Ok(());
        }
        if self.handoff_interrupt.is_some() && self.verified_idle() {
            self.handoff_interrupt = None;
        }
        let Some(head) = self.queue.first().cloned() else {
            return Ok(());
        };
        if matches!(
            head.phase,
            SubmissionPhase::Failed | SubmissionPhase::Uncertain | SubmissionPhase::Dispatched
        ) || self.starting.is_some()
            || self.switching.is_some()
            || self.route_control.is_some()
        {
            return Ok(());
        }
        if self.local_shell.is_some()
            || self.native_control.is_some()
            || self.mcp.is_some()
            || self.native_record.is_some()
            || self.live.compacting()
            || self.prompt.is_some()
            || self.steer.is_some()
            || self.approval.is_some()
            || self.question.is_some()
            || self.tasks.delivery.is_some()
            || self.tasks.coordinator.awaiting_receipt()
        {
            return self.wait_submission();
        }
        let result = self.advance_submission(&head).await;
        if let Err(error) = result {
            if self.native_record.is_some() {
                return self.hold_record(format!("Record preparation could not be confirmed: {error}. Cancel to reconcile; the body will not be replayed."));
            }
            let uncertain = self.log.as_ref().is_some_and(|log| !log.switch_ready())
                && self
                    .queue
                    .first()
                    .is_some_and(|entry| entry.phase == SubmissionPhase::Dispatched);
            if self.worker.is_none() && self.backend != BackendId::Dsh {
                self.restart = Restart::AwaitingSend;
            }
            self.fail_submission(&format!("Submission was not retried: {error}"), uncertain);
        }
        Ok(())
    }

    pub(super) fn defer_steering(&mut self) -> anyhow::Result<()> {
        let head = self.queue.first().context("Missing deferred submission")?;
        if head.phase == SubmissionPhase::CancellingSteer {
            self.queue.remove(0);
            return self.publish_queue();
        }
        self.deferred_steer = Some(head.id);
        self.phase(SubmissionPhase::Waiting)
    }

    fn wait_submission(&mut self) -> anyhow::Result<()> {
        if self
            .queue
            .first()
            .is_some_and(|entry| entry.phase == SubmissionPhase::Queued)
        {
            self.phase(SubmissionPhase::Waiting)?;
        }
        Ok(())
    }

    async fn advance_submission(&mut self, head: &Submission) -> anyhow::Result<()> {
        if head.record.is_some() {
            if !self.verified_idle() {
                return self.wait_submission();
            }
            return self.start_record(head).await;
        }
        let target = &head.route;
        let cross_agent = self.binding().is_some() && target.backend != self.backend;
        let idle = self.verified_idle();
        if self.handoff_interrupt.is_some() {
            return self.wait_submission();
        }
        if cross_agent {
            ensure!(
                !self.native_children_unverified,
                "Cannot verify that native collaboration is settled"
            );
            if !self.tasks.decisions.is_empty() {
                return self.wait_submission();
            }
        }
        let busy = self.binding().is_some() && !idle;
        if busy {
            if head.delivery == PromptDelivery::Asap && self.status == AgentStatus::Running {
                if cross_agent
                    && !self.antigravity_work_unconfirmed()
                    && self.log.as_ref().is_some_and(LiveTranscript::admitted)
                {
                    ensure!(
                        worktrees::available(&self.cwd, self.checkout.as_ref()).await?,
                        "Saved workspace is unavailable or changed"
                    );
                    self.begin_submission(
                        SubmissionPhase::Interrupting,
                        SubmissionProgress::Switching,
                    )?;
                    let operation = self.dispatch(AgentRequest::Interrupt).await?;
                    self.handoff_interrupt = Some(HandoffInterrupt {
                        submission: head.id,
                        operation,
                        deadline: Some(Instant::now() + STARTUP_TIMEOUT),
                    });
                    return Ok(());
                }
                if head.display.is_none()
                    && self.deferred_steer != Some(head.id)
                    && self.steering_available
                    && self.route_matches(target)
                    && self.log.as_ref().is_some_and(LiveTranscript::can_steer)
                {
                    self.send_submission(head, true).await?;
                    return Ok(());
                }
            }
            return self.wait_submission();
        }
        ensure!(
            worktrees::available(&self.cwd, self.checkout.as_ref()).await?,
            "Saved workspace is unavailable or changed"
        );
        if self.binding().is_none() {
            self.begin_submission(SubmissionPhase::Preparing, SubmissionProgress::Starting)?;
            return self.activate(target.clone()).await;
        }
        if !self.verified_idle() {
            return self.wait_submission();
        }
        if cross_agent {
            self.begin_submission(SubmissionPhase::Preparing, SubmissionProgress::Switching)?;
            self.begin_switch(target.clone(), head.id).await
        } else if self.route_matches(target) {
            self.send_submission(head, false).await
        } else {
            self.prepare_live_model(head).await
        }
    }

    async fn send_submission(&mut self, head: &Submission, steer: bool) -> anyhow::Result<()> {
        let prompt = PromptInput::text(head.text.clone());
        let request = if steer {
            AgentRequest::Steer { prompt }
        } else {
            AgentRequest::Input { prompt }
        };
        let operation = self.dispatch(request).await?;
        if steer {
            self.steer = Some(operation);
            return self.phase(if self.backend == BackendId::Pi {
                SubmissionPhase::Steering
            } else {
                SubmissionPhase::Dispatched
            });
        }
        self.deferred_steer = None;
        self.prompt = Some(operation);
        self.submission_echo = Some((operation, head.id, head.text.clone()));
        self.first_title(&head.text);
        self.begin_submission(SubmissionPhase::Dispatched, SubmissionProgress::Sending)?;
        if self.backend == BackendId::Dsh && !self.dsh_admission {
            self.dsh_delivery_status(Some(dsh::UNCONFIRMED))?;
            self.prompt = None;
            self.fail_submission(dsh::UNCONFIRMED, true);
        }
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
        self.route_control = Some(RouteControl {
            submission: head.id,
            operation,
            fence: None,
            deadline: Instant::now() + STARTUP_TIMEOUT,
        });
        if self.backend == BackendId::Pi {
            match self
                .dispatch(AgentRequest::CapturePromptState {
                    record_id: operation.0,
                })
                .await
            {
                Ok(fence) => {
                    self.route_control
                        .as_mut()
                        .expect("owned model control")
                        .fence = Some(fence)
                }
                Err(error) => self.fail_route_control(&error.to_string(), true),
            }
        }
        Ok(())
    }

    pub(super) fn fail_route_control(&mut self, error: &str, uncertain: bool) {
        if let Some(control) = self.route_control.take() {
            if self
                .queue
                .first()
                .is_some_and(|entry| entry.id == control.submission)
            {
                self.fail_submission(error, uncertain);
            } else {
                let _ = self.broadcast(Update::Failure(error.to_owned()));
            }
        }
    }

    pub(super) async fn confirm_live_model(
        &mut self,
        operation: Option<OperationId>,
        event: &AgentEvent,
    ) -> anyhow::Result<()> {
        let Some(control) = &self.route_control else {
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
        let Some(head) = self
            .queue
            .first()
            .filter(|entry| entry.id == control.submission)
        else {
            self.route_control = None;
            return Ok(());
        };
        if let Some(model) = confirmed.filter(|model| {
            head.route
                .model
                .as_ref()
                .is_some_and(|target| confirms(model, target))
        }) {
            let route = Route {
                backend: self.backend,
                model: Some(model.clone()),
            };
            self.lease
                .as_ref()
                .context("Missing live lease")?
                .save_shared_route(serde_json::to_string(&route)?)
                .await?;
            self.route_control = None;
            self.publish_confirmed_route(route, false)?;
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
            && self.route_control.as_ref().is_some_and(|control| {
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
