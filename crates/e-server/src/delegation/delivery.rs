use std::time::Duration;

use e_runtime::{
    agent::{InteractionEvent, TimelineEvent, TimelineFact},
    AgentEvent, BackendId, OperationId, PromptInput,
};
use tokio::time::Instant;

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

    pub(super) async fn reserve(
        lease: &Conversation,
        owner: &Parent,
    ) -> anyhow::Result<Option<AppTask>> {
        let Some(task) = lease
            .pending_task_result(owner.binding.clone(), owner.epoch as i64)
            .await?
        else {
            return Ok(None);
        };
        lease
            .transition_task_delivery(
                task.id.clone(),
                TaskDeliveryState::Pending,
                TaskDeliveryState::Delivered,
            )
            .await?;
        Ok(Some(task))
    }
}

pub struct NativeDelivery {
    pub(crate) id: TaskId,
    pub(crate) command: bool,
    operation: Option<OperationId>,
    completed: bool,
    pub deadline: Instant,
    timing: CallbackTiming,
}

impl NativeDelivery {
    pub async fn begin(
        lease: &Conversation,
        owner: &Parent,
        managed: bool,
    ) -> anyhow::Result<Option<(Self, PromptInput)>> {
        let Some(task) = SessionCallback::reserve(lease, owner).await? else {
            return Ok(None);
        };
        let prompt = PromptInput::text(result_prompt(&task, managed));
        Ok(Some((
            Self {
                command: task.target_agent == "command",
                id: task.id,
                operation: None,
                completed: false,
                deadline: Instant::now() + Duration::from_secs(15 * 60),
                timing: CallbackTiming::new(),
            },
            prompt,
        )))
    }

    pub fn dispatched(&mut self, operation: OperationId) {
        self.operation = Some(operation);
        self.timing.offered(true);
    }

    pub fn owns(&self, operation: Option<OperationId>) -> bool {
        operation.is_some() && self.operation == operation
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
                            (BackendId::Codex, Some("completed"))
                                | (BackendId::Antigravity | BackendId::Dsh, Some("end_turn"))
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
        let state = if consumed {
            TaskDeliveryState::Consumed
        } else {
            TaskDeliveryState::Unreconciled
        };
        lease
            .transition_task_delivery(self.id, TaskDeliveryState::Delivered, state)
            .await?;
        self.timing.received(consumed);
        Ok(())
    }
}
