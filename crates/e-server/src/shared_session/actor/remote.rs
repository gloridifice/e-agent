use super::*;
use e_runtime::{
    shared_session::{ChildResponse, ChildReview},
    ApprovalScope,
};

impl Actor {
    #[cfg(feature = "lan")]
    pub(super) async fn remote_resources(
        &mut self,
        client: u64,
        upload: Option<(u64, u64, Option<Binding>)>,
    ) -> anyhow::Result<ResourceAccess> {
        let scope = self.subscriptions.scope(client).context("not subscribed")?;
        ensure!(
            self.subscriptions
                .permits_content(client, upload.map(|u| u.0))
                && scope.workspace == self.cwd,
            "stale subscription"
        );
        if let Some((_, generation, binding)) = upload {
            ensure!(
                self.subscriptions.owns_live(client, generation) && self.binding() == binding,
                "stale controller"
            );
        }
        scope.check(Some(self.id.as_str())).await?;
        if upload.is_some() {
            self.reserve_lease().await?;
        }
        Ok(ResourceAccess {
            lease: self.lease.clone().context("missing resource owner")?,
            store: self.resources.clone(),
        })
    }

    pub(super) fn permits_remote(&self, action: &Action) -> bool {
        match action {
            Action::Submit { .. }
            | Action::ConfirmRecovery { .. }
            | Action::Interrupt
            | Action::StopAll
            | Action::AnswerQuestions { .. }
            | Action::CancelQuestions { .. } => true,
            Action::EditQueuedPrompt { submission, .. }
            | Action::CancelQueuedPrompt { submission } => self.scheduler.ordinary(*submission),
            Action::DecideApproval { key, .. } => {
                let Some(AgentEvent::Interaction(InteractionEvent::Approval {
                    review: Some(review),
                    ..
                })) = self.live.pending_approval()
                else {
                    return false;
                };
                !key.request_id.starts_with(HISTORY_REVIEW_PREFIX)
                    && review.key == *key
                    && review.scope == ApprovalScope::Once
            }
            Action::RespondToChild { task, response } => match response {
                ChildResponse::Approval { key, .. } => self.tasks.decisions.iter().any(|child| {
                    let ChildReview::Approval { review, .. } = &child.review else {
                        return false;
                    };
                    child.task == *task && review.key == *key && review.scope == ApprovalScope::Once
                }),
                ChildResponse::Answers { .. } | ChildResponse::CancelQuestions { .. } => true,
            },
            _ => false,
        }
    }
}
