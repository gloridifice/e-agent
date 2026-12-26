use super::*;
use crate::{
    shared_session::actor::work::{End, Outcome, Phase},
    storage::{ConversationId, Inspection, TaskAdmission, TaskDeliveryState, WATCH_TARGET},
};
use tokio::time::Instant;

#[derive(Default)]
pub(in crate::shared_session::actor) struct Watches(Vec<Waiting>);

struct Waiting {
    id: TaskId,
    started: Instant,
    batch: watch::Receiver<Option<End>>,
}

impl Watches {
    pub(in crate::shared_session::actor) async fn next(&mut self) -> (TaskId, End) {
        if self.0.is_empty() {
            return std::future::pending().await;
        }
        let waits = self.0.iter_mut().map(|wait| {
            Box::pin(async move {
                let end = match wait.batch.wait_for(Option::is_some).await {
                    Ok(end) => end.expect("terminal interval"),
                    Err(_) => End {
                        outcome: Outcome::Uncertain,
                        through: None,
                        at: Instant::now(),
                    },
                };
                (wait.id.clone(), end)
            })
        });
        futures_util::future::select_all(waits).await.0
    }

    pub(super) fn waiting(&self) -> bool {
        !self.0.is_empty()
    }

    pub(super) fn ready(&self) -> bool {
        self.0
            .iter()
            .any(|wait| wait.batch.borrow().is_some() || wait.batch.has_changed().is_err())
    }
}

impl Actor {
    pub(super) async fn session_watch(
        &mut self,
        parent: &Parent,
        target: ConversationId,
        purpose: String,
    ) -> anyhow::Result<Value> {
        ensure!(
            !purpose.trim().is_empty()
                && purpose.len() <= 512
                && !purpose.chars().any(char::is_control),
            "Provide a one-line purpose of 1–512 UTF-8 bytes"
        );
        ensure!(self.id != target, "Cannot watch this conversation");
        // Pin the interval before any asynchronous lookup. Completion, even during admission,
        // stays in this receiver and cannot be overwritten by the next interval.
        let started = Instant::now();
        let phase = self.registry.upgrade().and_then(|registry| {
            let sessions = registry.sessions.lock().unwrap();
            let session = sessions.entries.get(&target).filter(|s| !s.finished())?;
            let phase = session.presence.work.borrow().clone();
            Some(phase)
        });
        let saved = Inspection::new(Some(self.store.root.clone()))
            .session_info(target.clone())
            .await?;
        if self.bot.is_some() {
            self.check_project_observation(&Action::SessionStatus {
                conversation_id: target.clone(),
            })
            .await?;
            ensure!(
                !self.awaiting_assignment(&target).await?,
                "Already waiting for this assignment; do not duplicate it"
            );
        }
        let batch = match phase {
            Some(Phase::Busy(batch)) => batch,
            Some(Phase::Idle) => {
                return Ok(json!({"status":"already_idle", "conversation_id":target}))
            }
            Some(Phase::Unavailable) | None => {
                return Ok(json!({"status":"unavailable", "conversation_id":target}))
            }
        };
        let watching = |id: &TaskId| json!({"status":"watching", "watch_id":id, "conversation_id":target, "next":"Continue independent work or end this turn. Do not poll. The current batch returns once unless cancelled or retired."});
        if let Some(wait) = self
            .tasks
            .watches
            .0
            .iter()
            .find(|wait| wait.batch.same_channel(&batch))
        {
            return Ok(watching(&wait.id));
        }
        let mut title: String = saved["title"]
            .as_str()
            .context("Missing session title")?
            .chars()
            .filter(|c| {
                !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            .take(128)
            .collect();
        if title.trim().is_empty() {
            title = target.as_str().into();
        }
        let id = TaskId::random()?;
        let registered = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let metadata = json!({"watch_id":id, "conversation_id":target, "title":title, "purpose":purpose, "started_unix_ms":registered});
        self.lease
            .as_ref()
            .context("No active conversation")?
            .queue_watch(TaskAdmission {
                id: id.clone(),
                parent_binding: parent.binding.clone(),
                parent_epoch: parent.epoch as i64,
                parent_run: parent.run.clone(),
                target_agent: WATCH_TARGET.into(),
                prompt_summary: metadata.to_string(),
                workspace: self.cwd.clone(),
            })
            .await?;
        let row = ChildTaskStatus {
            task: id.as_str().into(),
            label: title,
            watch_target: Some(target.as_str().into()),
            backend: self.backend,
            command: false,
            model: None,
            command_log: None,
            worktree_branch: None,
            started_unix_ms: registered,
            finished_unix_ms: None,
            retrying: false,
        };
        self.tasks.started = true;
        self.tasks.watches.0.push(Waiting {
            id: id.clone(),
            started,
            batch,
        });
        self.tasks.displays.rows.push(row.clone());
        self.broadcast(Update::ChildTask(row))?;
        Ok(watching(&id))
    }

    pub(super) async fn session_watches(&self) -> anyhow::Result<Value> {
        let mut rows = Vec::new();
        for task in self
            .lease
            .as_ref()
            .context("No active conversation")?
            .session_watches()
            .await?
        {
            let mut row: Value = serde_json::from_str(
                task.result_summary
                    .as_deref()
                    .unwrap_or(&task.prompt_summary),
            )?;
            row["status"] = json!(match (task.child_state, task.delivery_state) {
                (TaskChildState::Cancelled, _) => "cancelled",
                (TaskChildState::Uncertain, _) => "expired",
                (TaskChildState::Running, _) => "watching",
                (_, TaskDeliveryState::Pending) => "queued",
                (_, TaskDeliveryState::Delivered) => "offered",
                (_, TaskDeliveryState::Consumed) => "consumed",
                (_, TaskDeliveryState::Unreconciled) if task.dismissed_unix_ms.is_some() =>
                    "discarded",
                (_, TaskDeliveryState::Unreconciled) => "unreconciled",
            });
            rows.push(row);
        }
        Ok(json!({"watches":rows, "paused":self.tasks.callbacks_paused}))
    }

    pub(in crate::shared_session::actor) async fn finish_watch(
        &mut self,
        id: TaskId,
        end: End,
    ) -> anyhow::Result<()> {
        let parent = self.task_parent()?;
        let task = self.owned_task(&parent, id.as_str()).await?;
        let index = self
            .tasks
            .watches
            .0
            .iter()
            .position(|w| w.id == id)
            .context("Watch retired")?;
        let started = self.tasks.watches.0[index].started;
        let mut result: Value = serde_json::from_str(&task.prompt_summary)?;
        result["outcome"] = json!(end.outcome);
        result["through"] = json!(end.through);
        result["elapsed_ms"] = json!(end.at.saturating_duration_since(started).as_millis() as u64);
        let success = end.outcome == Outcome::Completed;
        let lease = self.lease.as_ref().context("Missing watch owner")?;
        // A known notification about uncertain work is deliverable, unlike a lost subscription.
        lease
            .transition_task_child(
                id.clone(),
                TaskChildState::Running,
                if success {
                    TaskChildState::Completed
                } else {
                    TaskChildState::Failed
                },
                Some(result.to_string()),
                None,
            )
            .await?;
        self.tasks.watches.0.swap_remove(index);
        self.tasks.refresh_results(lease, &parent).await?;
        self.settle_child_status(&id, success, None, true)
    }

    pub(super) async fn unwatch(&mut self, id: &str, cancelled: bool) -> anyhow::Result<()> {
        let id = TaskId::parse(id)?;
        let row = self
            .tasks
            .displays
            .rows
            .iter()
            .position(|row| row.task == id.as_str() && row.watch_target.is_some())
            .context("No cancellable watch in this conversation")?;
        self.lease
            .as_ref()
            .context("No active conversation")?
            .close_watch(id.clone(), cancelled)
            .await?;
        self.tasks.watches.0.retain(|w| w.id != id);
        let removed = self.tasks.displays.rows.remove(row);
        if removed.returning() {
            let parent = self.task_parent()?;
            self.tasks
                .refresh_results(self.lease.as_ref().unwrap(), &parent)
                .await?;
        }
        if self.tasks.callbacks_paused
            && !self.tasks.has_callback_work()
            && !self.bot_has_work().await?
        {
            self.set_callbacks_paused(false)?;
        }
        self.broadcast(Update::CallbackDiscarded(vec![removed.task]))
    }

    pub(in crate::shared_session::actor) async fn close_watches(
        &mut self,
        cancelled: bool,
    ) -> anyhow::Result<()> {
        while let Some(id) = self.tasks.watches.0.last().map(|w| w.id.clone()) {
            self.unwatch(id.as_str(), cancelled).await?;
        }
        Ok(())
    }
}
