use super::*;
use e_runtime::{
    prompt_queue::PromptState,
    shared_session::{SubmissionProgress, SubmittedRecord},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Baseline,
    Selecting,
    Body,
    Settling,
    Restoring,
    Held { restoring: bool },
}

pub(super) struct Execution {
    pub(super) deadline: Option<Instant>,
    id: u64,
    phase: Phase,
    restore_route: bool,
    baseline: Option<ModelSelection>,
    target: Option<ModelSelection>,
    readback: Option<Result<ModelSelection, String>>,
    fence: OperationId,
    body: Option<OperationId>,
    request: Option<String>,
    expects_run: Option<bool>,
    consumed: bool,
    finished: bool,
    completed: bool,
    cancelled: bool,
    error: Option<String>,
}

impl Execution {
    pub(super) fn may_have_run(&self) -> bool {
        self.body.is_some()
    }
}

pub(super) fn validate(text: &str, live: &LiveState) -> anyhow::Result<()> {
    ensure!(
        !text.trim().is_empty() && text.len() <= crate::storage::MAX_TEXT_BYTES,
        "Record requires bounded nonempty text"
    );
    let name = text.split_whitespace().next().unwrap_or_default();
    ensure!(
        !name
            .strip_prefix('/')
            .is_some_and(e_runtime::agent::is_provider_login_command),
        "Manage provider credentials in the native agent CLI"
    );
    ensure!(
        !text.starts_with('!') && !text.starts_with("//"),
        "Shell and nested model marks cannot be native Records"
    );
    ensure!(
        !name.starts_with("/__pie_") && !name.starts_with("/__e_"),
        "Private native controls are not command submissions"
    );
    ensure!(
        !matches!(
            name,
            "/new"
                | "/fork"
                | "/clone"
                | "/resume"
                | "/model"
                | "/effort"
                | "/thinking"
                | "/compact"
                | "/reload"
                | "/mcp"
                | "/side"
                | "/btw"
                | "/quit"
                | "/exit"
        ),
        "Use the dedicated control for this command"
    );
    if name.starts_with('/') {
        // Pi dispatches extension commands only at byte zero, with a literal space before args.
        let known = if text.starts_with("/skill:") || text.starts_with("/skill ") {
            PromptInput::text(text)
                .skill_name()
                .is_some_and(|skill| live.has_skill(skill))
        } else {
            text.strip_prefix('/')
                .and_then(|line| line.split(' ').next())
                .is_some_and(|command| !command.is_empty() && live.has_command(command))
        };
        ensure!(known, "Unknown Pi command or skill. Check the name and spacing or run /reload to refresh available commands and skills.");
    }
    Ok(())
}

impl Actor {
    pub(super) fn submit_record(
        &mut self,
        text: String,
        state: PromptState,
        restore_route: bool,
        delivery: PromptDelivery,
    ) -> anyhow::Result<()> {
        ensure!(
            self.backend == BackendId::Pi && self.binding().is_some(),
            "Native Records require an attached Pi binding"
        );
        ensure!(
            state.effort.as_ref().is_none_or(|effort| !effort.is_empty()
                && effort.len() <= 256
                && !effort.chars().any(char::is_control)),
            "Invalid Record effort"
        );
        ensure!(
            restore_route
                || (text.trim_start().starts_with('/')
                    && state.model.is_none()
                    && state.effort.is_none()),
            "Only direct native commands may retain native route changes"
        );
        let record = SubmittedRecord {
            state,
            restore_route,
            binding: self.binding().unwrap(),
        };
        let entry = self.prepare_submission(
            text,
            Route {
                backend: BackendId::Pi,
                model: record.state.model.clone(),
            },
            delivery,
            Some(record),
        )?;
        self.enqueue_submission(entry)
    }

    pub(super) async fn start_record(&mut self, head: &Submission) -> anyhow::Result<()> {
        let record = head.record.as_ref().expect("Record submission");
        ensure!(
            self.backend == BackendId::Pi && self.binding() == Some(record.binding),
            "Record binding retired before dispatch; nothing was sent"
        );
        validate(&head.text, &self.live)?;
        ensure!(
            !self
                .log
                .as_ref()
                .is_some_and(LiveTranscript::has_pending_context),
            "Send an ordinary prompt to deliver pending application history first"
        );
        self.begin_submission(scheduler::Change::Configure, SubmissionProgress::Sending)?;
        let fence = OperationId(
            self.operation
                .checked_add(1)
                .context("Operation IDs exhausted")?,
        );
        self.operations.start(Barrier::Record(Execution {
            deadline: Some(Instant::now() + STARTUP_TIMEOUT),
            id: head.id,
            phase: Phase::Baseline,
            restore_route: record.restore_route,
            baseline: None,
            target: None,
            readback: None,
            fence,
            body: None,
            request: None,
            expects_run: None,
            consumed: false,
            finished: false,
            completed: false,
            cancelled: false,
            error: None,
        }))?;
        self.broadcast(Update::Agent(AgentEvent::Session(
            SessionEvent::ControlPending(true),
        )))?;
        self.dispatch(AgentRequest::CapturePromptState { record_id: fence.0 })
            .await?;
        Ok(())
    }

    async fn record_fence(&mut self, phase: Phase) -> anyhow::Result<()> {
        let fence = OperationId(
            self.operation
                .checked_add(1)
                .context("Operation IDs exhausted")?,
        );
        let owner = self.operations.record_mut().expect("owned Record");
        owner.phase = phase;
        owner.fence = fence;
        owner.deadline = Some(Instant::now() + STARTUP_TIMEOUT);
        self.dispatch(AgentRequest::CapturePromptState { record_id: fence.0 })
            .await?;
        Ok(())
    }

    async fn record_select(&mut self, model: ModelSelection, phase: Phase) -> anyhow::Result<()> {
        let operation = self
            .dispatch(AgentRequest::ModelSet {
                provider: model.provider,
                model: model.model,
                reasoning_effort: model.reasoning_effort,
            })
            .await?;
        let owner = self.operations.record_mut().context("Missing Record")?;
        owner.fence = operation;
        owner.phase = phase;
        owner.deadline = Some(Instant::now() + STARTUP_TIMEOUT);
        Ok(())
    }

    async fn record_body(&mut self) -> anyhow::Result<()> {
        let head = self.scheduler.head().context("Missing owned Record")?;
        let request = if head.text.trim_start().starts_with('/') {
            AgentRequest::Command {
                line: head.text.clone(),
                images: Vec::new(),
            }
        } else {
            AgentRequest::Input {
                prompt: PromptInput::text(head.text.clone()),
            }
        };
        let operation = OperationId(
            self.operation
                .checked_add(1)
                .context("Operation IDs exhausted")?,
        );
        let head_id = head.id;
        let text = head.text.clone();
        let owner = self.operations.record_mut().expect("owned Record");
        owner.phase = Phase::Body;
        owner.deadline = Some(Instant::now() + Duration::from_secs(600));
        owner.body = Some(operation);
        self.dispatch_submission(
            head_id,
            AgentRequest::Record {
                record_id: operation.0,
                request: Box::new(request),
            },
        )
        .await?;
        if !text.trim_start().starts_with('/') || text.trim_start().starts_with("/skill:") {
            self.first_title(&text);
        }
        self.scheduler.sent(operation, head_id, text);
        self.change_head(scheduler::Change::Dispatch)
    }

    pub(super) async fn observe_record(&mut self, event: &AgentEvent) -> anyhow::Result<()> {
        let Some(owner) = self.operations.record_mut() else {
            return Ok(());
        };
        match event {
            AgentEvent::Interaction(InteractionEvent::PromptDispatched {
                record_id: Some(id),
                request_id,
                ..
            }) if owner.body.is_some_and(|body| body.0 == *id) => {
                owner.request = Some(request_id.clone())
            }
            AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                request_id,
                expects_run,
                ..
            }) if owner.request.as_ref() == Some(request_id) => {
                owner.expects_run = Some(*expects_run);
                owner.deadline = None;
            }
            AgentEvent::Interaction(InteractionEvent::PromptRejected { request_id, .. })
                if owner.request.as_ref() == Some(request_id) =>
            {
                owner.error = Some("Native Record was rejected; it was not replayed".into());
                owner.completed = true;
            }
            AgentEvent::Interaction(InteractionEvent::CommandResult { id, outcome, .. })
                if owner.request.as_ref() == Some(id) =>
            {
                owner.completed = outcome != "unconfirmed";
                if outcome != "success" {
                    owner.error = Some(format!("Native command result: {outcome}"));
                }
            }
            AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                request_id,
                confirmed,
                ..
            }) if owner.request.as_ref() == Some(request_id) => owner.completed = *confirmed,
            AgentEvent::Timeline(TimelineEvent::Append(record))
                if owner.phase == Phase::Body
                    && matches!(record.fact, e_runtime::agent::TimelineFact::RunFinished) =>
            {
                owner.finished = true
            }
            AgentEvent::Interaction(InteractionEvent::PromptStateCaptured {
                record_id,
                session_id,
                result,
            }) if owner.fence.0 == *record_id
                && !matches!(owner.phase, Phase::Body | Phase::Held { .. }) =>
            {
                if self.matches_session(session_id) {
                    self.record_readback(OperationId(*record_id), result.clone());
                }
            }
            _ => (),
        }
        Ok(())
    }

    pub(super) fn record_readback(
        &mut self,
        operation: OperationId,
        result: Result<ModelSelection, String>,
    ) -> bool {
        let Some(owner) = self.operations.record_mut().filter(|c| {
            c.fence == operation
                && !matches!(c.phase, Phase::Body | Phase::Held { .. })
                && c.readback.is_none()
        }) else {
            return false;
        };
        owner.readback = Some(result);
        true
    }

    async fn apply_readback(
        &mut self,
        phase: Phase,
        result: Result<ModelSelection, String>,
    ) -> anyhow::Result<()> {
        let current = match &result {
            Ok(model) => model.clone(),
            Err(error) => {
                let owner = self.operations.record_mut().unwrap();
                owner.error = Some(error.clone());
                if phase == Phase::Baseline {
                    return self.finish_record().await;
                }
                if phase == Phase::Selecting {
                    return self.restore_record().await;
                }
                return self.hold_record(format!("Record state is unconfirmed: {error}. Cancel to reconcile; the body will not be replayed."));
            }
        };
        if !self.record_native_idle() {
            let message =
                "Native work changed during Record preparation; dependent work remains held"
                    .to_owned();
            if phase == Phase::Baseline {
                self.operations.record_mut().unwrap().error = Some(message);
                return self.finish_record().await;
            }
            return self.hold_record(message);
        }
        match phase {
            Phase::Baseline => {
                if self.operations.record().unwrap().error.is_some() {
                    return self.finish_record().await;
                }
                let state = &self
                    .scheduler
                    .head()
                    .context("Missing Record")?
                    .record
                    .as_ref()
                    .unwrap()
                    .state;
                let target =
                    match e_runtime::prompt_queue::record_route(state, &self.models, &current) {
                        Ok(target) => target,
                        Err(error) => {
                            self.operations.record_mut().unwrap().error = Some(error);
                            return self.finish_record().await;
                        }
                    };
                let owner = self.operations.record_mut().unwrap();
                owner.baseline = Some(current.clone());
                owner.target = Some(target.clone());
                if target == current {
                    self.record_body().await?;
                } else {
                    self.record_select(target, Phase::Selecting).await?;
                }
            }
            Phase::Selecting => {
                let owner = self.operations.record().unwrap();
                if owner.error.is_some() {
                    return self.restore_record().await;
                }
                if owner
                    .target
                    .as_ref()
                    .is_some_and(|target| super::submissions::confirms(&current, target))
                {
                    self.record_body().await?;
                } else {
                    self.operations.record_mut().unwrap().error = Some(
                        "Native model did not confirm the temporary route; body was not sent"
                            .into(),
                    );
                    self.restore_record().await?;
                }
            }
            Phase::Settling => {
                let owner = self.operations.record().unwrap();
                if !owner.restore_route {
                    if owner.baseline.as_ref() != Some(&current) {
                        let route = Route {
                            backend: self.backend,
                            model: Some(current.clone()),
                        };
                        self.lease
                            .as_ref()
                            .context("Missing Record lease")?
                            .save_shared_route(serde_json::to_string(&route)?)
                            .await?;
                        self.publish_confirmed_route(route, Some(&current))?;
                    }
                    return self.finish_record().await;
                }
                if owner.baseline.as_ref() == Some(&current) {
                    self.finish_record().await?;
                } else {
                    self.restore_record().await?;
                }
            }
            Phase::Restoring => {
                if self.operations.record().unwrap().baseline.as_ref() == Some(&current) {
                    self.finish_record().await?;
                } else {
                    self.hold_record("Native model restoration is unconfirmed; dependent work remains held. Cancel to reconcile.".into())?;
                }
            }
            _ => (),
        }
        Ok(())
    }

    pub(super) fn record_consumed(&mut self) {
        if let Some(owner) = self.operations.record_mut() {
            owner.consumed = true;
            owner.deadline = None;
        }
    }

    fn record_native_idle(&self) -> bool {
        self.facts().check(Operation::AdvanceRecord).is_ok()
    }

    pub(super) async fn advance_record(&mut self) -> anyhow::Result<()> {
        if self.operations.record().is_none() || !self.record_native_idle() {
            return Ok(());
        }
        if let Some((phase, result)) = self
            .operations
            .record_mut()
            .and_then(|owner| Some((owner.phase, owner.readback.take()?)))
        {
            return self.apply_readback(phase, result).await;
        }
        if self.operations.record().is_some_and(|owner| {
            owner.phase == Phase::Body
                && (owner.completed
                    || (owner.finished && (owner.expects_run == Some(true) || owner.consumed)))
        }) && self.record_native_idle()
        {
            self.record_fence(Phase::Settling).await?;
        }
        Ok(())
    }

    async fn restore_record(&mut self) -> anyhow::Result<()> {
        let baseline = self
            .operations
            .record()
            .and_then(|owner| owner.baseline.clone())
            .context("Missing Record baseline")?;
        self.record_select(baseline, Phase::Restoring).await
    }

    async fn finish_record(&mut self) -> anyhow::Result<()> {
        let owner = self.operations.record().expect("owned Record");
        if let Some(operation) = owner.body {
            self.log
                .as_mut()
                .context("Missing Record transcript")?
                .finish_record(operation, owner.error.is_none())
                .await?;
            // A local Pi command completes at Record readback, without a model run admission.
            if let Some(key) = self
                .scheduler
                .foreground()
                .filter(|key| key.operation == operation && Some(key.binding) == self.binding())
            {
                self.scheduler.release_run(key);
            }
        }
        let owner = self.operations.take_record().expect("owned Record");
        self.scheduler.finish_flight();
        self.scheduler.clear_echo();
        self.broadcast(Update::Agent(AgentEvent::Session(
            SessionEvent::ControlPending(false),
        )))?;
        ensure!(
            self.scheduler
                .head()
                .is_some_and(|head| head.id == owner.id),
            "Record queue ownership changed"
        );
        if let Some(error) = owner.error.filter(|_| !owner.cancelled) {
            self.fail_submission(&error, false);
        } else {
            self.scheduler.remove(owner.id);
            self.publish_queue()?;
        }
        Ok(())
    }

    pub(super) fn holds_record_restoration(&self) -> bool {
        let (Some(owner), Some(head), Some(binding)) = (
            self.operations.record(),
            self.scheduler.head(),
            self.binding(),
        ) else {
            return false;
        };
        matches!(owner.phase, Phase::Held { restoring: true })
            && owner.id == head.id
            && head.record.as_ref().is_some_and(|r| r.binding == binding)
            && self.scheduler.uncertain()
    }

    pub(super) fn hold_record(&mut self, message: String) -> anyhow::Result<()> {
        let owner = self.operations.record_mut().expect("owned Record");
        owner.phase = Phase::Held {
            restoring: owner.phase == Phase::Restoring,
        };
        owner.deadline = None;
        owner.error.get_or_insert_with(|| message.clone());
        self.fail_submission(&message, true);
        self.broadcast(Update::Failure(message))
    }

    pub(super) fn record_timeout(&mut self) -> anyhow::Result<()> {
        if let Some(owner) = self.operations.record_mut() {
            owner.deadline = None;
            owner
                .error
                .get_or_insert_with(|| "Native Record confirmation timed out".into());
            self.fail_submission(
                "Native Record confirmation timed out; cancel to reconcile, without replay",
                true,
            );
            self.broadcast(Update::Failure("Native Record confirmation timed out. Dependent work remains held; cancel to reconcile. The body will not be replayed.".into()))?;
        }
        Ok(())
    }

    pub(super) async fn record_rejected(
        &mut self,
        operation: Option<OperationId>,
        error: &e_runtime::RuntimeError,
    ) -> anyhow::Result<bool> {
        if error.kind != RuntimeErrorKind::Rejected
            || operation.is_none()
            || !self
                .operations
                .record()
                .is_some_and(|owner| owner.body == operation)
        {
            return Ok(false);
        }
        if self
            .log
            .as_mut()
            .context("Missing Record transcript")?
            .rejection(operation, error.kind)
            .await?
            .is_none()
        {
            return Ok(false);
        }
        let owner = self.operations.record_mut().unwrap();
        owner.error = Some(error.to_string());
        owner.completed = true;
        self.scheduler.finish_flight();
        Ok(true)
    }

    pub(super) async fn cancel_record(&mut self) -> anyhow::Result<()> {
        let running = self.scheduler.foreground().is_some();
        if running {
            self.dispatch(AgentRequest::Interrupt).await?;
        }
        let owner = self.operations.record_mut().unwrap();
        owner.cancelled = true;
        owner
            .error
            .get_or_insert_with(|| "Record cancelled; its body was not replayed".into());
        if matches!(owner.phase, Phase::Held { .. }) && !running {
            let phase = if owner.baseline.is_some() {
                Phase::Settling
            } else {
                Phase::Baseline
            };
            self.record_fence(phase).await?;
        }
        Ok(())
    }
}
