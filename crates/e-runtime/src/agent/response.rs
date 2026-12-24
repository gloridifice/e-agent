use super::{ActivityState, LifecycleOutcome, TimelineFact};

/// Live fallback eligibility. Frontends additionally mask concrete progress and input waits.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ResponsePhase {
    #[default]
    Idle,
    Ready,
    Output,
    Tools,
    Settled,
}

impl ResponsePhase {
    pub fn running(&mut self) {
        // Repeated running notifications must not reopen a settled response or interrupt output.
        if *self == Self::Idle {
            *self = Self::Ready;
        }
    }

    pub fn tool_started(&mut self) {
        if !matches!(self, Self::Idle | Self::Settled) {
            *self = Self::Tools;
        }
    }

    pub fn observe(&mut self, fact: &TimelineFact) {
        use TimelineFact::*;
        match fact {
            TurnStart | RunStarted => *self = Self::Ready,
            TurnEnd { .. }
            | RunFinished
            | ResponseMetrics {
                outcome: Some(LifecycleOutcome::Failure | LifecycleOutcome::Cancelled),
                ..
            } => *self = Self::Settled,
            _ if matches!(self, Self::Idle | Self::Settled) => {}
            AwaitingModel => *self = Self::Ready,
            AssistantChunk {
                text, reasoning, ..
            } if !text.is_empty() || !reasoning.is_empty() => {
                *self = Self::Output;
            }
            AssistantMessage { text, .. } if *self != Self::Tools || !text.is_empty() => {
                *self = Self::Output;
            }
            RetryScheduled { .. } | RetryStarted { .. } | RetryProgress { .. } => {
                *self = Self::Output
            }
            ToolResult {
                state: ActivityState::Cancelled,
                ..
            } => *self = Self::Output,
            _ => {}
        }
    }

    pub fn available(self) -> bool {
        matches!(self, Self::Ready | Self::Tools)
    }
}
