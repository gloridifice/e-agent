use e_client::conversation::{Batch, Transcript};
use e_runtime::{
    AgentEvent,
    agent::{AgentStatus, InteractionEvent, SessionEvent, TimelineEvent},
    session_client::Attachment,
    shared_session::{
        ChildDecision, ChildReview, ChildTaskStatus, ServerMessage, Submission, Update,
    },
};

#[derive(Clone, Default)]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub controller: bool,
    pub busy: bool,
    pub mode: e_runtime::composer::ComposerMode,
    pub responding: bool,
    pub older: bool,
    pub queue: Vec<Submission>,
    pub review: Option<ChildReview>,
    pub children: Vec<ChildDecision>,
    pub tasks: Vec<ChildTaskStatus>,
    pub callbacks_paused: bool,
    pub follow_up: bool,
}

impl Chat {
    pub fn delivery(
        &self,
        requested: e_runtime::prompt_queue::PromptDelivery,
    ) -> e_runtime::prompt_queue::PromptDelivery {
        if self.mode == e_runtime::composer::ComposerMode::FollowUp {
            requested
        } else {
            e_runtime::prompt_queue::PromptDelivery::AfterTurn
        }
    }
}

pub(super) struct Projection {
    chat: Chat,
    transcript: Transcript,
}

impl Projection {
    pub fn new(a: Attachment) -> Self {
        let mut transcript = Transcript::remote(&a.conversation, &a.stream, a.binding);
        transcript.presentation.completion_time = |ms| {
            let at = chrono::DateTime::from_timestamp_millis(ms.try_into().ok()?)?;
            Some(at.with_timezone(&chrono::Local).format("%H:%M").to_string())
        };
        if let Some(page) = a.page {
            transcript.history(page.entries, page.before.is_some());
        }
        transcript.restoring = true;
        let chat = Chat {
            id: a.conversation,
            title: a.title,
            controller: a.control.controller,
            children: a.children,
            tasks: a.child_tasks,
            callbacks_paused: a.callbacks_paused,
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
    pub fn prepare(&self, intent: &mut e_runtime::session_client::Intent) {
        if let e_runtime::session_client::Intent::Act(e_runtime::shared_session::Action::Submit {
            delivery,
            ..
        }) = intent
        {
            *delivery = self.chat.delivery(*delivery);
        }
    }
    pub fn publish(&mut self, older: bool, reset: bool) -> (Box<Chat>, Batch) {
        self.chat.older = older && self.transcript.has_older;
        self.chat.busy = self.transcript.busy();
        self.chat.mode = self.transcript.composer.mode();
        self.chat.responding = self.chat.review.is_none()
            && self.chat.children.is_empty()
            && !self.transcript.replaying
            && self.transcript.responding();
        self.chat.queue.clone_from(&self.transcript.queue);
        let mut batch = self.transcript.publish(reset);
        if self.transcript.replaying {
            batch.origin = e_client::conversation::TranscriptOrigin::History;
        }
        (Box::new(self.chat.clone()), batch)
    }
    pub fn apply(&mut self, message: ServerMessage, replayed: bool) {
        self.transcript.replaying = replayed;
        match message {
            ServerMessage::History { entries, before } => {
                self.transcript.history(entries, before.is_some())
            }
            ServerMessage::Update { sequence, update } => match update {
                Update::Title(title) => self.chat.title = title,
                Update::Control(control) => self.chat.controller = control.controller,
                Update::Submissions(queue) => self.transcript.submissions(queue),
                Update::ChildDecisions(children) => self.chat.children = children,
                Update::ChildTask(task) => {
                    if let Some(old) = self.chat.tasks.iter_mut().find(|t| t.task == task.task) {
                        *old = task;
                    } else {
                        self.chat.tasks.push(task);
                    }
                }
                Update::CallbacksPaused(paused) => self.chat.callbacks_paused = paused,
                Update::ChildSettled {
                    task,
                    finished_unix_ms,
                    ..
                } => {
                    if finished_unix_ms.is_none() {
                        self.chat.tasks.retain(|t| t.task != task);
                    } else if let Some(row) = self.chat.tasks.iter_mut().find(|t| t.task == task) {
                        row.finished_unix_ms = finished_unix_ms;
                        row.retrying = false;
                    }
                }
                Update::CallbackEntered(results) => {
                    let entered: Vec<_> = results.iter().map(|row| row.task.clone()).collect();
                    self.transcript.callback(results, &self.chat.tasks);
                    self.chat.tasks.retain(|t| !entered.contains(&t.task));
                }
                Update::CallbackDiscarded(ids) => {
                    self.chat.tasks.retain(|t| !ids.contains(&t.task))
                }
                Update::CallbackSilence { remove, add } => {
                    self.transcript.callback_silence(remove, add)
                }
                Update::Agent(event) => self.agent(Some(sequence), event),
                Update::SubmissionEcho { submission, record } => {
                    self.transcript.echo(submission, record)
                }
                Update::Notice(text) => self.transcript.notice(text),
                Update::Failure(text) => self.transcript.failure(text),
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
        self.transcript.composer.observe_live(&event);
        match event {
            AgentEvent::Session(SessionEvent::Attached(session))
                if session.status == AgentStatus::Running =>
            {
                self.transcript.running()
            }
            AgentEvent::Session(SessionEvent::Status(AgentStatus::Running)) => {
                self.transcript.running()
            }
            AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle | AgentStatus::Error)) => {
                self.transcript.idle()
            }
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
                follow_up,
            }) => {
                self.chat.follow_up = follow_up;
                self.chat.review = Some(ChildReview::Questions {
                    request_id,
                    session_id,
                    questions,
                })
            }
            AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key }) if matches!(&self.chat.review, Some(ChildReview::Approval { review, .. }) if review.key == key) => {
                self.chat.review = None
            }
            AgentEvent::Interaction(InteractionEvent::QuestionResolved { request_id, .. }) if matches!(&self.chat.review, Some(ChildReview::Questions { request_id: id, .. }) if *id == request_id) => {
                self.chat.review = None
            }
            _ => (),
        }
    }
}
