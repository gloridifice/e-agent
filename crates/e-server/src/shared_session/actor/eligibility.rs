use std::fmt;

use e_runtime::{
    agent::AgentStatus, shared_session::Action, BackendId, Binding, Capabilities, Support,
};

use super::{Actor, LiveTranscript};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Hold {
    Unsupported,
    Unavailable,
    Stale,
    Shell,
    Startup,
    Route,
    Queue,
    Input,
    Control,
    Record,
    Mcp,
    Compaction,
    Decision,
    Unconfirmed,
    Cleanup,
    Collaboration,
    ChildDecision,
    Delivery,
    Tasks,
    Workspace,
}

impl fmt::Display for Hold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unsupported => "This binding does not support the operation",
            Self::Unavailable => "This operation is unavailable on the active binding",
            Self::Stale => "The source binding is no longer active",
            Self::Shell => "Wait for the controller's local shell to finish",
            Self::Startup => "Wait for native startup",
            Self::Route => "Wait for native route preparation",
            Self::Queue => "Wait for pending submissions",
            Self::Input | Self::Decision | Self::Unconfirmed => {
                "Wait for native input, decisions and the local shell to settle"
            }
            Self::Control => "Wait for native resource controls to settle",
            Self::Record => "Wait for Record restoration",
            Self::Mcp => "Wait for native MCP settlement",
            Self::Compaction => "Wait for compaction to finish",
            Self::Cleanup => {
                "Native process cleanup could not be verified; this conversation remains held"
            }
            Self::Collaboration => "Cannot verify that native collaboration is settled",
            Self::ChildDecision => "The source binding still owns a pending child decision",
            Self::Delivery => "Wait for the in-flight child result receipt",
            Self::Tasks => {
                "Wait for application tasks and results before reloading native resources"
            }
            Self::Workspace => "Unsettled delivery or application tasks block switching worktrees",
        })
    }
}

impl std::error::Error for Hold {}

type Eligible = Result<(), Hold>;

fn qualify(implemented: bool, support: &Support) -> Eligible {
    match (implemented, support) {
        (false, _) | (_, Support::Unsupported) => Err(Hold::Unsupported),
        (_, Support::Unavailable(_)) => Err(Hold::Unavailable),
        (_, Support::Available { .. }) => Ok(()),
    }
}

pub(super) struct Evidence {
    pub dsh_admission: bool,
    pub dsh_settlement: bool,
    pub full_access: bool,
    pub review: Eligible,
    pub questions: Eligible,
    pub pi_mcp: bool,
    steering: Eligible,
    steering_ready: bool,
}

impl Default for Evidence {
    fn default() -> Self {
        Self {
            dsh_admission: false,
            dsh_settlement: false,
            full_access: false,
            review: Err(Hold::Unavailable),
            questions: Err(Hold::Unavailable),
            pi_mcp: false,
            steering: Err(Hold::Unavailable),
            steering_ready: false,
        }
    }
}

impl Evidence {
    pub(super) fn ready(backend: BackendId, dsh_acp: bool, caps: &Capabilities) -> Self {
        let interactive = matches!(backend, BackendId::Pi | BackendId::Codex);
        let dsh_admission = qualify(backend == BackendId::Dsh, &caps.prompt_admission).is_ok();
        let reviews = matches!(
            backend,
            BackendId::Pi
                | BackendId::Codex
                | BackendId::Antigravity
                | BackendId::Claude
                | BackendId::Cursor
        ) || dsh_admission
            || (backend == BackendId::Dsh && dsh_acp);
        Self {
            dsh_admission,
            dsh_settlement: qualify(dsh_admission, &caps.prompt_settlement).is_ok(),
            full_access: backend == BackendId::Codex && caps.full_access,
            review: qualify(reviews, &caps.approvals),
            questions: qualify(interactive, &caps.questions),
            steering: qualify(interactive, &caps.steering),
            ..Self::default()
        }
    }

    pub(super) fn steering(&self) -> Eligible {
        self.steering?;
        self.steering_ready.then_some(()).ok_or(Hold::Unavailable)
    }

    pub(super) fn set_steering(&mut self, ready: bool) {
        self.steering_ready = ready;
    }
}

pub(super) fn implements(backend: BackendId, dsh_acp: bool, action: &Action) -> bool {
    if backend == BackendId::Dsh {
        return matches!(
            action,
            Action::DismissTask { .. } | Action::DecideApproval { .. }
        ) || (dsh_acp
            && matches!(
                action,
                Action::Interrupt
                    | Action::StopAll
                    | Action::CancelChild { .. }
                    | Action::RespondToChild { .. }
            ));
    }
    match action {
        Action::ResumeCallbacks => matches!(
            backend,
            BackendId::Pi | BackendId::Codex | BackendId::Antigravity
        ),
        Action::DelegateCodex { .. } => backend == BackendId::Codex,
        Action::Delegate { .. } => matches!(backend, BackendId::Pi | BackendId::Codex),
        Action::DecideApproval { .. } => matches!(
            backend,
            BackendId::Pi
                | BackendId::Codex
                | BackendId::Antigravity
                | BackendId::Claude
                | BackendId::Cursor
        ),
        Action::CancelChild { .. } | Action::RespondToChild { .. } => true,
        Action::AnswerQuestions { .. } | Action::CancelQuestions { .. } => {
            matches!(backend, BackendId::Pi | BackendId::Codex)
        }
        Action::AnswerConfirmation { .. } => backend == BackendId::Pi,
        Action::NativeControl { control } => {
            backend == BackendId::Pi
                || (backend == BackendId::Codex
                    && matches!(
                        control,
                        e_runtime::shared_session::NativeControl::Compact { .. }
                    ))
        }
        Action::Interrupt | Action::StopAll | Action::DismissTask { .. } => true,
        _ => false,
    }
}

pub(super) enum Operation {
    Enqueue,
    Dispatch,
    Idle,
    Handoff(Binding),
    Refresh(Binding),
    Worktree { unsettled: bool },
    AdvanceRecord,
    Control,
    Reload { unsettled: bool },
    OfferResult,
    DrainResult,
    Shutdown,
}

pub(super) struct Facts {
    backend: BackendId,
    routed: bool,
    binding: Option<Binding>,
    worker: bool,
    starting: bool,
    routing: bool,
    interrupting: bool,
    shell: bool,
    queued: bool,
    prompt: bool,
    steer: bool,
    control: bool,
    record: bool,
    mcp: bool,
    compacting: bool,
    decision: bool,
    idle: bool,
    confirmed: bool,
    worker_fence: bool,
    cleanup_unconfirmed: bool,
    collaboration: bool,
    child_decision: bool,
    delivery: bool,
    task_work: bool,
}

impl Actor {
    pub(super) fn facts(&self) -> Facts {
        Facts {
            backend: self.backend,
            routed: self.routed_backend(),
            binding: self.binding(),
            worker: self.bindings.worker().is_some(),
            starting: self.bindings.starting(),
            routing: self.bindings.switching() || self.operations.route().is_some(),
            interrupting: self.scheduler.interrupt_operation().is_some(),
            shell: self.operations.shell(),
            queued: !self.scheduler.is_empty(),
            prompt: self.scheduler.prompt().is_some(),
            steer: self.scheduler.steer().is_some(),
            control: self.operations.control().is_some() || self.native_compaction.is_some(),
            record: self.operations.record().is_some(),
            mcp: self.operations.mcp().is_some(),
            compacting: self.live.compacting(),
            decision: self.approval.is_some()
                || self.question.is_some()
                || self.history_access.reviewing(),
            idle: self.status == AgentStatus::Idle,
            confirmed: self.operations.cancellation().is_none()
                && !self.antigravity_work_unconfirmed()
                && self.log.as_ref().is_some_and(LiveTranscript::switch_ready),
            worker_fence: self.backend != BackendId::Pi || self.bindings.idle_confirmed(),
            cleanup_unconfirmed: self.bindings.cleanup_unconfirmed(),
            collaboration: self.native_children_unverified,
            child_decision: !self.tasks.decisions.is_empty(),
            delivery: self.tasks.delivering(),
            task_work: self.tasks.holds_shutdown(),
        }
    }
}

impl Facts {
    fn native_idle(&self) -> Eligible {
        self.interactive_barriers()?;
        if !self.idle {
            return Err(Hold::Input);
        }
        if !self.worker_fence {
            return Err(Hold::Unconfirmed);
        }
        Ok(())
    }

    fn barriers(&self) -> Eligible {
        if self.control {
            return Err(Hold::Control);
        }
        if self.mcp {
            return Err(Hold::Mcp);
        }
        if self.record {
            return Err(Hold::Record);
        }
        if self.prompt || self.steer {
            return Err(Hold::Input);
        }
        Ok(())
    }

    fn interactive_barriers(&self) -> Eligible {
        if self.compacting {
            return Err(Hold::Compaction);
        }
        if self.decision {
            return Err(Hold::Decision);
        }
        Ok(())
    }

    fn settled(&self) -> Eligible {
        self.barriers()?;
        self.native_idle()?;
        if !self.confirmed {
            return Err(Hold::Unconfirmed);
        }
        Ok(())
    }

    fn settled_source(&self) -> Eligible {
        self.settled()?;
        if self.shell {
            return Err(Hold::Shell);
        }
        if self.collaboration {
            return Err(Hold::Collaboration);
        }
        if self.child_decision {
            return Err(Hold::ChildDecision);
        }
        if self.delivery {
            return Err(Hold::Delivery);
        }
        Ok(())
    }

    pub(super) fn check(&self, operation: Operation) -> Eligible {
        use Operation::*;
        if self.cleanup_unconfirmed {
            return Err(Hold::Cleanup);
        }
        match operation {
            Enqueue if self.shell => Err(Hold::Shell),
            Enqueue => Ok(()),
            Idle => self.settled(),
            // A running binding can still qualify for steering or an owned interrupt.
            Dispatch => {
                self.check(Enqueue)?;
                if self.starting {
                    return Err(Hold::Startup);
                }
                if self.routing {
                    return Err(Hold::Route);
                }
                if self.delivery {
                    return Err(Hold::Delivery);
                }
                self.barriers()?;
                self.interactive_barriers()
            }
            Handoff(source) | Refresh(source) => {
                if self.binding != Some(source) {
                    return Err(Hold::Stale);
                }
                if !self.routed && matches!(operation, Handoff(_)) {
                    return Err(Hold::Unsupported);
                }
                self.settled_source()
            }
            Worktree { unsettled } => {
                self.check(Enqueue)?;
                if self.starting || self.prompt || self.queued {
                    return Err(Hold::Queue);
                }
                if unsettled {
                    return Err(Hold::Workspace);
                }
                if self.worker {
                    self.check(Control)?;
                }
                Ok(())
            }
            Control | Reload { .. } => {
                if self.backend == BackendId::Dsh {
                    return Err(Hold::Unsupported);
                }
                if self.starting {
                    return Err(Hold::Startup);
                }
                if self.queued {
                    return Err(Hold::Queue);
                }
                self.settled_source()?;
                if matches!(operation, Reload { unsettled: true }) {
                    return Err(Hold::Tasks);
                }
                Ok(())
            }
            AdvanceRecord => {
                if self.backend != BackendId::Pi {
                    return Err(Hold::Unsupported);
                }
                if !self.record || self.binding.is_none() {
                    return Err(Hold::Stale);
                }
                self.native_idle()
            }
            OfferResult | DrainResult => {
                if self.delivery {
                    return Err(Hold::Delivery);
                }
                if self.routing || self.interrupting {
                    return Err(Hold::Route);
                }
                self.settled()?;
                if self.queued && matches!(operation, OfferResult) {
                    return Err(Hold::Queue);
                }
                Ok(())
            }
            Shutdown => {
                if self.starting {
                    return Err(Hold::Startup);
                }
                if self.routing {
                    return Err(Hold::Route);
                }
                if self.queued {
                    return Err(Hold::Queue);
                }
                if self.shell {
                    return Err(Hold::Shell);
                }
                if self.delivery {
                    return Err(Hold::Delivery);
                }
                if self.task_work {
                    return Err(Hold::Tasks);
                }
                if self.worker {
                    self.settled_source()?;
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests;
