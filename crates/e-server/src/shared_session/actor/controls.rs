use super::*;
use e_runtime::shared_session::NativeControl;

pub(super) struct PendingControl {
    operation: OperationId,
    confirmed: bool,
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
        let codex = self.backend == BackendId::Codex;
        ensure!(
            self.backend == BackendId::Pi
                || (codex && matches!(control, NativeControl::Compact { .. })),
            "Native controls are not supported on this backend"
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
