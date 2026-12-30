use super::*;
use crate::remote_resources::ConversationResources;
use e_runtime::{
    shared_session::{ChildResponse, ChildReview},
    ApprovalScope,
};

#[cfg(feature = "lan")]
pub(super) struct ImageCapture {
    catalog: crate::host_catalog::HostCatalog,
    workspace: PathBuf,
    access: ResourceAccess,
    prior: Option<(String, String)>,
}

#[cfg(feature = "lan")]
impl ImageCapture {
    pub(super) async fn publish(self, event: &RuntimeEvent) -> anyhow::Result<()> {
        use e_runtime::agent::TimelineFact;
        let RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) =
            &event.kind
        else {
            return Ok(());
        };
        let TimelineFact::ToolSnapshot { fact, snapshot } = &record.fact else {
            return Ok(());
        };
        let (call, path) = match (fact.as_ref(), self.prior) {
            (TimelineFact::ToolResult { .. }, Some(prior)) => prior,
            (TimelineFact::ToolCall(tool), None) => (
                snapshot.call.clone().context("missing call")?,
                crate::live_transcript::image_path(tool)
                    .context("no public image")?
                    .to_owned(),
            ),
            _ => return Ok(()),
        };
        let lease = &self.access.lease;
        self.catalog
            .check_publication(&self.workspace, lease.id())
            .await?;
        let resources = self
            .access
            .store
            .get_or_try_init(|| crate::remote_resources::ConversationResources::open(lease))
            .await?;
        let target = PathBuf::from(path);
        if target.is_absolute() && !target.starts_with(&self.workspace) {
            resources
                .publish_result_image(&call, snapshot.clone())
                .await?;
        } else {
            resources.publish_image(&call, target).await?;
        }
        Ok(())
    }
}

impl Actor {
    pub(super) async fn restore_prompt_boundaries(&self) -> anyhow::Result<()> {
        if let Some(lease) = &self.lease {
            if self.resources.get().is_none() && ConversationResources::has_index(lease).await? {
                self.resources
                    .get_or_try_init(|| ConversationResources::open(lease))
                    .await?;
            }
        }
        Ok(())
    }

    pub(super) async fn remember_prompt(
        &mut self,
        text: &str,
        body_len: usize,
    ) -> anyhow::Result<()> {
        if !text.contains("Attachments:\n[#") {
            return Ok(());
        }
        validate_prompt(text)?;
        self.reserve_lease().await?;
        let lease = self.lease.as_ref().context("missing conversation")?;
        self.resources
            .get_or_try_init(|| ConversationResources::open(lease))
            .await?
            .remember_prompt(text, body_len)
            .await
    }

    #[cfg(feature = "lan")]
    pub(super) fn image_capture(&self, event: &RuntimeEvent) -> Option<ImageCapture> {
        use e_runtime::agent::{ActivityState, TimelineFact};
        if self.temporary || self.owned_scratch.is_some() {
            return None;
        }
        let record = match &event.kind {
            RuntimeEventKind::CapturedTool { record, .. }
            | RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => {
                record
            }
            _ => return None,
        };
        let prior = match &record.fact {
            TimelineFact::ToolResult {
                state: ActivityState::Success,
                activity_id,
                ..
            } => Some(self.log.as_ref()?.pending_image(activity_id)?),
            TimelineFact::ToolCall(tool) if tool.state == ActivityState::Success => None,
            _ => return None,
        };
        Some(ImageCapture {
            catalog: self.registry.upgrade()?.gateway.get()?.publishing()?,
            workspace: self.cwd.clone(),
            access: ResourceAccess {
                lease: self.lease.clone()?,
                store: self.resources.clone(),
            },
            prior,
        })
    }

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
            | Action::Interrupt
            | Action::StopMain
            | Action::StopAll
            | Action::AnswerQuestions { .. }
            | Action::CancelQuestions { .. } => true,
            Action::DiscardCallback { task } => self
                .tasks
                .snapshot()
                .iter()
                .any(|row| row.task == *task && row.returning() && row.watch_target.is_none()),
            Action::EditQueuedPrompt { submission, .. }
            | Action::RemoveQueuedPrompt { submission, .. }
            | Action::WithdrawAsap { submission, .. }
            | Action::WithdrawAfterTurn { submission }
            | Action::CancelQueuedPrompt { submission } => {
                self.scheduler.ordinary(*submission).is_some()
            }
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
