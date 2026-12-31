use super::*;
use e_runtime::operation::Attempt;

impl Tasks {
    pub(in crate::shared_session::actor) fn callback_attempt(&self) -> Option<Attempt> {
        self.pending_steer.as_ref()?.attempt()
    }
    pub(in crate::shared_session::actor) fn retire_attempt(&mut self) {
        if let Some(pending) = &mut self.pending_steer {
            pending.retire_attempt();
        }
    }
}
impl Actor {
    pub(in crate::shared_session::actor) fn steering_in_flight(&self) -> bool {
        self.scheduler.steer().is_some() || self.tasks.callback_attempt().is_some()
    }
    pub(super) fn callback_sent(&mut self, mode: Delivery, operation: OperationId) {
        match mode {
            Delivery::Input => self
                .tasks
                .delivery
                .as_mut()
                .expect("reserved delivery")
                .dispatched(operation),
            Delivery::Steer => {
                let key = self.scheduler.steering_callback(operation);
                self.tasks
                    .pending_steer
                    .as_mut()
                    .expect("reserved steer")
                    .steer_dispatched(key);
            }
        }
    }
}
