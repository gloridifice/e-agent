use super::*;
use crate::backends::codex::CodexPermissions;
use e_runtime::operation::Revoker;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
};

static SESSIONS: LazyLock<Mutex<HashMap<String, Weak<Policy>>>> = LazyLock::new(Default::default);
// Serialize registration with preference edits, never with writer commitment.
static EDIT: Mutex<()> = Mutex::new(());

pub(crate) struct Policy {
    level: CodexPermissions,
    automatic: Mutex<Vec<Weak<Revoker>>>,
}

impl Policy {
    pub(crate) fn session(id: &str) -> Arc<Self> {
        let _edit = EDIT.lock().expect("permission edit");
        let mut sessions = SESSIONS.lock().expect("permission owners");
        sessions.retain(|_, s| s.strong_count() != 0);
        if let Some(active) = sessions.get(id).and_then(Weak::upgrade) {
            return active;
        }
        drop(sessions);
        let policy = Arc::new(Self {
            level: CodexPermissions::new(current(id).effective()),
            automatic: Mutex::default(),
        });
        SESSIONS
            .lock()
            .expect("permission owners")
            .insert(id.to_owned(), Arc::downgrade(&policy));
        policy
    }

    pub(crate) fn snapshot(&self) -> CodexPermissions {
        self.level.clone()
    }
    pub(crate) fn broker(&self) -> Broker {
        Broker(self.level.level())
    }

    pub(crate) fn authorize(
        &self,
        revoke: &Arc<Revoker>,
        operation: Option<&ToolOperation>,
        decision: ApprovalDecision,
    ) -> bool {
        let mut pending = self.automatic.lock().expect("automatic decisions");
        pending.retain(|r| r.strong_count() != 0);
        if self.broker().decide(operation) != Ok(decision) {
            return false;
        }
        pending.push(Arc::downgrade(revoke));
        true
    }

    fn publish(&self, next: Level) {
        let mut pending = self.automatic.lock().expect("automatic decisions");
        if next != self.level.level() {
            for token in pending.drain(..).filter_map(|w| w.upgrade()) {
                token.revoke();
            }
            self.level.set(next);
        }
    }
}

pub(super) fn edit(session: Option<&str>, level: Option<Level>) -> Result<()> {
    let _edit = EDIT.lock().expect("permission edit");
    save_at(&path()?, session, level)?;
    let active: Vec<_> = SESSIONS
        .lock()
        .expect("permission owners")
        .iter()
        .filter_map(|(id, s)| Some((id.clone(), s.upgrade()?)))
        .collect();
    for (id, policy) in active {
        policy.publish(current(&id).effective());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use e_runtime::{
        operation::{Attempt, DecisionKey, Scope},
        Binding, OperationId,
    };
    #[test]
    fn downgrade_fences_an_issued_grant_even_after_reupgrade() {
        let policy = Policy {
            level: CodexPermissions::new(Level::Full),
            automatic: Mutex::default(),
        };
        let key = Attempt {
            binding: Binding {
                instance: 1,
                epoch: 3,
            },
            operation: OperationId(7),
            run: None,
        };
        let (revoke, mut grant) = Revoker::issue(
            key.binding,
            key.operation,
            Scope::Decision(DecisionKey::background_tool(key.binding, "tool".into())),
        );
        let revoke = Arc::new(revoke);
        let opaque = Some(&ToolOperation::CurrentRequestOnly);
        assert!(policy.authorize(&revoke, opaque, ApprovalDecision::Approve));
        let launch = policy.snapshot();
        policy.publish(Level::Manual);
        assert_eq!(launch.level(), Level::Manual);
        assert!(!policy.authorize(&revoke, opaque, ApprovalDecision::Approve));
        policy.publish(Level::Full);
        assert!(!grant.commit(key));
    }
}
