use e_client::conversation::{Batch, Transcript};
use e_runtime::{
    AgentEvent,
    agent::{InteractionEvent, TimelineEvent},
    session_client::Attachment,
    shared_session::{ChildDecision, ChildReview, ServerMessage, Submission, Update},
};

#[derive(Clone, Default)]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub controller: bool,
    pub busy: bool,
    pub older: bool,
    pub queue: Vec<Submission>,
    pub review: Option<ChildReview>,
    pub children: Vec<ChildDecision>,
}

pub(super) struct Projection {
    chat: Chat,
    transcript: Transcript,
}

impl Projection {
    pub fn new(a: Attachment) -> Self {
        let mut transcript = Transcript::remote(&a.conversation, &a.stream, a.binding);
        if let Some(page) = a.page {
            transcript.history(page.entries, page.before.is_some());
        }
        transcript.restoring = true;
        let chat = Chat {
            id: a.conversation,
            title: a.title,
            controller: a.control.controller,
            children: a.children,
            ..Chat::default()
        };
        let mut state = Self { chat, transcript };
        for event in a.events {
            state.agent(None, event);
        }
        state.transcript.submissions(a.submissions);
        state.transcript.finish_restore();
        state
    }
    pub fn publish(&mut self, older: bool, reset: bool) -> (Box<Chat>, Batch) {
        self.chat.older = older && self.transcript.has_older;
        self.chat.busy = self.transcript.busy();
        self.chat.queue.clone_from(&self.transcript.queue);
        (
            Box::new(self.chat.clone()),
            self.transcript.publish(vec![], reset),
        )
    }
    pub fn apply(&mut self, message: ServerMessage) {
        match message {
            ServerMessage::History { entries, before } => {
                self.transcript.history(entries, before.is_some())
            }
            ServerMessage::Reply { .. } => self.transcript.replay_possible = false,
            ServerMessage::Update { sequence, update } => match update {
                Update::Title(title) => self.chat.title = title,
                Update::Control(control) => self.chat.controller = control.controller,
                Update::Submissions(queue) => self.transcript.submissions(queue),
                Update::ChildDecisions(children) => self.chat.children = children,
                Update::Agent(event) => self.agent(Some(sequence), event),
                Update::SubmissionEcho { submission, record } => {
                    self.transcript.echo(submission, record)
                }
                Update::Notice(text) | Update::Failure(text) => self.transcript.notice(text),
                Update::Binding(binding) => {
                    self.chat.review = None;
                    self.transcript.rebind(binding);
                }
                Update::Btw { sequence, exchange } => self.transcript.btw(sequence, exchange),
                _ => (),
            },
            ServerMessage::Error { message } => self.transcript.notice(message),
            _ => (),
        }
    }
    fn agent(&mut self, sequence: Option<u64>, event: AgentEvent) {
        match event {
            AgentEvent::Timeline(TimelineEvent::Append(mut record)) => {
                record.sequence = sequence;
                self.transcript.append(record);
            }
            AgentEvent::Timeline(TimelineEvent::Snapshot { records, .. }) => {
                for mut record in records {
                    record.sequence = None;
                    self.transcript.append(record);
                }
            }
            AgentEvent::Interaction(InteractionEvent::Approval {
                label,
                reason,
                review: Some(review),
                ..
            }) => {
                self.chat.review = Some(ChildReview::Approval {
                    label,
                    reason,
                    review,
                })
            }
            AgentEvent::Interaction(InteractionEvent::Question {
                request_id,
                session_id,
                questions,
            }) => {
                self.chat.review = Some(ChildReview::Questions {
                    request_id,
                    session_id,
                    questions,
                })
            }
            AgentEvent::Interaction(
                InteractionEvent::ApprovalWithdrawn { .. }
                | InteractionEvent::QuestionResolved { .. },
            ) => self.chat.review = None,
            _ => (),
        }
    }
}
