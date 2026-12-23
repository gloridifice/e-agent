use super::*;
use crate::backends::codex::CodexPermissions;
use e_runtime::operation::Revoker;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
};

#[derive(Default)]
struct Sessions {
    revision: u64,
    policies: HashMap<String, Weak<Policy>>,
}
static SESSIONS: LazyLock<Mutex<Sessions>> = LazyLock::new(Default::default);

pub(crate) struct Policy {
    level: CodexPermissions,
    automatic: Mutex<Vec<Weak<Revoker>>>,
}

impl Policy {
    pub(crate) fn session(id: &str) -> Arc<Self> {
        loop {
            let revision = {
                let sessions = SESSIONS.lock().expect("permission owners");
                if let Some(active) = sessions.policies.get(id).and_then(Weak::upgrade) {
                    return active;
                }
                sessions.revision
            };
            let level = current(id).effective();
            let mut sessions = SESSIONS.lock().expect("permission owners");
            if sessions.revision != revision {
                continue;
            }
            sessions.policies.retain(|_, s| s.strong_count() != 0);
            if let Some(active) = sessions.policies.get(id).and_then(Weak::upgrade) {
                return active;
            }
            let policy = Arc::new(Self {
                level: CodexPermissions::new(level),
                automatic: Mutex::default(),
            });
            sessions
                .policies
                .insert(id.to_owned(), Arc::downgrade(&policy));
            return policy;
        }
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
    let path = path()?;
    save_at(&path, session, level)?;
    loop {
        let revision = SESSIONS.lock().expect("permission owners").revision;
        let settings = read(&path, "").ok();
        let mut sessions = SESSIONS.lock().expect("permission owners");
        if sessions.revision != revision {
            continue;
        }
        sessions.revision += 1;
        for (id, policy) in &sessions.policies {
            let Some(policy) = policy.upgrade() else {
                continue;
            };
            let next = settings.as_ref().map_or(Level::Manual, |(doc, defaults)| {
                doc.get("permissions")
                    .and_then(|p| p.get("sessions"))
                    .and_then(|s| s.get(id))
                    .and_then(|v| super::level(v).ok())
                    .unwrap_or(defaults.global)
            });
            policy.publish(next);
        }
        return Ok(());
    }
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
