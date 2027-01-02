use super::*;
use e_runtime::{
    operation::{Refusal, Revoker, Scope},
    shared_session::NativeControl,
};

pub(super) struct PendingControl {
    pub operation: OperationId,
    confirmed: bool,
    fallback: Option<(Binding, u64)>,
    accepted: bool,
    pub deadline: Option<Instant>,
}
impl Actor {
    pub(super) async fn require_reload(&self) -> anyhow::Result<()> {
        let unsettled = self
            .lease
            .as_ref()
            .context("Missing native conversation")?
            .has_unsettled_tasks()
            .await?;
        self.facts().check(Operation::Reload { unsettled })?;
        Ok(())
    }

    pub(super) async fn native_control(
        &mut self,
        owner: (u64, u64),
        id: u64,
        control: NativeControl,
    ) -> anyhow::Result<()> {
        let binding = self.binding().context("No attached agent")?;
        self.facts().check(Operation::Control)?;
        ensure!(
            self.private.is_none() && !self.operations.busy(),
            "Wait for pending native control"
        );
        let mut fallback = None;
        match &control {
            NativeControl::Compact { instructions } => {
                ensure!(
                    instructions.len() <= 16 * 1024,
                    "Compaction instructions are too long"
                );
                ensure!(
                    !matches!(
                        instructions.split_whitespace().next(),
                        Some("set-model" | "unset-model")
                    ),
                    "Use the compaction model control to change its route"
                );
                if instructions.trim().is_empty() {
                    fallback = Some((
                        binding,
                        self.lease
                            .as_ref()
                            .context("Missing history")?
                            .watermark()
                            .await?
                            .sequence(),
                    ));
                }
            }
            NativeControl::SetCompactionModel { provider, model } => ensure!(
                [provider, model].iter().all(|v| !v.is_empty()
                    && v.len() <= 256
                    && !v.chars().any(|c| c.is_whitespace() || c.is_control())),
                "Invalid compaction model"
            ),
            NativeControl::ResetCompactionModel => (),
            NativeControl::Reload => self.require_reload().await?,
        }
        ensure!(
            self.subscriptions.owns_live(owner.0, owner.1),
            "Controller retired"
        );
        let operation = self.next_operation()?;
        let (revoke, auth) = Revoker::issue(binding, operation, Scope::Control);
        let sender = self
            .bindings
            .worker()
            .context("No attached worker")?
            .command_sender();
        let permit = sender.try_reserve(e_runtime::Lane::Ordinary)?;
        match &control {
            NativeControl::Compact { .. } => {
                if self.backend == BackendId::Pi {
                    if let (Some(lease), Some(log)) = (&self.lease, &mut self.log) {
                        pi::recheck_head(lease, &self.cwd, log).await;
                    }
                }
                self.invalidate_native_head(false).await?;
            }
            NativeControl::Reload => self.invalidate_native_head(true).await?,
            _ => (),
        }
        ensure!(
            self.subscriptions.owns_live(owner.0, owner.1),
            "Controller retired"
        );
        self.operations.start(Barrier::Control(PendingControl {
            operation,
            confirmed: false,
            fallback,
            accepted: false,
            deadline: Some(Instant::now() + Duration::from_secs(600)),
        }))?;
        self.private = Some(private::Pending::new(owner, id, operation, revoke));
        if let Err(error) = permit.submit(
            CommandEnvelope {
                operation,
                command: RuntimeCommand::NativeControl(control),
            },
            Default::default(),
            Some(auth),
            None,
        ) {
            self.private = None;
            self.operations.take_control();
            return Err(error.into());
        }
        self.broadcast(Update::Agent(AgentEvent::Session(
            SessionEvent::ControlPending(true),
        )))
    }

    pub(super) fn accept_control(&mut self, operation: OperationId, finished: bool) {
        self.expire_private();
        if let Some(control) = self
            .operations
            .control_mut()
            .filter(|c| c.operation == operation)
        {
            control.accepted = true;
            control.confirmed |= finished;
            self.private_reply(None);
        }
    }

    pub(super) async fn refuse_control(
        &mut self,
        operation: OperationId,
        reason: &Refusal,
    ) -> anyhow::Result<bool> {
        if self
            .operations
            .control()
            .is_none_or(|c| c.operation != operation)
        {
            return Ok(false);
        }
        if let Refusal::Uncertain(error) = reason {
            return Err(error.clone().into());
        }
        self.expire_private();
        let control = self.operations.take_control().unwrap();
        let error = if let Some((binding, watermark)) = control
            .fallback
            .filter(|_| !control.accepted && matches!(reason, Refusal::Unsupported))
        {
            self.local_compact(operation, binding, watermark)
                .await
                .err()
                .map(|e| e.to_string())
        } else {
            Some(super::batches::message(reason))
        };
        if !self.private_reply(error.clone()) {
            if let Some(message) = error {
                self.broadcast(Update::Failure(message))?;
            }
        }
        self.private = None;
        self.broadcast(Update::Agent(AgentEvent::Session(
            SessionEvent::ControlPending(false),
        )))?;
        Ok(true)
    }

    async fn local_compact(
        &mut self,
        operation: OperationId,
        binding: Binding,
        watermark: u64,
    ) -> anyhow::Result<()> {
        self.facts().check(Operation::LocalCompact)?;
        ensure!(
            !self
                .log
                .as_ref()
                .is_some_and(LiveTranscript::history_incomplete),
            "Cannot compact across missing conversation history"
        );
        let lease = self.lease.as_ref().context("No attached conversation")?;
        ensure!(
            !self.tasks.has_callback_work()
                && !self.tasks.real_work()
                && !lease.has_unsettled_tasks().await?,
            "Wait for tasks and callbacks to settle"
        );
        ensure!(
            worktrees::available(&self.cwd, self.checkout.as_ref()).await?,
            "Saved workspace is unavailable or changed"
        );
        let source = self
            .log
            .as_ref()
            .context("Missing active history")?
            .task_parent()
            .0;
        let catalog = CatalogEvent::Models {
            providers: self.models.clone(),
            current: self.live_model.clone(),
        };
        ensure!(
            self.binding() == Some(binding) && lease.watermark().await?.sequence() == watermark,
            "Source changed before local compaction"
        );
        ensure!(
            self.private
                .as_ref()
                .is_some_and(|p| p.operation == operation
                    && p.request.is_some()
                    && p.deadline > Instant::now()
                    && self.subscriptions.owns_live(p.owner.0, p.owner.1)),
            "Local compaction no longer authorized"
        );
        crate::history::context::compact(lease, source, self.backend, &catalog).await?;
        if let Some(log) = &mut self.log {
            log.disable_native_proof();
        }
        self.compacted_binding = Some(binding);
        self.broadcast(Update::Notice(
            e_runtime::shared_session::LOCAL_COMPACT_NOTICE.into(),
        ))
    }

    pub(super) fn control_unconfirmed(&mut self, message: &str) -> anyhow::Result<()> {
        if let Some(c) = self.operations.control_mut() {
            c.deadline = None;
            self.broadcast(Update::Failure(format!(
                "{message}. Queued work remains held; the control will not be replayed."
            )))?;
        }
        Ok(())
    }
    pub(super) async fn settle_control(&mut self) -> anyhow::Result<()> {
        if self.operations.control().is_some_and(|c| c.confirmed)
            && (self.backend != BackendId::Pi || self.bindings.idle_confirmed())
            && self.status == AgentStatus::Idle
            && !self.live.compacting()
            && (self.native_compaction.is_none()
                || self.log.as_ref().is_some_and(LiveTranscript::switch_ready))
        {
            self.operations.take_control();
            self.private = None;
            self.advance_native_checkpoint().await;
            self.broadcast(Update::Agent(AgentEvent::Session(
                SessionEvent::ControlPending(false),
            )))?;
        }
        Ok(())
    }
    pub(super) async fn reconcile_control(&mut self) -> anyhow::Result<()> {
        ensure!(
            self.scheduler.foreground().is_some(),
            "Wait for native control settlement"
        );
        self.dispatch(AgentRequest::Interrupt).await?;
        self.operations.control_mut().unwrap().deadline = Some(Instant::now() + STARTUP_TIMEOUT);
        Ok(())
    }
}
