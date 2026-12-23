use super::*;
use e_runtime::shared_session::NativeControl;

pub(super) struct PendingControl {
    pub(super) operation: OperationId,
    confirmed: bool,
    fallback: Option<(Binding, u64)>,
    accepted: bool,
    pub(super) deadline: Option<Instant>,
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

    pub(super) async fn native_control(&mut self, control: NativeControl) -> anyhow::Result<()> {
        use e_runtime::CompactionKind;
        let kind = self.backend.compaction();
        if kind == CompactionKind::LocalHandoff {
            ensure!(
                matches!(control, NativeControl::Compact { ref instructions } if instructions.trim().is_empty()),
                "Only bare /compact is supported on this backend"
            );
            return self.local_compact().await;
        }
        let codex = kind == CompactionKind::NativeBare;
        ensure!(
            !codex || matches!(control, NativeControl::Compact { .. }),
            "Only bare /compact is supported on this backend"
        );
        self.facts().check(Operation::Control)?;
        let line = match control {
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
                if codex {
                    ensure!(
                        instructions.trim().is_empty(),
                        "Codex /compact does not accept custom instructions"
                    );
                    "/compact".into()
                } else {
                    format!("/compact {}", instructions.trim())
                }
            }
            NativeControl::SetCompactionModel { provider, model } => {
                ensure!(
                    [&provider, &model].iter().all(|value| !value.is_empty()
                        && value.len() <= 256
                        && !value.chars().any(|c| c.is_whitespace() || c.is_control())),
                    "Invalid compaction model"
                );
                format!("/compact set-model {provider}/{model}")
            }
            NativeControl::ResetCompactionModel => "/compact unset-model".into(),
            NativeControl::Reload => {
                self.require_reload().await?;
                "/reload".into()
            }
        };
        let operation = self
            .dispatch(AgentRequest::Command {
                line,
                images: Vec::new(),
            })
            .await?;
        self.operations.start(Barrier::Control(PendingControl {
            operation,
            confirmed: false,
            fallback: None,
            accepted: false,
            deadline: Some(Instant::now() + Duration::from_secs(600)),
        }))?;
        self.broadcast(Update::Agent(AgentEvent::Session(
            SessionEvent::ControlPending(true),
        )))?;
        if !codex {
            self.dispatch(AgentRequest::CapturePromptState {
                record_id: operation.0,
            })
            .await?;
        }
        Ok(())
    }

    pub(super) fn accept_control(&mut self, operation: OperationId, finished: bool) {
        if let Some(owner) = self
            .operations
            .control_mut()
            .filter(|owner| owner.operation == operation)
        {
            owner.accepted = true;
            owner.confirmed |= finished;
            self.private_reply(None);
        }
    }

    pub(super) async fn refuse_control(
        &mut self,
        operation: OperationId,
        reason: &e_runtime::operation::Refusal,
    ) -> anyhow::Result<bool> {
        if self
            .operations
            .control()
            .is_none_or(|c| c.operation != operation)
        {
            return Ok(false);
        }
        if let e_runtime::operation::Refusal::Uncertain(error) = reason {
            return Err(error.clone().into());
        }
        let control = self.operations.take_control().unwrap();
        let allowed = self.private.as_ref().is_some_and(|p| {
            p.operation == operation
                && p.request.is_some()
                && p.deadline > Instant::now()
                && self.subscriptions.owns_live(p.owner.0, p.owner.1)
        });
        let error = if let Some((binding, watermark)) = control.fallback.filter(|_| {
            allowed
                && !control.accepted
                && matches!(reason, e_runtime::operation::Refusal::Unsupported)
        }) {
            async {
                ensure!(
                    self.binding() == Some(binding)
                        && self
                            .lease
                            .as_ref()
                            .context("Missing history")?
                            .watermark()
                            .await?
                            .sequence()
                            == watermark,
                    "Source changed before local compaction"
                );
                self.local_compact().await
            }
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

    async fn local_compact(&mut self) -> anyhow::Result<()> {
        self.facts().check(Operation::LocalCompact)?;
        let binding = self.binding().context("No attached agent")?;
        let lease = self.lease.as_ref().context("No attached conversation")?;
        ensure!(
            !self.tasks.has_callback_work()
                && !self.tasks.holds_shutdown()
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
        crate::history::context::compact(lease, source, self.backend, &catalog).await?;
        self.compacted_binding = Some(binding);
        self.broadcast(Update::Notice(
            e_runtime::shared_session::LOCAL_COMPACT_NOTICE.into(),
        ))
    }

    pub(super) fn finish_codex_control(&mut self, operation: Option<OperationId>) -> bool {
        if self.backend == BackendId::Codex {
            if let Some(control) = self
                .operations
                .control_mut()
                .filter(|c| operation == Some(c.operation))
            {
                control.confirmed = true;
                return true;
            }
        }
        false
    }

    pub(super) fn observe_control(&mut self, event: &AgentEvent) -> anyhow::Result<()> {
        let AgentEvent::Interaction(InteractionEvent::PromptStateCaptured {
            record_id,
            session_id,
            result,
        }) = event
        else {
            return Ok(());
        };
        if !self.matches_session(session_id) {
            return Ok(());
        }
        let Some(control) = self
            .operations
            .control_mut()
            .filter(|control| control.operation.0 == *record_id)
        else {
            return Ok(());
        };
        match result {
            Ok(_) => control.confirmed = true,
            Err(error) => self.control_unconfirmed(&format!(
                "Native control state could not be confirmed: {error}"
            ))?,
        }
        Ok(())
    }

    pub(super) fn control_unconfirmed(&mut self, message: &str) -> anyhow::Result<()> {
        if let Some(control) = self.operations.control_mut() {
            control.deadline = None;
            self.broadcast(Update::Failure(format!("{message}. Queued work remains held; cancel to reconcile native state. The command will not be replayed.")))?;
        }
        Ok(())
    }

    pub(super) fn settle_control(&mut self) -> anyhow::Result<()> {
        if self
            .operations
            .control()
            .is_some_and(|control| control.confirmed)
            && (self.backend != BackendId::Pi || self.bindings.idle_confirmed())
            && self.status == AgentStatus::Idle
            && !self.live.compacting()
        {
            self.operations.take_control();
            self.private = None;
            self.broadcast(Update::Agent(AgentEvent::Session(
                SessionEvent::ControlPending(false),
            )))?;
        }
        Ok(())
    }

    pub(super) async fn reconcile_control(&mut self) -> anyhow::Result<()> {
        ensure!(
            self.backend == BackendId::Pi,
            "Wait for native Codex compaction to settle"
        );
        let operation = self.dispatch(AgentRequest::Interrupt).await?;
        let control = self.operations.control_mut().expect("owned control");
        control.operation = operation;
        control.confirmed = false;
        control.deadline = Some(Instant::now() + STARTUP_TIMEOUT);
        self.dispatch(AgentRequest::CapturePromptState {
            record_id: operation.0,
        })
        .await?;
        Ok(())
    }
}
