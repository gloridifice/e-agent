use super::*;
use crate::{
    live_transcript::{LiveTranscript, ReturnContext},
    storage::{CallbackIdentity, CallbackPolicy, ReturnDestination, WATCH_TARGET},
};

impl Actor {
    pub(super) fn callback_policy(
        &self,
        label: &str,
        backend: BackendId,
        model: Option<String>,
        branch: Option<String>,
    ) -> CallbackPolicy {
        if self.bot.is_some() || self.assignment.is_some() {
            CallbackPolicy::Endpoint
        } else {
            CallbackPolicy::Portable(CallbackIdentity {
                label: label.into(),
                backend: backend.name().into(),
                model,
                branch,
            })
        }
    }

    pub(in crate::shared_session::actor) async fn restore_returns(&mut self) -> anyhow::Result<()> {
        if self.bot.is_some() {
            return Ok(());
        }
        let Some(lease) = &self.lease else {
            return Ok(());
        };
        let mut after = 0;
        let mut through = None;
        loop {
            let page = lease.ready_returns(None, true, after, through, 16).await?;
            through = Some(page.through);
            if page.rows.is_empty() {
                break;
            }
            for row in page.rows {
                after = row.sequence;
                let identity = row.identity.context("Missing callback identity")?;
                let command = row.task.target_agent == "command";
                let watch_target = if row.task.target_agent == WATCH_TARGET {
                    let metadata: Value = serde_json::from_str(&row.task.prompt_summary)?;
                    Some(
                        metadata["conversation_id"]
                            .as_str()
                            .context("Missing watch identity")?
                            .into(),
                    )
                } else {
                    None
                };
                self.tasks.displays.rows.push(ChildTaskStatus {
                    group: row.batch.map(|id| id.as_str().into()),
                    task: row.task.id.as_str().into(),
                    label: identity.label,
                    backend: BackendId::from_name(&identity.backend)
                        .context("Missing callback backend")?,
                    model: identity.model,
                    worktree_branch: identity.branch,
                    command_log: command
                        .then(|| command::log_path(&self.store.root, &self.id, &row.task.id)),
                    command,
                    watch_target,
                    started_unix_ms: row.task.created_unix_ms as u64,
                    finished_unix_ms: Some(row.finished_ms as u64),
                    retrying: false,
                });
            }
        }
        if !self.tasks.displays.rows.is_empty() {
            // Restored rows predate this stream and cannot be rebuilt from history plus replay.
            self.subscriptions.require_snapshot();
            self.tasks.started = true;
            self.scheduler.await_user();
        }
        Ok(())
    }

    pub(in crate::shared_session::actor) fn hold_returns(&mut self) {
        if self.bot.is_none() && self.assignment.is_none() && self.tasks.has_callback_work() {
            self.scheduler.await_user();
        }
    }

    pub(in crate::shared_session::actor) async fn refresh_returns(&mut self) -> anyhow::Result<()> {
        self.tasks.writes.refresh = false;
        if let Ok(parent) = self.task_parent() {
            let result = self
                .tasks
                .refresh_results(self.lease.as_ref().expect("task lease"), &parent)
                .await;
            self.tasks.writes.refresh = result.is_err();
            result
        } else {
            self.tasks.pending_result = None;
            Ok(())
        }
    }

    pub(in crate::shared_session::actor) async fn retire_returns(&mut self) -> anyhow::Result<()> {
        self.reconcile_callback_writes().await;
        self.tasks.coordinator.retire_parent();
        self.tasks.pending_steer = None;
        self.tasks.delivery = None;
        self.tasks.offer_retry = None;
        self.tasks.pending_result = None;
        self.tasks.awaiting_run = None;
        self.tasks.receiver_deadline = None;
        self.tasks.callback = None;
        if self.tasks.writes.settling() {
            self.tasks.writes.retiring = true;
            return Ok(());
        }
        self.finish_return_retirement().await
    }

    pub(super) async fn finish_return_retirement(&mut self) -> anyhow::Result<()> {
        if let Some(lease) = &self.lease {
            let visible = self
                .tasks
                .displays
                .rows
                .iter()
                .map(|r| r.task.clone())
                .collect();
            let retired = lease.retire_return_endpoint(visible).await?;
            self.discard_callbacks(retired)?;
        }
        self.tasks.writes.retiring = false;
        Ok(())
    }

    pub(in crate::shared_session::actor) async fn suppress_returns(
        &mut self,
    ) -> anyhow::Result<()> {
        if let Some(lease) = &self.lease {
            let mut ids = lease.suppress_returns(false).await?;
            ids.extend(self.tasks.writes.producer_ids().cloned());
            self.discard_callbacks(ids)?;
        }
        self.tasks.offer_retry = None;
        self.tasks.pending_result = None;
        self.tasks.receiver_deadline = None;
        self.set_callbacks_paused(false)
    }

    pub(in crate::shared_session::actor) async fn return_context(
        &self,
        preparing: bool,
    ) -> anyhow::Result<Option<ReturnContext>> {
        // Activation retires all Delivered rows on the source. A local receipt
        // still needs that destination, even though its native scope is closed.
        ensure!(
            !preparing || !self.tasks.writes.settling(),
            "Cannot switch before saving the previous callback receipt"
        );
        if self.bot.is_some()
            || self.assignment.is_some()
            || !self.scheduler.controller_send_at_head()
            || (!preparing && !self.scheduler.awaiting_user() && self.tasks.bridge.is_some())
        {
            return Ok(None);
        }
        ensure!(
            !self.tasks.writes.releasing(),
            "Cannot send before saving pending callback releases"
        );
        let lease = self.lease.as_ref().context("No conversation lease")?;
        let backend = self
            .scheduler
            .head()
            .expect("direct submission")
            .route
            .backend;
        let watches = self.local_controller();
        let mut after = 0;
        let mut through = None;
        let mut rows = Vec::new();
        let mut text = String::new();
        let mut has_watch = false;
        loop {
            let page = lease
                .ready_returns(None, watches, after, through, 16)
                .await?;
            through = Some(page.through);
            if page.rows.is_empty() {
                break;
            }
            for row in page.rows {
                after = row.sequence;
                let label = row.identity.context("Missing callback identity")?.label;
                let task = &row.task;
                has_watch |= task.target_agent == WATCH_TARGET;
                text.push_str("\n\n");
                text.push_str(&delegation::result_prompt(
                    task,
                    Some(&label),
                    delegation::CallbackTarget::Context,
                    row.batch.is_some(),
                ));
                ensure!(
                    text.len() <= crate::history::context::text_limit(backend),
                    "{}",
                    ReturnContext::TOO_LARGE
                );
                let preview = delegation::CallbackPreview::from_task(task);
                rows.push(TaskReturn {
                    redacted_command: false,
                    task: task.id.as_str().into(),
                    batch: Some(row.batch.as_ref().unwrap_or(&task.id).as_str().into()),
                    label,
                    succeeded: preview.succeeded,
                    first_line: preview.first_line,
                    command_log: (task.target_agent == "command")
                        .then(|| self.command_log(&task.id)),
                });
            }
        }
        if rows.is_empty() {
            return Ok(None);
        }
        Ok(Some(ReturnContext {
            text,
            rows,
            through: through.expect("read watermark"),
            watches,
            has_watch,
        }))
    }

    pub(in crate::shared_session::actor) fn return_destination(
        &self,
        watches: bool,
    ) -> anyhow::Result<ReturnDestination> {
        Ok(ReturnDestination {
            binding: self
                .log
                .as_ref()
                .context("Missing destination transcript")?
                .task_parent()
                .0,
            epoch: self
                .tasks
                .bridge
                .as_ref()
                .map(|(_, bridge)| bridge.task_epoch())
                .unwrap_or(self.binding().context("Missing destination binding")?.epoch)
                as i64,
            watches,
        })
    }

    pub(in crate::shared_session::actor) fn discard_unadmitted_returns(
        &mut self,
    ) -> anyhow::Result<()> {
        if let Some(log) = &mut self.log {
            let ids = log.take_discarded_returns();
            if !ids.is_empty() {
                self.discard_callbacks(ids)?;
            }
        }
        Ok(())
    }

    pub(in crate::shared_session::actor) async fn publish_input_returns(
        &mut self,
    ) -> anyhow::Result<()> {
        use e_runtime::agent::{TimelineFact, TimelineRecord};
        let rows = self
            .log
            .as_mut()
            .map(LiveTranscript::take_input_returns)
            .unwrap_or_default();
        if !rows.is_empty() && self.backend != BackendId::Pi {
            // MCP providers can echo on either side of admission. Publish at the admission fence.
            let head = self
                .scheduler
                .head()
                .context("Missing admitted callback submission")?;
            let submission = head.id;
            let record = TimelineRecord {
                sequence: None,
                time_ms: None,
                surface: None,
                source_sequences: Vec::new(),
                fact: TimelineFact::UserMessage {
                    text: head.text.clone(),
                    content: Vec::new(),
                    source_kind: Some("user".into()),
                    source: Default::default(),
                },
            };
            self.seal_callback_sequence();
            self.broadcast(Update::SubmissionEcho { submission, record })?;
            self.scheduler.clear_echo();
        }
        for group in rows.chunk_by(|a, b| a.batch == b.batch) {
            for row in group {
                self.tasks
                    .displays
                    .remove_callback(&TaskId::parse(&row.task)?);
            }
            self.broadcast(Update::CallbackEntered(group.to_vec()))?;
        }
        if self.tasks.started {
            self.refresh_returns().await?;
        }
        Ok(())
    }
}
