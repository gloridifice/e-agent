use e_runtime::{
    agent::{InteractionEvent, TimelineEvent, TimelineFact},
    shared_session::ChildTaskStatus,
    AgentEvent, BackendId, OperationId, PromptInput,
};

use crate::storage::{Conversation, TaskDeliveryState, TaskId};

use super::{result_prompt, truncate, AppTask, CallbackTiming, Parent, TaskChildState as State};

pub(super) struct SessionCallback {
    pub state: State,
    pub result: Option<String>,
    pub reason: Option<String>,
}

impl SessionCallback {
    pub(super) async fn enqueue(
        self,
        lease: &Conversation,
        id: TaskId,
        mut phase: State,
    ) -> anyhow::Result<()> {
        if self.state == State::Cancelled && phase != State::Cancelling {
            lease
                .transition_task_child(id.clone(), phase, State::Cancelling, None, None)
                .await?;
            phase = State::Cancelling;
        }
        // The terminal state makes this row selectable; uncertainty retires it instead.
        lease
            .transition_task_child(
                id,
                phase,
                self.state,
                self.result,
                self.reason.map(|s| truncate(&s, 2048).into()),
            )
            .await?;
        Ok(())
    }
}

/// A single native turn owns these ordered ledger rows. The leading task scopes
/// its receipt and any commands started by that turn.
pub(super) struct CallbackBatch {
    previews: Vec<CallbackPreview>,
    command: bool,
    pub(super) watch: bool,
    entered: bool,
}

pub struct CallbackPreview {
    pub id: TaskId,
    pub succeeded: bool,
    pub first_line: Option<String>,
}

impl CallbackPreview {
    fn from_task(task: &AppTask) -> Self {
        let result = task.result_summary.as_deref();
        let first_line = if task.target_agent == crate::storage::WATCH_TARGET {
            result.and_then(|s| {
                let summary: serde_json::Value = serde_json::from_str(s).ok()?;
                Some(format!(
                    "Watch: {} · {}s",
                    summary["outcome"].as_str()?,
                    summary["elapsed_ms"].as_u64()? / 1000
                ))
            })
        } else if task.target_agent == "command" {
            result.and_then(|s| {
                let summary: serde_json::Value = serde_json::from_str(s).ok()?;
                Some(super::command::preview(
                    task.child_state,
                    summary["exit_code"]
                        .as_i64()
                        .and_then(|n| n.try_into().ok()),
                    summary["elapsed_ms"].as_u64()?,
                    std::path::Path::new(summary["log"].as_str()?),
                ))
            })
        } else {
            first_line(result)
        };
        Self {
            id: task.id.clone(),
            succeeded: task.child_state == State::Completed,
            first_line,
        }
    }
}

pub(super) fn first_line(result: Option<&str>) -> Option<String> {
    result
        .filter(|text| !text.trim().is_empty())
        .and_then(|text| {
            text.split(['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}'])
                .next()
        })
        .map(|line| {
            line.chars()
                .map(|c| {
                    if c.is_control()
                        || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                    {
                        ' '
                    } else {
                        c
                    }
                })
                .collect()
        })
}

#[derive(Clone, Copy)]
pub(super) enum CallbackTarget {
    Pi,
    Native { managed: bool },
}

impl CallbackBatch {
    pub(super) async fn reserve(
        lease: &Conversation,
        owner: &Parent,
        rows: &[ChildTaskStatus],
        target: CallbackTarget,
    ) -> anyhow::Result<Option<(Self, String)>> {
        const MAX_COMMANDS: u32 = 16;
        const BATCH_BYTES: usize = 64 * 1024;
        let mut tasks = lease
            .pending_task_results(owner.binding.clone(), owner.epoch as i64, MAX_COMMANDS)
            .await?;
        let Some(head) = tasks.first() else {
            return Ok(None);
        };
        let format = |task: &AppTask| {
            let label = rows.iter().find(|row| row.task == task.id.as_str());
            result_prompt(task, label.map(|row| row.label.as_str()), target)
        };
        let command = head.target_agent == "command";
        let watch = head.target_agent == crate::storage::WATCH_TARGET;
        let mut take = 1;
        let mut prompt = format(head);
        if command && head.parent_run.is_some() {
            for task in tasks.iter().skip(1) {
                if task.target_agent != "command" || task.parent_run != head.parent_run {
                    break;
                }
                let member = format(task);
                if prompt.len() + 1 + member.len() > BATCH_BYTES {
                    break;
                }
                prompt.push('\n');
                prompt.push_str(&member);
                take += 1;
            }
        }
        tasks.truncate(take);
        let ids: Vec<_> = tasks.iter().map(|t| t.id.clone()).collect();
        lease
            .transition_task_deliveries(
                ids.clone(),
                TaskDeliveryState::Pending,
                TaskDeliveryState::Delivered,
            )
            .await?;
        let previews = tasks.iter().map(CallbackPreview::from_task).collect();
        Ok(Some((
            Self {
                previews,
                command,
                watch,
                entered: false,
            },
            prompt,
        )))
    }

    pub(super) fn lead(&self) -> &TaskId {
        &self.previews[0].id
    }

    pub(super) fn enter(&mut self) -> &[CallbackPreview] {
        if std::mem::replace(&mut self.entered, true) {
            &[]
        } else {
            &self.previews
        }
    }

    fn ids(&self) -> Vec<TaskId> {
        self.previews
            .iter()
            .map(|preview| preview.id.clone())
            .collect()
    }

    pub(super) fn unentered_ids(&self) -> Vec<TaskId> {
        if self.entered {
            Vec::new()
        } else {
            self.ids()
        }
    }

    pub(super) fn entered_scope(&self) -> Option<&TaskId> {
        self.entered.then(|| self.lead())
    }

    pub(super) fn command_callback(&self) -> Option<&TaskId> {
        self.command.then(|| self.lead())
    }

    pub(super) async fn finish(&self, lease: &Conversation, consumed: bool) -> anyhow::Result<()> {
        Self::settle(lease, self.ids(), consumed).await
    }

    async fn settle(lease: &Conversation, ids: Vec<TaskId>, consumed: bool) -> anyhow::Result<()> {
        let state = if consumed {
            TaskDeliveryState::Consumed
        } else {
            TaskDeliveryState::Unreconciled
        };
        lease
            .transition_task_deliveries(ids, TaskDeliveryState::Delivered, state)
            .await?;
        Ok(())
    }
}

pub struct NativeDelivery {
    batch: CallbackBatch,
    operation: Option<OperationId>,
    completed: bool,
    pub(crate) steered: bool,
    timing: CallbackTiming,
    // Earlier entries share the parent outcome, not the latest callback's tool scope.
    earlier: Vec<(Vec<TaskId>, CallbackTiming)>,
}

impl NativeDelivery {
    pub async fn begin(
        lease: &Conversation,
        owner: &Parent,
        rows: &[ChildTaskStatus],
        managed: bool,
        backend: BackendId,
    ) -> anyhow::Result<Option<(Self, PromptInput)>> {
        let target = if backend == BackendId::Pi {
            CallbackTarget::Pi
        } else {
            CallbackTarget::Native { managed }
        };
        let Some((batch, prompt)) = CallbackBatch::reserve(lease, owner, rows, target).await?
        else {
            return Ok(None);
        };
        Ok(Some((
            Self {
                batch,
                operation: None,
                completed: false,
                steered: false,
                timing: CallbackTiming::new(),
                earlier: Vec::new(),
            },
            PromptInput::text(prompt),
        )))
    }

    pub(crate) fn command_callback(&self) -> Option<&TaskId> {
        self.batch.command_callback()
    }

    pub(crate) fn watch(&self) -> bool {
        self.batch.watch
    }

    pub(crate) fn active_callback(&self) -> Option<&TaskId> {
        self.batch.entered_scope()
    }

    pub(crate) async fn release(self, lease: &Conversation) -> anyhow::Result<()> {
        anyhow::ensure!(!self.batch.entered, "Cannot release an entered callback");
        lease.release_unwritten_callbacks(self.batch.ids()).await?;
        Ok(())
    }

    pub(crate) fn steer_into(
        mut self,
        parent: OperationId,
        active: &mut Option<Self>,
    ) -> anyhow::Result<&[CallbackPreview]> {
        if let Some(previous) = active.take() {
            anyhow::ensure!(
                previous.steered && previous.owns(Some(parent)),
                "Callback parent changed before steering entry"
            );
            self.earlier = previous.earlier;
            self.earlier.push((previous.batch.ids(), previous.timing));
        }
        self.steered = true;
        self.operation = Some(parent);
        Ok(active.insert(self).batch.enter())
    }

    pub fn dispatched(&mut self, operation: OperationId) {
        self.operation = Some(operation);
        self.timing.offered(true);
    }

    pub fn owns(&self, operation: Option<OperationId>) -> bool {
        operation.is_some() && self.operation == operation
    }

    pub fn enter(
        &mut self,
        operation: Option<OperationId>,
        event: &AgentEvent,
    ) -> &[CallbackPreview] {
        if self.owns(operation)
            && matches!(
                event,
                AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                    expects_run: true,
                    ..
                })
            )
        {
            self.batch.enter()
        } else {
            &[]
        }
    }

    pub fn unentered_ids(&self) -> Vec<TaskId> {
        self.batch.unentered_ids()
    }

    pub fn observe(
        &mut self,
        backend: BackendId,
        operation: Option<OperationId>,
        event: &AgentEvent,
        transcript_settled: bool,
    ) -> Option<bool> {
        if !self.owns(operation) {
            return None;
        }
        match event {
            AgentEvent::Timeline(TimelineEvent::Append(record)) => {
                if let TimelineFact::TurnEnd {
                    reason,
                    error_message,
                    error_code,
                } = &record.fact
                {
                    self.completed = error_message.is_none()
                        && error_code.is_none()
                        && matches!(
                            (backend, reason.as_deref()),
                            (BackendId::Pi, Some("stop"))
                                | (BackendId::Codex, Some("completed"))
                                | (
                                    BackendId::Antigravity
                                        | BackendId::Dsh
                                        | BackendId::Claude
                                        | BackendId::Cursor,
                                    Some("end_turn")
                                )
                        );
                }
            }
            AgentEvent::Interaction(InteractionEvent::PromptSettlement { confirmed, .. }) => {
                return Some(*confirmed && self.completed && transcript_settled);
            }
            _ => {}
        }
        None
    }

    pub async fn finish(mut self, lease: &Conversation, consumed: bool) -> anyhow::Result<()> {
        let mut ids = self.batch.ids();
        for (earlier, _) in &mut self.earlier {
            ids.append(earlier);
        }
        CallbackBatch::settle(lease, ids, consumed).await?;
        for (_, mut timing) in self.earlier {
            timing.received(consumed);
        }
        self.timing.received(consumed);
        Ok(())
    }
}

#[tokio::test]
async fn callback_reservation_does_not_cross_runs_children_or_epochs() -> anyhow::Result<()> {
    use crate::storage::{
        Binding, BindingId, ConversationId, RecordId, RunId, Store, TaskAdmission,
    };

    let temp = tempfile::tempdir()?;
    let store = Store::open(Some(temp.path().join("state"))).await?;
    let lease = store
        .create(
            ConversationId::random()?,
            temp.path().into(),
            "Batches".into(),
        )
        .await?;
    let binding = BindingId::random()?;
    lease
        .add_binding(Binding {
            id: binding.clone(),
            agent_instance: "pi".into(),
            compatibility: "test".into(),
            native: None,
        })
        .await?;
    lease
        .activate(None, binding.clone(), RecordId::random()?)
        .await?;
    let owner = Parent {
        binding,
        epoch: 2,
        run: None,
    };
    let runs = [RunId::random()?, RunId::random()?];
    let ids = (1..=6)
        .map(|n| TaskId::parse(&format!("{n:032x}")))
        .collect::<Result<Vec<_>, _>>()?;
    for (i, id) in ids.iter().enumerate() {
        let child = i == 4;
        let admission = TaskAdmission {
            id: id.clone(),
            parent_binding: owner.binding.clone(),
            parent_epoch: if i == 0 { 1 } else { 2 },
            parent_run: Some(runs[usize::from(i >= 3)].clone()),
            target_agent: if child { "pi" } else { "command" }.into(),
            prompt_summary: "Fixture".into(),
            workspace: temp.path().into(),
        };
        if child {
            lease.queue_task(admission).await?;
        } else {
            lease.queue_command(admission).await?;
        }
        lease
            .transition_task_child(id.clone(), State::Queued, State::Running, None, None)
            .await?;
        SessionCallback {
            state: State::Completed,
            result: Some("Fixture result".into()),
            reason: None,
        }
        .enqueue(&lease, id.clone(), State::Running)
        .await?;
    }
    for expected in [1..3, 3..4, 4..5, 5..6] {
        let (batch, prompt) = CallbackBatch::reserve(&lease, &owner, &[], CallbackTarget::Pi)
            .await?
            .unwrap();
        let delivered = prompt
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .map(|entry| TaskId::parse(entry["task_id"].as_str().unwrap()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(delivered, ids[expected]);
        batch.finish(&lease, true).await?;
    }
    assert!(
        CallbackBatch::reserve(&lease, &owner, &[], CallbackTarget::Pi)
            .await?
            .is_none()
    );
    assert_eq!(
        lease.task(ids[0].clone()).await?.unwrap().delivery_state,
        TaskDeliveryState::Pending
    );
    Ok(())
}
