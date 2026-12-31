use super::*;

pub(super) trait Foreground: Send + Sync + 'static {
    fn owner(&self) -> Option<Attempt> {
        None
    }
    fn reserve(&self, _: Attempt) -> Option<Box<dyn Foreground>> {
        None
    }
    fn release(&self, _: Attempt) -> Option<Box<dyn Foreground>> {
        None
    }
    fn observe(&mut self, _: Attempt, _: Condition, _: u64, _: bool) {}
    fn revisions(&self) -> &Readiness {
        static EMPTY: std::sync::LazyLock<Readiness> = std::sync::LazyLock::new(Readiness::new);
        &EMPTY
    }
}

struct Free;
struct Reserved {
    owner: Attempt,
    revisions: Readiness,
}

impl Default for Box<dyn Foreground> {
    fn default() -> Self {
        Box::new(Free)
    }
}
impl Foreground for Free {
    fn reserve(&self, owner: Attempt) -> Option<Box<dyn Foreground>> {
        owner.run?;
        Some(Box::new(Reserved {
            owner,
            revisions: Default::default(),
        }))
    }
}
impl Foreground for Reserved {
    fn owner(&self) -> Option<Attempt> {
        Some(self.owner)
    }
    fn release(&self, key: Attempt) -> Option<Box<dyn Foreground>> {
        (key == self.owner).then(Default::default)
    }
    fn revisions(&self) -> &Readiness {
        &self.revisions
    }
    fn observe(&mut self, key: Attempt, condition: Condition, revision: u64, ready: bool) {
        if self.owner == key
            && self
                .revisions
                .get(&condition)
                .is_none_or(|(old, _)| *old < revision)
        {
            self.revisions.insert(condition, (revision, ready));
        }
    }
}

impl Scheduler {
    pub fn foreground(&self) -> Option<Attempt> {
        self.run.owner()
    }
    pub fn reserve_run(&mut self, owner: Attempt) {
        if let Some(next) = self.run.reserve(owner) {
            self.change_run(next);
        }
    }
    pub fn release_run(&mut self, owner: Attempt) -> bool {
        let Some(next) = self.run.release(owner) else {
            return false;
        };
        self.change_run(next);
        true
    }
    pub fn reset_binding(&mut self) {
        self.change_run(Default::default());
    }
    fn change_run(&mut self, next: Box<dyn Foreground>) {
        self.run = next;
        self.invalidate_review();
        self.deferred = None;
        self.user_policy = Default::default();
        self.callback_policy = Default::default();
    }
    pub fn readiness(&mut self, key: Attempt, condition: Condition, revision: u64, ready: bool) {
        self.run.observe(key, condition, revision, ready);
    }
}
