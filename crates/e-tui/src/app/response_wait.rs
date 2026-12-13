use std::collections::{HashMap, HashSet};

use crate::{
    agent::{
        timeline::{LifecycleOutcome, TimelineFact},
        tool::ActivityState,
        AgentStatus,
    },
    display::{ActivityRow, ActivityState as DisplayState, DisplayId},
};

#[derive(Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Inactive,
    Waiting,
    Output,
    Tools,
}

/// Live presentation state only. Tool IDs stay distinct even when their rows merge.
#[derive(Debug, Default)]
pub(crate) struct ResponseWait {
    phase: Phase,
    preparing_by_tool: HashMap<String, bool>,
    progress: HashSet<DisplayId>,
    waiting_for_input: bool,
}

impl ResponseWait {
    pub(crate) fn begin(&mut self) {
        self.phase = Phase::Waiting;
    }

    pub(crate) fn end(&mut self) {
        self.phase = Phase::Inactive;
        self.preparing_by_tool.clear();
    }

    pub(crate) fn observe_status(&mut self, status: &AgentStatus) {
        self.waiting_for_input = *status == AgentStatus::Waiting;
        if !matches!(status, AgentStatus::Running | AgentStatus::Waiting) {
            self.end();
            self.progress.clear();
        }
    }

    pub(crate) fn observe_progress(&mut self, row: &ActivityRow) {
        let active = if row.retry.is_some() {
            row.animating()
        } else {
            row.state.is_active()
        };
        if active {
            if row.retry.is_some() && self.phase == Phase::Waiting {
                // A retry owns this wait; its stop event alone is not new work.
                self.phase = Phase::Output;
            }
            self.progress.insert(row.id.clone());
        } else if self.progress.remove(&row.id)
            && row.retry.is_some()
            && matches!(row.state, DisplayState::Failure | DisplayState::Cancelled)
        {
            self.end();
        }
    }

    pub(crate) fn settle_progress(&mut self, id: &DisplayId) {
        self.progress.remove(id);
    }

    pub(crate) fn observe_completion(&mut self, fact: &TimelineFact) {
        if matches!(
            fact,
            TimelineFact::RunFinished
                | TimelineFact::ResponseMetrics {
                    outcome: Some(LifecycleOutcome::Failure | LifecycleOutcome::Cancelled),
                    ..
                }
        ) {
            self.end();
        }
    }

    pub(crate) fn observe(&mut self, fact: &TimelineFact) {
        if matches!(fact, TimelineFact::TurnStart) {
            self.begin();
        } else if self.phase != Phase::Inactive {
            match fact {
                TimelineFact::AssistantChunk {
                    text, reasoning, ..
                } if !text.is_empty() || !reasoning.is_empty() => self.phase = Phase::Output,
                // Empty or reasoning-only completions may arrive before prepared tools execute.
                TimelineFact::AssistantMessage { text, .. }
                    if self.phase != Phase::Tools || !text.is_empty() =>
                {
                    self.phase = Phase::Output
                }
                TimelineFact::ToolPreparation { id, state, .. } => self.tool(id, *state, true),
                TimelineFact::ToolCall(call) => self.tool(&call.id, call.state, false),
                TimelineFact::ToolResult {
                    activity_id, state, ..
                } => {
                    self.tool(activity_id, *state, false);
                }
                _ => {}
            }
        }
    }

    fn tool(&mut self, id: &str, state: ActivityState, preparing: bool) {
        match state {
            ActivityState::Waiting | ActivityState::Running => {
                if let Some(previous) = self.preparing_by_tool.get_mut(id) {
                    if *previous && !preparing {
                        *previous = false;
                        self.phase = Phase::Tools;
                    }
                } else {
                    self.preparing_by_tool.insert(id.to_owned(), preparing);
                    self.phase = Phase::Tools;
                }
            }
            _ if self.preparing_by_tool.remove(id).is_some()
                && self.preparing_by_tool.is_empty()
                && self.phase == Phase::Tools =>
            {
                self.phase = if preparing || state == ActivityState::Cancelled {
                    Phase::Inactive
                } else {
                    Phase::Waiting
                };
            }
            _ => {}
        }
    }

    pub(crate) fn indicator_key(&self, sending: bool) -> Option<&'static str> {
        if self.waiting_for_input || !self.preparing_by_tool.is_empty() || !self.progress.is_empty()
        {
            return None;
        }
        match self.phase {
            Phase::Inactive if sending => Some("transcript.sending"),
            Phase::Waiting => Some("transcript.responding"),
            _ => None,
        }
    }
}
