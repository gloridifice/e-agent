//! Input intent only. Neither activity display nor permission to dispatch native work.
use crate::agent::{AgentStatus, SessionEvent, TimelineEvent, TimelineFact};
use crate::AgentEvent;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ComposerMode {
    #[default]
    Ordinary,
    FollowUp,
    AfterTurn,
}
impl ComposerMode {
    pub fn compacting(self) -> bool {
        self == Self::AfterTurn
    }
    pub fn working_keys(self) -> bool {
        self != Self::Ordinary
    }
}

#[derive(Clone, Debug, Default)]
pub struct ComposerFacts {
    running: bool,
    open_step: bool,
    compaction: Option<String>,
}
impl ComposerFacts {
    pub fn mode(&self) -> ComposerMode {
        if self.compaction.is_some() {
            ComposerMode::AfterTurn
        } else if self.running || self.open_step {
            ComposerMode::FollowUp
        } else {
            ComposerMode::Ordinary
        }
    }

    /// Current attachment preamble and ordered live stream (including cursor catch-up).
    /// Native transcript snapshots and older pages are not live events.
    pub fn observe_live(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::Session(SessionEvent::Attached(session)) => self.status(&session.status),
            AgentEvent::Session(SessionEvent::Status(status)) => self.status(status),
            AgentEvent::Timeline(TimelineEvent::Append(record)) => self.timeline(&record.fact),
            _ => {}
        }
    }
    pub fn status(&mut self, status: &AgentStatus) {
        self.running = matches!(status, AgentStatus::Running);
        if matches!(status, AgentStatus::Idle | AgentStatus::Error) {
            self.open_step = false;
        }
    }
    pub fn timeline(&mut self, fact: &TimelineFact) {
        use TimelineFact::*;
        match fact {
            TurnStart => self.open_step = true,
            TurnEnd { .. } => self.open_step = false,
            CompactionStarted { id, .. } | AutoCompactionStarted { id } => {
                self.compaction = Some(id.clone())
            }
            CompactionFinished { id, .. } | AutoCompactionFinished { id, .. }
                if self.compaction.as_ref() == Some(id) =>
            {
                self.compaction = None
            }
            _ => {}
        }
    }
}
