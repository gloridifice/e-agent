use anyhow::{ensure, Context};
use e_runtime::shared_session::{BranchContinuation, BranchPoint};

use crate::storage::ConversationId;

use super::{Actor, BranchLaunch, Route, ServerMessage};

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
        let continuation = BranchContinuation::HistoryHandoff;
        let route = serde_json::to_string(&Route {
            backend: self.backend,
            model: self.send_model.clone(),
        })?;
        let editor = lease
            .branch_history(conversation.clone(), point, route)
            .await?;
        registry.catalog_changed(&self.cwd);
        if self.executable.is_some() || self.pi_approval.is_some() {
            registry.start_branch(
                conversation.clone(),
                BranchLaunch {
                    pi_approval: self.pi_approval.clone(),
                    executable: self.executable.clone(),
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
