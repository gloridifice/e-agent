use super::*;
use crate::{delegation::Request as BridgeRequest, shared_session::local_frontend::LocalFrontend};

const RECONNECT: Duration = Duration::from_secs(5);
const CALL_WAIT: Duration = Duration::from_secs(2);

pub(in crate::shared_session::actor) struct Controller {
    generation: u64,
    attempt: Option<e_runtime::operation::Attempt>,
    frontend: e_runtime::prompt::Frontend,
    pid: Option<u32>,
    identity: [u8; 16],
}

impl Controller {
    fn continues(&self, frontend: &LocalFrontend) -> bool {
        frontend.pid == self.pid
            && frontend.registration.kind == self.frontend
            && frontend.continuity.as_ref().is_some_and(|link| {
                link.previous == Some(self.identity) && link.current != self.identity
            })
    }
}

pub(super) enum Authority {
    Live(watch::Sender<()>),
    Suspended(Controller, Instant),
}

pub(super) struct Pending {
    binding: Binding,
    operation: OperationId,
    issued: Instant,
    request: BridgeRequest,
}

#[derive(Clone, Copy)]
enum Hold {
    Binding,
    Retired,
    Revoked,
    Admission,
    Reconnecting,
    Uncontrolled,
    Stopping,
    Decision,
    Busy,
    Concurrent,
}

impl Hold {
    fn recoverable(self) -> bool {
        matches!(
            self,
            Self::Admission | Self::Reconnecting | Self::Busy | Self::Decision
        )
    }

    fn reason(self) -> (&'static str, &'static str) {
        match self {
            Self::Binding => (
                "bot_binding_inactive",
                "The original binding or native session is no longer active",
            ),
            Self::Retired => (
                "bot_turn_retired",
                "The original Bot operation is no longer active",
            ),
            Self::Revoked => (
                "bot_grant_revoked",
                "Bot control changed or the grant was revoked",
            ),
            Self::Admission => (
                "bot_admission_pending",
                "Native input admission is still pending",
            ),
            Self::Reconnecting => (
                "bot_reconnecting",
                "Waiting for the original local controller",
            ),
            Self::Uncontrolled => (
                "bot_no_controller",
                "A live local Bot controller is required",
            ),
            Self::Stopping => ("bot_stopping", "The Bot operation is stopping"),
            Self::Decision => ("bot_decision_pending", "A controller decision is pending"),
            Self::Busy => (
                "bot_operation_busy",
                "A conflicting operation is in progress",
            ),
            Self::Concurrent => (
                "bot_call_pending",
                "Another Bot call is awaiting authorization",
            ),
        }
    }
}

impl Actor {
    pub(super) fn bot_diagnostic(&self, reason: &'static str) {
        let Some(registry) = self.registry.upgrade() else {
            return;
        };
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let op = self.scheduler.foreground().map_or(0, |a| a.operation.0);
        registry.log_bot_gate(format!(
            "{timestamp} actor={} backend={} generation={} epoch={} operation={op} admitted={} reason={reason}\n",
            self.instance, self.backend.name(), self.subscriptions.generation(), self.epoch,
            self.log.as_ref().is_some_and(|log| log.admitted())
        ));
    }

    pub(super) fn log_bot_refusal(&self, error: &anyhow::Error) {
        // Only literal guard reasons may enter the log. Dynamic errors can contain user data.
        let reason = error
            .downcast_ref::<&'static str>()
            .copied()
            .filter(|s| {
                s.starts_with("Assignment ")
                    || s.starts_with("Wait for assignment ")
                    || s.starts_with("Repeated or excessive Bot operation")
                    || s.starts_with("Unconfirmed assignment")
                    || s.starts_with("Stale or uncertain assignment")
            })
            .unwrap_or("bot_request_refused");
        self.bot_diagnostic(reason);
    }

    pub(super) fn check_bot_observation(&self) -> anyhow::Result<()> {
        self.qualify_bot_turn().map_err(|reason| {
            let (code, detail) = reason.reason();
            self.bot_diagnostic(code);
            anyhow::anyhow!("{code}: {detail}")
        })
    }

    pub(in crate::shared_session::actor) fn bot_controller(&self) -> Option<Controller> {
        self.bot.as_ref()?.turn.as_ref()?;
        let (client, generation) = self.subscriptions.owner()?;
        let local = self.subscriptions.local_frontend(client)?;
        Some(Controller {
            generation,
            attempt: self.scheduler.foreground(),
            frontend: local.registration.kind,
            pid: local.pid,
            identity: local.continuity.as_ref()?.current,
        })
    }

    pub(in crate::shared_session::actor) fn bot_controller_changed(
        &mut self,
        old: Option<Controller>,
    ) {
        let loss = self.subscriptions.take_controller_loss();
        let Some(bot) = self.bot.as_mut() else { return };
        bot.managed.clear();
        bot.blocked = None;
        bot.dirty = true;
        let Some(turn) = &mut bot.turn else { return };
        let generation = self.subscriptions.generation();
        // Losing control drops every outstanding grant immediately. Only the operation
        // and its spent call IDs can cross the disconnect, never the grant channel.
        if let Some(old) = old {
            let delta = generation.checked_sub(old.generation);
            if matches!(
                (&turn.authority, delta, self.subscriptions.owner()),
                (Authority::Live(_), Some(1), None) | (Authority::Live(_), Some(2), Some(_))
            ) {
                turn.authority = Authority::Suspended(old, Instant::now() + RECONNECT);
                self.bot_diagnostic(loss.unwrap_or("controller_disconnected"));
                return;
            }
        } else if matches!(&turn.authority, Authority::Suspended(_, _))
            && self.subscriptions.owner().is_some()
        {
            // Only successful automatic registration can complete this transition.
            return;
        }
        self.invalidate_bot_grants("controller_changed");
    }

    pub(in crate::shared_session::actor) fn returning_bot_controller(
        &self,
        frontend: &LocalFrontend,
    ) -> bool {
        let Some(turn) = self.bot.as_ref().and_then(|b| b.turn.as_ref()) else {
            return false;
        };
        match &turn.authority {
            Authority::Suspended(old, until) => {
                Instant::now() < *until
                    && old.generation.checked_add(1) == Some(self.subscriptions.generation())
                    && old.continues(frontend)
            }
            Authority::Live(_) => {
                self.subscriptions.live_owner().is_none()
                    && self
                        .bot_controller()
                        .is_some_and(|old| old.continues(frontend))
            }
        }
    }

    pub(in crate::shared_session::actor) fn revalidate_bot_controller(&mut self, client: u64) {
        let Some(turn) = self.bot.as_ref().and_then(|b| b.turn.as_ref()) else {
            return;
        };
        let Authority::Suspended(old, deadline) = &turn.authority else {
            return;
        };
        let matches = Instant::now() < *deadline
            && old.generation.checked_add(2) == Some(self.subscriptions.generation())
            && self.local_controller()
            && self
                .subscriptions
                .local_frontend(client)
                .is_some_and(|f| old.continues(f))
            && self.binding() == Some(turn.binding)
            && old
                .attempt
                .is_none_or(|a| self.scheduler.foreground() == Some(a))
            && self.stop_attempt.is_none()
            && self.operations.cancellation().is_none()
            && self
                .log
                .as_ref()
                .is_some_and(|log| log.owns(Some(turn.operation)))
            && self
                .scheduler
                .foreground()
                .is_none_or(|a| a.operation == turn.operation && a.binding == turn.binding);
        if matches {
            let turn = self.bot.as_mut().unwrap().turn.as_mut().unwrap();
            turn.authority = Authority::Live(watch::channel(()).0);
            self.bot_diagnostic("revalidated");
        } else {
            self.invalidate_bot_grants("controller_resume_refused");
        }
    }

    fn qualify_bot_turn(&self) -> Result<(), Hold> {
        if self.stop_attempt.is_some() || self.operations.cancellation().is_some() {
            return Err(Hold::Stopping);
        }
        let Some(turn) = self.bot.as_ref().and_then(|b| b.turn.as_ref()) else {
            return Err(if self.log.as_ref().is_some_and(|log| log.admitted()) {
                Hold::Revoked
            } else {
                Hold::Retired
            });
        };
        let log = self.log.as_ref().ok_or(Hold::Retired)?;
        if self.binding() != Some(turn.binding) || !log.owns(Some(turn.operation)) {
            return Err(Hold::Retired);
        }
        if let Authority::Suspended(_, deadline) = &turn.authority {
            return Err(if Instant::now() < *deadline {
                Hold::Reconnecting
            } else {
                Hold::Revoked
            });
        }
        if !self.local_controller() {
            return Err(if self.bot_controller().is_some() {
                Hold::Reconnecting
            } else {
                Hold::Uncontrolled
            });
        }
        if self.scheduler.foreground().is_some_and(|a| {
            a.operation != turn.operation || a.binding != turn.binding || a.run.is_none()
        }) {
            return Err(Hold::Retired);
        }
        // The bridge can beat even PromptDispatched. The exact owned input is
        // sufficient to wait, never to admit the call.
        if !log.admitted() {
            return Err(Hold::Admission);
        }
        if self.scheduler.foreground().is_none() {
            return Err(Hold::Retired);
        }
        if self.review.is_some()
            || self.approval.is_some()
            || self.question.is_some()
            || self.history_access.reviewing()
        {
            return Err(Hold::Decision);
        }
        if self.operations.busy()
            || self.operations.shell()
            || (self.tasks.delivering() && !self.tasks.watch_callback())
        {
            return Err(Hold::Busy);
        }
        Ok(())
    }

    pub(in crate::shared_session::actor) fn bot_turn(&self) -> bool {
        self.qualify_bot_turn().is_ok()
    }

    pub(in crate::shared_session::actor) fn bot_deadline(&self) -> Option<Instant> {
        self.bot
            .as_ref()?
            .pending
            .as_ref()
            .map(|p| p.issued + CALL_WAIT)
    }

    fn reject_bot_call(&self, request: BridgeRequest, reason: Hold) {
        let (code, detail) = reason.reason();
        self.bot_diagnostic(code);
        let _ = request.reply.send(Response::error(
            403,
            format!("{code}: {detail}. Not submitted; do not replay or launch a replacement."),
        ));
    }

    pub(in crate::shared_session::actor) fn reject_inactive_bot(&self, request: BridgeRequest) {
        let reason = if self.operations.cancellation().is_some() || self.stop_attempt.is_some() {
            Hold::Stopping
        } else {
            Hold::Binding
        };
        self.reject_bot_call(request, reason);
    }

    pub(in crate::shared_session::actor) fn defer_bot_call(
        &mut self,
        binding: Binding,
        issued: Instant,
        request: BridgeRequest,
    ) {
        let reason = self.qualify_bot_turn().err().unwrap_or(Hold::Retired);
        if reason.recoverable() && issued.elapsed() < CALL_WAIT {
            let bot = self.bot.as_mut().unwrap();
            if bot.pending.is_some() {
                return self.reject_bot_call(request, Hold::Concurrent);
            }
            let operation = bot.turn.as_ref().unwrap().operation;
            bot.pending = Some(Pending {
                binding,
                operation,
                issued,
                request,
            });
            self.bot_diagnostic(reason.reason().0);
        } else {
            self.reject_bot_call(request, reason);
        }
    }

    pub(in crate::shared_session::actor) async fn advance_bot_call(&mut self) {
        let Some(pending) = self.bot.as_mut().and_then(|bot| bot.pending.take()) else {
            return;
        };
        if pending.request.reply.is_closed() {
            return;
        }
        let same = self
            .bot
            .as_ref()
            .and_then(|b| b.turn.as_ref())
            .is_some_and(|turn| {
                turn.binding == pending.binding && turn.operation == pending.operation
            });
        if !same {
            return self.reject_bot_call(pending.request, Hold::Revoked);
        }
        match self.qualify_bot_turn() {
            Err(reason) if reason.recoverable() && pending.issued.elapsed() < CALL_WAIT => {
                self.bot.as_mut().unwrap().pending = Some(pending);
            }
            Err(reason) => self.reject_bot_call(pending.request, reason),
            Ok(()) if pending.issued.elapsed() >= CALL_WAIT => {
                self.reject_bot_call(pending.request, Hold::Busy)
            }
            Ok(()) => {
                self.bot_diagnostic("ready");
                self.bridge_request_at(pending.binding, pending.request, pending.issued)
                    .await;
            }
        }
    }
}
