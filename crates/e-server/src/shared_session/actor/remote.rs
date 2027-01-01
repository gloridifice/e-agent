use super::*;
use crate::remote_resources::ConversationResources;
use e_runtime::{
    shared_session::{ChildResponse, ChildReview},
    ApprovalScope,
};

#[cfg(feature = "lan")]
pub(super) struct ImageCapture {
    registry: Weak<Registry>,
    sharing: watch::Receiver<()>,
    workspace: PathBuf,
    access: ResourceAccess,
    call: String,
    path: PathBuf,
    snapshot: e_runtime::tool_snapshot::ToolSnapshot,
}

#[cfg(feature = "lan")]
impl ImageCapture {
    pub(super) async fn publish(self) -> anyhow::Result<()> {
        let lease = &self.access.lease;
        let catalog = self
            .registry
            .upgrade()
            .and_then(|registry| registry.gateway.get()?.publishing())
            .context("Image sharing stopped")?;
        catalog
            .check_publication(&self.workspace, lease.id())
            .await?;
        // A later grant must not publish a read queued before sharing was enabled.
        ensure!(!self.sharing.has_changed()?, "Image sharing changed");
        let resources = self
            .access
            .store
            .get_or_try_init(|| crate::remote_resources::ConversationResources::open(lease))
            .await?;
        if self.path.is_absolute() && !self.path.starts_with(&self.workspace) {
            resources
                .publish_result_image(&self.call, self.snapshot)
                .await?;
        } else {
            resources.publish_image(&self.call, self.path).await?;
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
        let RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) =
            &event.kind
        else {
            return None;
        };
        let TimelineFact::ToolSnapshot { fact, snapshot } = &record.fact else {
            return None;
        };
        let (call, path) = match fact.as_ref() {
            TimelineFact::ToolResult {
                state: ActivityState::Success,
                activity_id,
                ..
            } => self.log.as_ref()?.pending_image(activity_id)?,
            TimelineFact::ToolCall(tool) if tool.state == ActivityState::Success => (
                snapshot.call.clone()?,
                crate::live_transcript::image_path(tool)?.to_owned(),
            ),
            _ => return None,
        };
        Some(ImageCapture {
            registry: self.registry.clone(),
            sharing: self
                .registry
                .upgrade()?
                .gateway
                .get()?
                .publishing()?
                .sharing_changes(),
            workspace: self.cwd.clone(),
            access: ResourceAccess {
                lease: self.lease.clone()?,
                store: self.resources.clone(),
            },
            call,
            path: path.into(),
            snapshot: snapshot.clone(),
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
        if self.backend == BackendId::Omp
            || matches!(action, Action::Submit { route, .. } if route.backend == BackendId::Omp)
        {
            return false;
        }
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

#[tokio::test]
async fn omp_observers_cannot_take_or_recover_control() -> anyhow::Result<()> {
    let temp = tempfile::tempdir_in(e_runtime::platform::paths::storage_path(
        std::env::temp_dir(),
    ))?;
    let root = temp.path().join("state");
    let store = Store::open(Some(root.clone())).await?;
    let catalog =
        crate::host_catalog::HostCatalog::open(Some(root), temp.path().join("config.toml")).await?;
    let mount = catalog.register(temp.path().to_owned()).await?;
    let scope = Scope::open(catalog, mount).await?;
    let id = ConversationId::random()?;
    let route = |backend| Route {
        backend,
        model: None,
    };
    store
        .create(id.clone(), scope.workspace.clone(), "control".into())
        .await?
        .save_shared_route(serde_json::to_string(&route(BackendId::Pi))?)
        .await?;
    let mut actor = Actor::open(store, id, 1, None, BranchLaunch::default(), Weak::new()).await?;
    let (_sender, link) = watch::channel(());
    let visitor = || Remote {
        scope: scope.clone(),
        link: link.clone(),
        creating: false,
        evict: Default::default(),
        #[cfg(feature = "lan")]
        content: None,
    };
    let (local, _local_rx) = mpsc::channel(64);
    actor.join(1, None, None, None, local).await?;
    let (out, _rx) = mpsc::channel(64);
    actor.join(2, Some(visitor()), None, None, out).await?;
    for reconnect in [false, true] {
        actor.update_subscriptions(|peers| peers.take_control(2))?;
        if reconnect {
            actor.update_subscriptions(|peers| peers.leave(2, false));
            assert!(actor.subscriptions.reserved());
        }
        actor.publish_confirmed_route(route(BackendId::Omp), None)?;
        assert!(!actor.subscriptions.reserved());
        let generation = actor.subscriptions.generation();
        assert_eq!(actor.subscriptions.owner(), Some((1, generation)));
        let client = if reconnect { 3 } else { 2 };
        let (out, _rx2) = mpsc::channel(64);
        if reconnect {
            actor.join(client, Some(visitor()), None, None, out).await?;
        }
        actor
            .message(
                client,
                ClientMessage::TakeControl { generation, id: 1 },
                None,
            )
            .await;
        assert_eq!(actor.subscriptions.owner(), Some((1, generation)));
        actor.publish_confirmed_route(route(BackendId::Pi), None)?;
    }
    Ok(())
}
