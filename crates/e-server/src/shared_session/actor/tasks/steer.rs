use super::*;
use e_runtime::operation::Attempt;

pub(super) type Pending = Box<dyn Offer>;
pub(super) trait Offer: Send + Sync + 'static {
    fn watch(&self) -> bool;
    fn attempt(&self) -> Option<Attempt> {
        None
    }
    fn dispatch(self: Box<Self>, _: Attempt) -> Pending {
        unreachable!("callback already sent")
    }
    fn retire(self: Box<Self>) -> Pending;
    fn take(self: Box<Self>) -> NativeDelivery;
}
pub(super) struct Reserved(pub NativeDelivery);
struct Sent {
    delivery: NativeDelivery,
    key: Attempt,
}
struct Retired(NativeDelivery);
impl Offer for Reserved {
    fn watch(&self) -> bool {
        self.0.watch()
    }
    fn dispatch(mut self: Box<Self>, key: Attempt) -> Pending {
        self.0.dispatched(key.operation);
        Box::new(Sent {
            delivery: self.0,
            key,
        })
    }
    fn retire(self: Box<Self>) -> Pending {
        Box::new(Retired(self.0))
    }
    fn take(self: Box<Self>) -> NativeDelivery {
        self.0
    }
}
impl Offer for Sent {
    fn watch(&self) -> bool {
        self.delivery.watch()
    }
    fn attempt(&self) -> Option<Attempt> {
        Some(self.key)
    }
    fn retire(self: Box<Self>) -> Pending {
        Box::new(Retired(self.delivery))
    }
    fn take(self: Box<Self>) -> NativeDelivery {
        self.delivery
    }
}
impl Offer for Retired {
    fn watch(&self) -> bool {
        self.0.watch()
    }
    fn retire(self: Box<Self>) -> Pending {
        self
    }
    fn take(self: Box<Self>) -> NativeDelivery {
        self.0
    }
}
impl Tasks {
    pub(in crate::shared_session::actor) fn callback_attempt(&self) -> Option<Attempt> {
        self.pending_steer.as_ref()?.attempt()
    }
    pub(in crate::shared_session::actor) fn retire_attempt(&mut self) {
        self.pending_steer = self.pending_steer.take().map(|p| p.retire());
    }
    pub(super) fn take_steer(&mut self) -> Option<NativeDelivery> {
        self.pending_steer.take().map(|p| p.take())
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
                let reserved = self.tasks.pending_steer.take().expect("reserved steer");
                self.tasks.pending_steer = Some(reserved.dispatch(key));
            }
        }
    }
}
