use anyhow::{ensure, Context};
use e_runtime::shared_session::{BranchContinuation, BranchPoint};

use crate::storage::ConversationId;

use super::{Actor, BackendId, BranchLaunch, Route, ServerMessage};

impl Actor {
    pub(super) async fn branch_choices(&self, id: u64) -> anyhow::Result<ServerMessage> {
        let choices = self
            .lease
            .as_ref()
            .context("There is no saved conversation to branch")?
            .branch_choices()
            .await?;
        ensure!(!choices.is_empty(), "No saved user messages to fork");
        Ok(ServerMessage::BranchChoices { id, choices })
    }

    pub(super) async fn branch(
        &mut self,
        id: u64,
        point: BranchPoint,
    ) -> anyhow::Result<ServerMessage> {
        let lease = self
            .lease
            .as_ref()
            .context("There is no saved conversation to branch")?;
        let registry = self
            .registry
            .upgrade()
            .context("Session service is stopping")?;
        let conversation = ConversationId::random()?;
        let continuation = match self.backend {
            BackendId::Dsh if self.routed_backend() => BranchContinuation::HistoryHandoff,
            BackendId::Dsh if self.dsh.is_some() => BranchContinuation::FreshWithoutHistory,
            BackendId::Dsh => BranchContinuation::HistoryOnly,
            _ => BranchContinuation::HistoryHandoff,
        };
        let route = serde_json::to_string(&Route {
            backend: self.backend,
            model: self.send_model.clone(),
        })?;
        let editor = lease
            .branch_history(conversation.clone(), point, route)
            .await?;
        if self.executable.is_some() || self.dsh.is_some() || self.pi_approval.is_some() {
            registry.start_branch(
                conversation.clone(),
                BranchLaunch {
                    pi_approval: self.pi_approval.clone(),
                    executable: self.executable.clone(),
                    dsh: self.dsh.clone(),
                },
            )?;
        }
        Ok(ServerMessage::Branched {
            id,
            conversation: conversation.as_str().into(),
            editor,
            continuation,
        })
    }
}
