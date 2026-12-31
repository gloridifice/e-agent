use super::*;

pub(super) struct Detached(pub Intent);
struct Starting {
    pending: Preparation,
    intent: Intent,
}
pub(super) struct Active {
    pub worker: RuntimeHandle,
    pub reader: Box<observer::Reader>,
    pub idle: Option<watch::Receiver<bool>>,
    pub candidate: Option<Box<Candidate>>,
}

pub(super) type State = Box<dyn BindingState>;
pub(super) trait BindingState: Send + Sync + 'static {
    fn intent(&self) -> Intent {
        Intent::Normal
    }
    fn confirm_send(&mut self, _: &mut Recovery) {}
    fn start(&self, _: Preparation) -> State {
        unreachable!("binding already started")
    }
    fn prepare_switch(&mut self, _: Candidate) {
        unreachable!("missing source")
    }
    fn worker(&self) -> Option<&RuntimeHandle> {
        None
    }
    fn starting(&self) -> bool {
        false
    }
    fn active(&self) -> Option<&Active> {
        None
    }
    fn active_mut(&mut self) -> Option<&mut Active> {
        None
    }
    fn preparation(&mut self) -> Option<&mut Preparation> {
        None
    }
    fn take(self: Box<Self>) -> (State, Option<Preparation>);
    fn retire(self: Box<Self>) -> Option<RuntimeHandle> {
        None
    }
}
impl BindingState for Detached {
    fn intent(&self) -> Intent {
        self.0
    }
    fn confirm_send(&mut self, recovery: &mut Recovery) {
        recovery.confirm_send(&mut self.0);
    }
    fn start(&self, pending: Preparation) -> State {
        assert!(matches!(self.0, Intent::Normal | Intent::Fresh));
        Box::new(Starting {
            pending,
            intent: self.0,
        })
    }
    fn take(self: Box<Self>) -> (State, Option<Preparation>) {
        (self, None)
    }
}
impl BindingState for Starting {
    fn starting(&self) -> bool {
        true
    }
    fn worker(&self) -> Option<&RuntimeHandle> {
        Some(&self.pending.worker)
    }
    fn preparation(&mut self) -> Option<&mut Preparation> {
        Some(&mut self.pending)
    }
    fn take(self: Box<Self>) -> (State, Option<Preparation>) {
        (Box::new(Detached(self.intent)), Some(self.pending))
    }
    fn retire(self: Box<Self>) -> Option<RuntimeHandle> {
        unreachable!("preparation not taken")
    }
}
impl BindingState for Active {
    fn worker(&self) -> Option<&RuntimeHandle> {
        Some(&self.worker)
    }
    fn active(&self) -> Option<&Active> {
        Some(self)
    }
    fn active_mut(&mut self) -> Option<&mut Active> {
        Some(self)
    }
    fn preparation(&mut self) -> Option<&mut Preparation> {
        Some(&mut self.candidate.as_mut()?.pending)
    }
    fn prepare_switch(&mut self, candidate: Candidate) {
        assert!(self.candidate.is_none() && self.worker.binding() == candidate.source);
        self.candidate = Some(Box::new(candidate));
    }
    fn take(mut self: Box<Self>) -> (State, Option<Preparation>) {
        let pending = self.candidate.take().map(|c| c.pending);
        (self, pending)
    }
    fn retire(self: Box<Self>) -> Option<RuntimeHandle> {
        assert!(self.candidate.is_none());
        Some(self.worker)
    }
}
