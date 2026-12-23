use super::*;
use e_agent_kernel::progress::Update;
use e_runtime::agent::progress::Progress;

impl Active {
    pub(super) fn refresh_due(&self) -> Option<std::time::Instant> {
        self.activity.refresh_due()
    }

    pub(super) async fn publish_progress(&mut self, events: &RuntimeEventSender) -> Result<()> {
        if let Some(event) = self.progress_event(false) {
            events
                .send(Some(self.op), RuntimeEventKind::Agent(event))
                .await?;
        }
        Ok(())
    }

    pub(super) fn progress_event(&mut self, stopping: bool) -> Option<AgentEvent> {
        let visible = !stopping
            && self.interrupted.is_none()
            && self.terminal.is_none()
            && self.reviews.is_empty()
            && self.tools.values().all(|tool| tool.finished);
        match self.activity.update(Instant::now().into_std(), visible) {
            Update::Publish(next) => Some(AgentEvent::Session(Progress::event(next))),
            Update::Unchanged => None,
        }
    }
}
