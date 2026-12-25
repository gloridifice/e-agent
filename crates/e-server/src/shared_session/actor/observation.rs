use super::*;
use serde_json::{json, Value};

impl Actor {
    pub(super) fn observation(&self) -> Value {
        let status = match &self.status {
            AgentStatus::Custom(text) => AgentStatus::Custom(text.chars().take(160).collect()),
            status => status.clone(),
        };
        let recovery = match self.recovery_state() {
            e_runtime::shared_session::RecoveryState::Ready => "ready",
            e_runtime::shared_session::RecoveryState::FreshSend => "fresh_send",
            e_runtime::shared_session::RecoveryState::NeedsEnd => "needs_end",
            e_runtime::shared_session::RecoveryState::CleanupUnconfirmed => "cleanup_unconfirmed",
        };
        let sampled_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        json!({
            "backend": self.backend.name(),
            "status": status,
            "awaiting_approval": self.approval.is_some() || self.history_access.reviewing(),
            "awaiting_input": self.question.is_some() || self.follow_up_question.is_some(),
            "awaiting_child_decision": !self.tasks.decisions.is_empty(),
            "main_run": self.scheduler.foreground.is_some(),
            "background_work": self.tasks.holds_shutdown(),
            "recovery": recovery,
            "compacting": self.live.compacting(),
            "settlement_unconfirmed": self.live.settlement_unconfirmed(),
            "pending_submissions": self.scheduler.pending_count(),
            "active_tools": self.live.observed_tools(),
            "sampled_unix_ms": sampled_unix_ms,
        })
    }

    pub(super) async fn observe_session(&self, id: ConversationId) -> anyhow::Result<Value> {
        let inspection = crate::storage::Inspection::new(Some(self.store.root.clone()));
        let mut saved = inspection.session_info(id.clone()).await?;
        let live = self.registry.upgrade().and_then(|registry| {
            let sessions = registry.sessions.lock().unwrap();
            let session = sessions.entries.get(&id).filter(|s| !s.finished())?;
            Some(session.presence.clone())
        });
        let live = if id == self.id {
            Some(self.observation())
        } else {
            match live {
                Some(presence) => presence.observed().await,
                None => None,
            }
        };
        saved["live"] = live.unwrap_or_else(|| json!({"status": "unknown"}));
        Ok(saved)
    }
}
