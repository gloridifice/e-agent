use e_runtime::{
    agent::{InteractionEvent, TimelineEvent, TimelineFact},
    shared_session::ChildTaskStatus,
    AgentEvent, BackendId, OperationId, PromptInput,
};

use crate::storage::{
    Conversation, ReturnClaim, ReturnDestination, ReturnEvidence, ReturnMode, TaskId,
};

use super::{result_prompt, truncate, AppTask, CallbackTiming, Parent, TaskChildState as State};

pub(super) struct SessionCallback {
    pub state: State,
    pub result: Option<String>,
    pub reason: Option<String>,
}

pub(crate) struct TerminalWrite {
    pub(crate) id: TaskId,
    lease: Conversation,
    phase: Option<State>,
    callback: SessionCallback,
}

impl SessionCallback {
    pub(super) async fn enqueue(
        mut self,
        lease: &Conversation,
        id: TaskId,
        phase: State,
    ) -> Option<Box<TerminalWrite>> {
        self.reason = self.reason.map(|s| truncate(&s, 2048).into());
        let write = TerminalWrite {
            id,
            lease: lease.clone(),
            phase: Some(phase),
            callback: self,
        };
        write.commit(phase).await.err().map(|_| Box::new(write))
    }
}

impl TerminalWrite {
    pub(crate) fn lost_child(lease: Conversation, id: TaskId) -> Self {
        Self {
            id,
            lease,
            phase: None,
            callback: SessionCallback {
                state: State::Uncertain,
                result: None,
                reason: Some("Child worker exited before confirming settlement".into()),
            },
        }
    }

    async fn commit(&self, mut phase: State) -> crate::storage::Result<()> {
        if self.callback.state == State::Cancelled && phase != State::Cancelling {
            self.lease
                .transition_task_child(self.id.clone(), phase, State::Cancelling, None, None)
                .await?;
            phase = State::Cancelling;
        }
        self.lease
            .transition_task_child(
                self.id.clone(),
                phase,
                self.callback.state,
                self.callback.result.clone(),
                self.callback.reason.clone(),
            )
            .await
    }

    pub(crate) async fn retry(&self) -> crate::storage::Result<()> {
        use crate::storage::Error;
        // Either step of a cancellation may have committed before its acknowledgement was lost.
        let task = self
            .lease
            .task(self.id.clone())
            .await?
            .ok_or(Error::Conflict("Missing application task"))?;
        if task.child_state == self.callback.state
            && task.result_summary == self.callback.result
            && task.error_reason == self.callback.reason
        {
            return Ok(());
        }
        if self.phase.is_none()
            && !matches!(
                task.child_state,
                State::Queued | State::Running | State::Cancelling
            )
        {
            return Ok(());
        }
        if self.phase.is_some_and(|phase| task.child_state != phase)
            && !(self.callback.state == State::Cancelled && task.child_state == State::Cancelling)
        {
            return Err(Error::Conflict("Application task outcome changed"));
        }
        self.commit(task.child_state).await
    }
}

/// A single native turn owns these ordered ledger rows. The leading task scopes
/// its receipt and any commands started by that turn.
pub(super) struct CallbackBatch {
    pub(super) claim: ReturnClaim,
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
    pub(crate) fn from_task(task: &AppTask) -> Self {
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
pub(crate) enum CallbackTarget {
    Context,
    Pi,
    Native { managed: bool },
}

impl Parent {
    pub(crate) fn destination(&self, watches: bool) -> ReturnDestination {
        ReturnDestination {
            binding: self.binding.clone(),
            epoch: self.epoch as i64,
            watches,
        }
    }
}

impl CallbackBatch {
    pub(super) async fn reserve(
        lease: &Conversation,
        destination: ReturnDestination,
        rows: &[ChildTaskStatus],
        target: CallbackTarget,
        mode: ReturnMode,
    ) -> anyhow::Result<Option<(Self, String)>> {
        const MAX_COMMANDS: usize = 16;
        const BATCH_BYTES: usize = 64 * 1024;
        let mut tasks = lease
            .ready_returns(
                Some(destination.clone()),
                destination.watches,
                0,
                None,
                MAX_COMMANDS,
            )
            .await?
            .rows;
        let Some(head) = tasks.first() else {
            return Ok(None);
        };
        let format = |row: &crate::storage::ReadyReturn| {
            let label = rows
                .iter()
                .find(|status| status.task == row.task.id.as_str());
            result_prompt(
                &row.task,
                label.map(|row| row.label.as_str()),
                target,
                row.batch.is_some(),
            )
        };
        let command = head.task.target_agent == "command";
        let watch = head.task.target_agent == crate::storage::WATCH_TARGET;
        let mut take = 1;
        let mut prompt = format(head);
        if head.batch.is_some() {
            for row in tasks
                .iter()
                .skip(1)
                .take_while(|row| row.batch == head.batch)
            {
                prompt.push('\n');
                prompt.push_str(&format(row));
                take += 1;
            }
            debug_assert!(prompt.len() <= BATCH_BYTES);
        } else if command && head.task.parent_run.is_some() {
            for row in tasks.iter().skip(1) {
                let task = &row.task;
                if task.target_agent != "command"
                    || task.parent_run != head.task.parent_run
                    || task.parent_binding != head.task.parent_binding
                    || task.parent_epoch != head.task.parent_epoch
                {
                    break;
                }
                let member = format(row);
                if prompt.len() + 1 + member.len() > BATCH_BYTES {
                    break;
                }
                prompt.push('\n');
                prompt.push_str(&member);
                take += 1;
            }
        }
        tasks.truncate(take);
        let ids = tasks.iter().map(|r| r.task.id.clone()).collect();
        let claim = lease.claim_returns(ids, destination, mode).await?;
        let previews = tasks
            .iter()
            .map(|r| CallbackPreview::from_task(&r.task))
            .collect();
        Ok(Some((
            Self {
                claim,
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

    pub(super) fn finish(self, consumed: bool, mut earlier: Vec<ReturnClaim>) -> CallbackReceipt {
        let batch = self.lead().clone();
        let discarded = self.unentered_ids();
        earlier.push(self.claim);
        CallbackReceipt {
            pi_callback: None,
            batch,
            claims: earlier,
            evidence: if consumed {
                ReturnEvidence::Consumed
            } else {
                ReturnEvidence::Unknown
            },
            discarded,
        }
    }

    pub(super) fn release(self, evidence: ReturnEvidence) -> CallbackReceipt {
        CallbackReceipt {
            pi_callback: None,
            batch: self.lead().clone(),
            claims: vec![self.claim],
            evidence,
            discarded: Vec::new(),
        }
    }
}

/// Terminal evidence has no native operation, deadline, or callback authority.
pub(crate) struct CallbackReceipt {
    pub pi_callback: Option<[u8; 32]>,
    claims: Vec<ReturnClaim>,
    pub batch: TaskId,
    pub evidence: ReturnEvidence,
    pub discarded: Vec<TaskId>,
}

impl CallbackReceipt {
    pub fn releases(&self) -> bool {
        matches!(
            self.evidence,
            ReturnEvidence::Unwritten | ReturnEvidence::SameEndpointOnly
        )
    }

    pub async fn commit(&self, lease: &Conversation) -> crate::storage::Result<Vec<TaskId>> {
        // finish_returns rechecks the original attempts and all members in one transaction.
        lease
            .finish_returns(self.claims.clone(), self.evidence)
            .await
    }
}

pub struct NativeDelivery {
    batch: CallbackBatch,
    operation: Option<OperationId>,
    completed: bool,
    pub(crate) steered: bool,
    timing: CallbackTiming,
    // Earlier entries share the parent outcome, not the latest callback's tool scope.
    earlier: Vec<(ReturnClaim, CallbackTiming)>,
}

impl NativeDelivery {
    pub async fn begin(
        lease: &Conversation,
        destination: ReturnDestination,
        rows: &[ChildTaskStatus],
        managed: bool,
        backend: BackendId,
        mode: ReturnMode,
    ) -> anyhow::Result<Option<(Self, PromptInput)>> {
        let target = if backend == BackendId::Pi {
            CallbackTarget::Pi
        } else {
            CallbackTarget::Native { managed }
        };
        let Some((batch, prompt)) =
            CallbackBatch::reserve(lease, destination, rows, target, mode).await?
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

    pub(crate) fn release(self, evidence: ReturnEvidence) -> anyhow::Result<CallbackReceipt> {
        anyhow::ensure!(!self.batch.entered, "Cannot release an entered callback");
        Ok(self.batch.release(evidence))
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
            self.earlier.push((previous.batch.claim, previous.timing));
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

    pub(crate) fn finish(mut self, consumed: bool) -> CallbackReceipt {
        let earlier = self
            .earlier
            .into_iter()
            .map(|(claim, mut timing)| {
                timing.received(consumed);
                claim
            })
            .collect();
        self.timing.received(consumed);
        self.batch.finish(consumed, earlier)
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
            callback: crate::storage::CallbackPolicy::Endpoint,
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
        assert!(SessionCallback {
            state: State::Completed,
            result: Some("Fixture result".into()),
            reason: None,
        }
        .enqueue(&lease, id.clone(), State::Running)
        .await
        .is_none());
    }
    for expected in [1..3, 3..4, 4..5, 5..6] {
        let (batch, prompt) = CallbackBatch::reserve(
            &lease,
            owner.destination(true),
            &[],
            CallbackTarget::Pi,
            ReturnMode::Idle,
        )
        .await?
        .unwrap();
        let delivered = prompt
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .map(|entry| TaskId::parse(entry["task_id"].as_str().unwrap()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(delivered, ids[expected]);
        batch.finish(true, Vec::new()).commit(&lease).await?;
    }
    assert!(CallbackBatch::reserve(
        &lease,
        owner.destination(true),
        &[],
        CallbackTarget::Pi,
        ReturnMode::Idle
    )
    .await?
    .is_none());
    assert_eq!(
        lease.task(ids[0].clone()).await?.unwrap().delivery_state,
        crate::storage::TaskDeliveryState::Pending
    );
    Ok(())
}
