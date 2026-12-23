use crate::{
    operation::{Authorization, Target},
    AgentRequest, Binding, CommandEnvelope, OperationId, RuntimeCommand, RuntimeEventSender,
    COMMAND_CAPACITY,
};
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};
use tokio::sync::{mpsc, watch};

pub const CONTROL_CAPACITY: usize = 8;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitError {
    Full,
    Closed,
    Invalid,
}
impl std::fmt::Display for SubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Full => "Worker ingress overloaded",
            Self::Closed => "Worker ingress closed",
            Self::Invalid => "Invalid worker submission",
        })
    }
}
impl std::error::Error for SubmitError {}
impl<T> From<mpsc::error::TrySendError<T>> for SubmitError {
    fn from(e: mpsc::error::TrySendError<T>) -> Self {
        match e {
            mpsc::error::TrySendError::Full(_) => Self::Full,
            mpsc::error::TrySendError::Closed(_) => Self::Closed,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    Ordinary,
    Control,
    Stop,
}
impl Lane {
    pub fn of(command: &RuntimeCommand) -> Self {
        match command {
            RuntimeCommand::HostToolResponse(_) | RuntimeCommand::CancelSteer { .. } => {
                Self::Control
            }
            RuntimeCommand::Agent(request) => Self::of_agent(request),
            _ => Self::Ordinary,
        }
    }
    pub fn of_agent(command: &AgentRequest) -> Self {
        use crate::mcp::McpRequest;
        use AgentRequest::*;
        match command {
            Interrupt => Self::Stop,
            DecideApproval { .. }
            | ApprovalAnswer { .. }
            | AnswerQuestions { .. }
            | CancelQuestions { .. }
            | Mcp(
                McpRequest::Cancel { .. } | McpRequest::Reply { .. } | McpRequest::OpenUrl { .. },
            ) => Self::Control,
            _ => Self::Ordinary,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Link {
    Prompt,
    Steer,
    Other,
}
#[derive(Clone, Debug)]
pub struct SubmissionTicket {
    binding: Binding,
    operation: OperationId,
    link: Link,
    state: Arc<AtomicU8>,
}
impl SubmissionTicket {
    pub fn operation(&self) -> OperationId {
        self.operation
    }
    pub fn ordinary_prompt(&self) -> bool {
        self.link == Link::Prompt
    }
    pub fn pending(&self) -> bool {
        self.state.load(Ordering::Acquire) == 0
    }
    pub fn revoke_prompt(&self) -> bool {
        self.link == Link::Prompt
            && self
                .state
                .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }
    pub fn claim(&self) -> bool {
        self.state
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub fn retire(&self) {
        self.state.store(2, Ordering::Release);
    }
}
/// Extended binding-local envelope; the client command has no authority fields.
#[derive(Debug)]
pub struct Submission {
    pub envelope: CommandEnvelope,
    pub target: Target,
    pub authorization: Option<Authorization>,
    pub ticket: SubmissionTicket,
    pub linked: Option<SubmissionTicket>,
    pub accepted: tokio::time::Instant,
}
pub struct Ports {
    pub ordinary: mpsc::Receiver<Submission>,
    pub control: mpsc::Receiver<Submission>,
    pub stop: mpsc::Receiver<Submission>,
}
pub struct DispatchEndpoint {
    pub ports: Ports,
    pub events: RuntimeEventSender,
    pub shutdown: watch::Receiver<bool>,
}
type Tickets = std::sync::Mutex<Vec<SubmissionTicket>>;
#[derive(Clone)]
enum Transport {
    Ordered(mpsc::Sender<CommandEnvelope>),
    Scoped {
        binding: Binding,
        tickets: Arc<Tickets>,
        ordinary: mpsc::Sender<Submission>,
        control: mpsc::Sender<Submission>,
        stop: mpsc::Sender<Submission>,
    },
}
#[derive(Clone)]
pub struct CommandSender(Transport);
pub(crate) fn channels(binding: Binding) -> (CommandSender, Ports) {
    let (ordinary, a) = mpsc::channel(COMMAND_CAPACITY);
    let (control, b) = mpsc::channel(CONTROL_CAPACITY);
    let (stop, c) = mpsc::channel(1);
    (
        CommandSender(Transport::Scoped {
            binding,
            tickets: Arc::default(),
            ordinary,
            control,
            stop,
        }),
        Ports {
            ordinary: a,
            control: b,
            stop: c,
        },
    )
}
impl CommandSender {
    pub(crate) fn ordered(sender: mpsc::Sender<CommandEnvelope>) -> Self {
        Self(Transport::Ordered(sender))
    }
    pub async fn closed(&self) {
        match &self.0 {
            Transport::Ordered(tx) => tx.closed().await,
            Transport::Scoped { ordinary, .. } => ordinary.closed().await,
        }
    }
    pub fn is_closed(&self) -> bool {
        match &self.0 {
            Transport::Ordered(tx) => tx.is_closed(),
            Transport::Scoped { ordinary, .. } => ordinary.is_closed(),
        }
    }
    pub fn capacity(&self) -> usize {
        match &self.0 {
            Transport::Ordered(tx) => tx.capacity(),
            Transport::Scoped { ordinary, .. } => ordinary.capacity(),
        }
    }
    pub fn try_reserve(&self, lane: Lane) -> Result<CommandPermit<'_>, SubmitError> {
        Ok(CommandPermit(match &self.0 {
            Transport::Ordered(tx) => Permit::Ordered(tx.try_reserve()?),
            Transport::Scoped {
                binding,
                tickets,
                ordinary,
                control,
                stop,
            } => Permit::Scoped(
                *binding,
                tickets,
                lane,
                match lane {
                    Lane::Ordinary => ordinary,
                    Lane::Control => control,
                    Lane::Stop => stop,
                }
                .try_reserve()?,
            ),
        }))
    }
    pub fn try_submit(
        &self,
        envelope: CommandEnvelope,
        target: Target,
        authorization: Option<Authorization>,
        linked: Option<SubmissionTicket>,
    ) -> Result<Option<SubmissionTicket>, SubmitError> {
        self.try_reserve(Lane::of(&envelope.command))?.submit(
            envelope,
            target,
            authorization,
            linked,
        )
    }
    pub fn try_send(&self, envelope: CommandEnvelope) -> Result<(), SubmitError> {
        self.try_submit(envelope, Target::BindingOnly, None, None)
            .map(drop)
    }
    pub async fn send(&self, envelope: CommandEnvelope) -> Result<(), SubmitError> {
        match &self.0 {
            Transport::Ordered(tx) => CommandPermit(Permit::Ordered(
                tx.reserve().await.map_err(|_| SubmitError::Closed)?,
            ))
            .submit(envelope, Target::BindingOnly, None, None)
            .map(drop),
            Transport::Scoped { .. } => self.try_send(envelope),
        }
    }
    pub fn try_interrupt(&self, operation: OperationId, target: Target) -> Result<(), SubmitError> {
        let envelope = CommandEnvelope {
            operation,
            command: RuntimeCommand::Agent(AgentRequest::Interrupt),
        };
        self.try_submit(envelope, target, None, None).map(drop)
    }
    pub(crate) fn interrupt_admitted(
        &self,
        operation: OperationId,
        prompt: OperationId,
    ) -> Result<(), SubmitError> {
        let target = match self.0 {
            Transport::Ordered(_) => Target::BindingOnly,
            Transport::Scoped { .. } => Target::Prompt(prompt),
        };
        self.try_interrupt(operation, target)
    }
}
enum Permit<'a> {
    Ordered(mpsc::Permit<'a, CommandEnvelope>),
    Scoped(Binding, &'a Tickets, Lane, mpsc::Permit<'a, Submission>),
}
pub struct CommandPermit<'a>(Permit<'a>);
impl CommandPermit<'_> {
    pub fn submit(
        self,
        envelope: CommandEnvelope,
        target: Target,
        authorization: Option<Authorization>,
        linked: Option<SubmissionTicket>,
    ) -> Result<Option<SubmissionTicket>, SubmitError> {
        match self.0 {
            Permit::Ordered(p) => {
                if matches!(envelope.command, RuntimeCommand::NativeControl(_))
                    || authorization.is_some()
                    || linked.is_some()
                    || target != Target::BindingOnly
                {
                    return Err(SubmitError::Invalid);
                }
                p.send(envelope);
                Ok(None)
            }
            Permit::Scoped(binding, tickets, lane, p) => {
                let mut book = tickets.lock().map_err(|_| SubmitError::Closed)?;
                book.retain(|t| t.pending());
                let link_id = match (&envelope.command, target) {
                    (RuntimeCommand::Agent(AgentRequest::Interrupt), Target::Prompt(id)) => {
                        Some(id)
                    }
                    (RuntimeCommand::CancelSteer { target }, _) => Some(*target),
                    _ => None,
                };
                let linked =
                    linked.or_else(|| book.iter().find(|t| Some(t.operation) == link_id).cloned());
                if lane != Lane::of(&envelope.command)
                    || authorization
                        .as_ref()
                        .is_some_and(|a| !a.valid_for(binding, envelope.operation))
                {
                    return Err(SubmitError::Invalid);
                }
                if let Some(t) = &linked {
                    if t.binding != binding
                        || !match (&envelope.command, target) {
                            (
                                RuntimeCommand::Agent(AgentRequest::Interrupt),
                                Target::Prompt(id),
                            ) => t.operation == id && t.link == Link::Prompt,
                            (RuntimeCommand::CancelSteer { target }, _) => {
                                t.operation == *target && t.link == Link::Steer
                            }
                            _ => false,
                        }
                    {
                        return Err(SubmitError::Invalid);
                    }
                }
                let link = match &envelope.command {
                    RuntimeCommand::Agent(AgentRequest::Input { .. }) => Link::Prompt,
                    RuntimeCommand::Agent(AgentRequest::Steer { .. }) => Link::Steer,
                    _ => Link::Other,
                };
                let ticket = SubmissionTicket {
                    binding,
                    operation: envelope.operation,
                    link,
                    state: Arc::new(AtomicU8::new(0)),
                };
                if link != Link::Other {
                    book.push(ticket.clone());
                }
                drop(book);
                p.send(Submission {
                    envelope,
                    target,
                    authorization,
                    ticket: ticket.clone(),
                    linked,
                    accepted: tokio::time::Instant::now(),
                });
                Ok(Some(ticket))
            }
        }
    }
}
