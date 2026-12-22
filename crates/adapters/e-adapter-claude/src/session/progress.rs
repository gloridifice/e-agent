use super::*;
use e_agent_kernel::progress::Update;
use e_runtime::agent::progress::Progress;

impl Active {
    pub(super) fn refresh_due(&self) -> Option<std::time::Instant> {
        self.activity.refresh_due()
    }

    pub(super) async fn publish_progress(&mut self, events: &RuntimeEventSender) -> Result<()> {
        let visible = self.interrupted.is_none()
            && self.terminal.is_none()
            && self.reviews.is_empty()
            && self.tools.values().all(|tool| tool.finished);
        if let Update::Publish(next) = self.activity.update(Instant::now().into_std(), visible) {
            events
                .send(
                    Some(self.op),
                    RuntimeEventKind::Agent(AgentEvent::Session(Progress::event(next))),
                )
                .await?;
        }
        Ok(())
    }
}
