use std::fmt;

use e_runtime::{agent::AgentStatus, BackendId, Binding};

use super::{Actor, LiveTranscript, SubmissionPhase};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Hold {
    Unsupported,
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

pub(super) enum Operation {
    Enqueue,
    Dispatch,
    SteerAfterCallback,
    Idle,
    Handoff(Binding),
    Refresh(Binding),
    Worktree { unsettled: bool },
    AdvanceRecord,
    Control,
    LocalCompact,
    Reload { unsettled: bool },
    OfferResult,
    DrainResult,
    Shutdown,
}

pub(super) struct Facts {
    backend: BackendId,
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
    link_held: bool,
    cleanup_unconfirmed: bool,
    collaboration: bool,
    child_decision: bool,
    delivery: bool,
    task_work: bool,
}

impl Actor {
    pub(super) fn activity(&self) -> e_runtime::session_activity::Activity {
        use e_runtime::{
            bot::TaskState, session_activity::Activity, shared_session::RecoveryState,
        };
        let facts = self.facts();
        if facts.decision || facts.child_decision || self.workspace_trust.is_some() {
            Activity::Blocked
        } else if self.recovery_state() != RecoveryState::Ready {
            Activity::Failed
        } else if self.status == AgentStatus::Waiting {
            Activity::Blocked
        } else if self.scheduler.foreground().is_some()
            || facts.starting
            || facts.routing
            || facts.compacting
            || facts.record
            || facts.control
            || facts.interrupting
            || !matches!(self.status, AgentStatus::Idle | AgentStatus::Error)
        {
            Activity::Working
        } else if self.status == AgentStatus::Error
            || self.scheduler.head().is_some_and(|s| {
                matches!(
                    s.phase,
                    SubmissionPhase::Failed | SubmissionPhase::Uncertain
                )
            })
        {
            Activity::Failed
        } else if facts.queued {
            Activity::Working
        } else if facts.task_work {
            Activity::Background
        } else if matches!(
            self.last_assignment,
            Some((_, TaskState::Failed | TaskState::Uncertain))
        ) || self
            .log
            .as_ref()
            .is_some_and(LiveTranscript::last_run_failed)
        {
            Activity::Failed
        } else {
            Activity::Idle
        }
    }

    pub(super) fn facts(&self) -> Facts {
        Facts {
            backend: self.backend,
            binding: self.binding(),
            worker: self.bindings.worker().is_some(),
            starting: self.bindings.starting(),
            routing: self.bindings.switching() || self.operations.route().is_some(),
            interrupting: self.scheduler.interrupt_operation().is_some(),
            shell: self.operations.shell(),
            queued: !self.scheduler.is_empty(),
            prompt: self.scheduler.prompt().is_some(),
            steer: self.scheduler.steer().is_some()
                || self
                    .log
                    .as_ref()
                    .is_some_and(LiveTranscript::steer_write_pending),
            control: self.operations.control().is_some() || self.native_compaction.is_some(),
            record: self.operations.record().is_some(),
            mcp: self.operations.mcp().is_some(),
            compacting: self.live.compacting(),
            decision: self.review.is_some()
                || self.approval.is_some()
                || self.question.is_some()
                || self.follow_up_question.is_some()
                || self.history_access.reviewing(),
            idle: self.status == AgentStatus::Idle,
            confirmed: self.scheduler.foreground().is_none()
                && self.stop_attempt.is_none()
                && self.operations.cancellation().is_none()
                && !self.antigravity_work_unconfirmed()
                && self.log.as_ref().is_some_and(LiveTranscript::switch_ready),
            worker_fence: self.backend != BackendId::Pi || self.bindings.idle_confirmed(),
            link_held: self.bindings.link_held(),
            cleanup_unconfirmed: self.bindings.cleanup_unconfirmed(),
            collaboration: self.native_children_unverified,
            child_decision: !self.tasks.decisions.is_empty(),
            delivery: self.tasks.delivering(),
            task_work: self
                .tasks
                .holds_shutdown(self.local_controller(), self.scheduler.awaiting_user()),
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
        if self.link_held && !matches!(operation, Enqueue) {
            return Err(Hold::Unconfirmed);
        }
        match operation {
            Enqueue if self.shell => Err(Hold::Shell),
            Enqueue => Ok(()),
            Idle => self.settled(),
            // A running binding can still qualify for steering or an owned interrupt.
            Dispatch | SteerAfterCallback => {
                self.check(Enqueue)?;
                if self.starting {
                    return Err(Hold::Startup);
                }
                if self.routing {
                    return Err(Hold::Route);
                }
                if self.delivery && !matches!(operation, SteerAfterCallback) {
                    return Err(Hold::Delivery);
                }
                self.barriers()?;
                self.interactive_barriers()
            }
            Handoff(source) | Refresh(source) => {
                if self.binding != Some(source) {
                    return Err(Hold::Stale);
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
            Control | LocalCompact | Reload { .. } => {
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
