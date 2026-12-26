use std::{io, sync::Arc};

use super::{invalid, SessionClient};
use crate::{
    mcp::{McpEvent, McpRequest},
    shared_session::{
        Action, ClientMessage, Control, ServerMessage, Update, WorkspaceTrustKey,
        WorkspaceTrustReview,
    },
    Binding,
};

#[derive(Clone, Debug)]
pub struct RequestKey {
    incarnation: Arc<()>,
    id: u64,
}

impl RequestKey {
    pub fn id(&self) -> u64 {
        self.id
    }
}

impl PartialEq for RequestKey {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && Arc::ptr_eq(&self.incarnation, &other.incarnation)
    }
}
impl Eq for RequestKey {}

#[derive(Debug)]
pub enum SendError {
    Unsent(io::Error),
    Unknown(RequestKey, io::Error),
}

/// A mutation that may have reached the actor. Keep the original draft until
/// a correlated reply. Losing this owner without a reply is *not* rejection:
/// reconnect for state, never replay the request.
#[derive(Debug)]
#[must_use]
pub struct PendingWrite {
    pub key: RequestKey,
    /// Retire the connection after recording the pending owner when present.
    pub failure: Option<io::Error>,
}

impl PendingWrite {
    /// Classify a request or staged-file commit. Only `Err` is definitely unsent.
    pub fn track(result: Result<RequestKey, SendError>) -> io::Result<Self> {
        match result {
            Ok(key) => Ok(Self { key, failure: None }),
            Err(SendError::Unknown(key, error)) => Ok(Self {
                key,
                failure: Some(error),
            }),
            Err(SendError::Unsent(error)) => Err(error),
        }
    }
}

pub enum Intent {
    Act(Action),
    TakeControl,
    Confirm { original: RequestKey, proceed: bool },
}

enum Expected {
    StopMain,
    Withdrawal,
    Ordinary,
    Submit,
    Branch,
    Choices,
    Shell,
    Mcp {
        local: String,
        continuation: bool,
        cancel: bool,
    },
}

struct Awaiting {
    id: u64,
    expected: Expected,
    generation: u64,
    binding: Option<Binding>,
}

#[cfg(feature = "lan")]
pub struct StagedFiles {
    key: RequestKey,
    request: Awaiting,
    message: ClientMessage,
    batch: u64,
}

pub(super) struct Requests {
    incarnation: Arc<()>,
    last_id: u64,
    control: Control,
    binding: Option<Binding>,
    replies: Vec<Awaiting>,
    recovery: Option<u64>,
    workspace_trust: Option<WorkspaceTrustKey>,
    shell: Option<(u64, u64)>,
    mcp: Option<String>,
}

impl Requests {
    pub(super) fn new(control: Control, binding: Option<Binding>) -> Self {
        Self {
            incarnation: Arc::new(()),
            last_id: 0,
            control,
            binding,
            replies: vec![],
            recovery: None,
            workspace_trust: None,
            shell: None,
            mcp: None,
        }
    }

    pub(super) fn binding(&self) -> Option<Binding> {
        self.binding
    }

    fn key(&self, id: u64) -> RequestKey {
        RequestKey {
            incarnation: self.incarnation.clone(),
            id,
        }
    }

    fn prepare(&self, intent: Intent) -> io::Result<(ClientMessage, Awaiting)> {
        let generation = self.control.generation;
        let binding = self.binding;
        let id = self
            .last_id
            .checked_add(1)
            .ok_or_else(|| invalid("session request IDs exhausted"))?;
        let action = match intent {
            Intent::TakeControl => None,
            _ if !self.control.controller => return Err(invalid("session is read-only")),
            Intent::Confirm { original, proceed }
                if self
                    .recovery
                    .is_some_and(|request| self.key(request) == original) =>
            {
                Some(Action::ConfirmRecovery {
                    request: original.id,
                    proceed,
                })
            }
            Intent::Confirm { .. } | Intent::Act(Action::ConfirmRecovery { .. }) => {
                return Err(invalid("stale session recovery"))
            }
            Intent::Act(_) if self.recovery.is_some() => {
                return Err(invalid("session recovery pending"))
            }
            Intent::Act(Action::DecideWorkspaceTrust { key, .. })
                if self.workspace_trust != Some(key) =>
            {
                return Err(invalid("stale workspace trust decision"))
            }
            Intent::Act(action) => Some(action),
        };
        let expected = match &action {
            Some(Action::Mcp { request }) => {
                if binding.is_none()
                    || request.id().len() > 96
                    || self
                        .replies
                        .iter()
                        .filter(|r| matches!(r.expected, Expected::Mcp { .. }))
                        .count()
                        >= 4
                {
                    return Err(invalid("unavailable or busy MCP binding"));
                }
                if request.is_continuation() && self.mcp.as_deref() != Some(request.id()) {
                    return Err(invalid("stale MCP continuation"));
                }
                Expected::Mcp {
                    local: request.id().to_owned(),
                    continuation: request.is_continuation(),
                    cancel: matches!(request, McpRequest::Cancel { .. }),
                }
            }
            Some(Action::StopMain)
                if !self
                    .replies
                    .iter()
                    .any(|r| matches!(r.expected, Expected::StopMain)) =>
            {
                Expected::StopMain
            }
            _ if self
                .replies
                .iter()
                .any(|r| !matches!(r.expected, Expected::Mcp { .. })) =>
            {
                return Err(invalid("session acknowledgment pending"))
            }
            Some(Action::Submit { .. }) => Expected::Submit,
            Some(Action::Branch { .. }) => Expected::Branch,
            Some(Action::BranchChoices) => Expected::Choices,
            Some(Action::WithdrawAsap {
                confirmation: None, ..
            }) => Expected::Withdrawal,
            Some(Action::AcquireLocalShell) if self.shell.is_some() => {
                return Err(invalid("local shell already held"))
            }
            Some(Action::AcquireLocalShell) => Expected::Shell,
            _ => Expected::Ordinary,
        };
        let message = match action {
            Some(action) => ClientMessage::Act {
                generation,
                id,
                binding,
                action,
            },
            None => ClientMessage::TakeControl { generation, id },
        };
        Ok((
            message,
            Awaiting {
                id,
                expected,
                generation,
                binding,
            },
        ))
    }

    pub(super) fn update(&mut self, update: &Update) {
        let changed = match update {
            Update::Control(control) => {
                let changed = self.control.generation != control.generation
                    || self.control.controller != control.controller;
                self.control = *control;
                changed
            }
            Update::Binding(binding) => std::mem::replace(&mut self.binding, *binding) != *binding,
            _ => false,
        };
        if changed {
            self.recovery = None;
            self.workspace_trust = None;
            self.mcp = None;
        }
    }

    pub(super) fn private(
        &mut self,
        message: &mut ServerMessage,
    ) -> io::Result<Option<RequestKey>> {
        let id = match message {
            ServerMessage::Reply { id, .. }
            | ServerMessage::Branched { id, .. }
            | ServerMessage::WithdrawalRequired { id, .. }
            | ServerMessage::BranchChoices { id, .. }
            | ServerMessage::RecoveryRequired { id } => *id,
            ServerMessage::WorkspaceTrustRequired { review }
                if self.control.controller
                    && self.control.generation == review.generation
                    && self.binding == review.source
                    && self.workspace_trust.is_none()
                    && WorkspaceTrustReview::reviewable_path(&review.workspace) =>
            {
                self.workspace_trust = Some(review.key);
                return Ok(None);
            }
            ServerMessage::WorkspaceTrustWithdrawn { key } => {
                if self.workspace_trust == Some(*key) {
                    self.workspace_trust = None;
                }
                return Ok(None);
            }
            ServerMessage::Mcp { binding, event }
                if self.binding == Some(*binding) && self.control.controller =>
            {
                let owner = self
                    .mcp
                    .as_ref()
                    .ok_or_else(|| invalid("unowned MCP result"))?;
                if !matches!(event, McpEvent::Saved { .. })
                    && event.request_id_mut().as_deref() != Some(owner)
                {
                    return Err(invalid("incorrect MCP owner"));
                }
                if matches!(event, McpEvent::Finished { .. }) {
                    self.mcp = None;
                }
                return Ok(None);
            }
            _ => return Err(invalid("unexpected session message or sequence gap")),
        };
        let index = self
            .replies
            .iter()
            .position(|r| r.id == id)
            .ok_or_else(|| invalid("unsolicited session reply"))?;
        let request = self.replies.swap_remove(index);
        let current = request.generation == self.control.generation
            && request.binding == self.binding
            && self.control.controller;
        match (message, request.expected) {
            (ServerMessage::RecoveryRequired { .. }, Expected::Submit) if current => {
                self.recovery = Some(id)
            }
            (ServerMessage::WithdrawalRequired { .. }, Expected::Withdrawal)
            | (ServerMessage::Branched { .. }, Expected::Branch)
            | (ServerMessage::BranchChoices { .. }, Expected::Choices)
                if current => {}
            (ServerMessage::Reply { error: Some(_), .. }, _) => (),
            (ServerMessage::Reply { .. }, Expected::Shell) if current => {
                self.shell = Some((request.generation, id))
            }
            (
                ServerMessage::Reply { .. },
                Expected::Mcp {
                    local,
                    continuation,
                    cancel,
                },
            ) if current => {
                if cancel {
                    self.mcp = None;
                } else if !continuation {
                    self.mcp = Some(local);
                }
            }
            (
                ServerMessage::Reply { .. },
                Expected::Ordinary | Expected::Submit | Expected::Withdrawal | Expected::StopMain,
            ) => (),
            _ => return Err(invalid("wrong session reply class or owner")),
        }
        Ok(Some(self.key(id)))
    }
}

impl SessionClient {
    pub async fn request(&mut self, intent: Intent) -> Result<RequestKey, SendError> {
        self.ready().map_err(SendError::Unsent)?;
        let (message, request) = self.requests.prepare(intent).map_err(SendError::Unsent)?;
        let result = self.write(&message).await;
        self.record_write(request, &message, result)
    }

    #[cfg(feature = "lan")]
    pub fn remote_stream(
        &self,
        connection: impl Into<crate::lan::visit::Transport>,
        workspace: &str,
    ) -> io::Result<u64> {
        self.stream_on(&connection.into(), workspace)
    }

    #[cfg(feature = "lan")]
    fn stream_on(
        &self,
        connection: &crate::lan::visit::Transport,
        workspace: &str,
    ) -> io::Result<u64> {
        self.remote
            .as_ref()
            .filter(|(owner, root, _)| !self.retired && owner.same(connection) && root == workspace)
            .map(|(_, _, index)| *index)
            .ok_or_else(|| invalid("wrong remote subscription"))
    }

    #[cfg(feature = "lan")]
    pub async fn request_files(
        &mut self,
        connection: &quinn::Connection,
        workspace: &str,
        intent: Intent,
        files: Vec<(
            u64,
            crate::remote_resources::UploadKind,
            crate::remote_resources::UploadSource,
        )>,
        live: impl Fn() -> bool,
    ) -> Result<RequestKey, SendError> {
        let staged = self
            .stage_files(connection.into(), workspace, intent, files)
            .await
            .map_err(SendError::Unsent)?;
        if !live() {
            return Err(SendError::Unsent(invalid("workspace retired")));
        }
        self.commit_files(staged).await
    }

    /// This future owns no interactive reader or writer. An intervening action
    /// invalidates its submission fence rather than waiting for the upload.
    #[cfg(feature = "lan")]
    pub fn stage_files(
        &self,
        connection: crate::lan::visit::Transport,
        workspace: &str,
        intent: Intent,
        files: Vec<(
            u64,
            crate::remote_resources::UploadKind,
            crate::remote_resources::UploadSource,
        )>,
    ) -> impl std::future::Future<Output = io::Result<StagedFiles>> + Send + 'static {
        let start = self.ready().and_then(|_| {
            let session = self.stream_on(&connection, workspace)?;
            let (message, request) = self.requests.prepare(intent)?;
            if !matches!(request.expected, Expected::Submit) {
                return Err(invalid("attachments require a submission"));
            }
            Ok((session, self.requests.key(request.id), message, request))
        });
        async move {
            let (session, key, message, request) = start?;
            let batch = crate::lan::streams::upload(
                &connection,
                session,
                request.id,
                request.generation,
                request.binding,
                files,
            )
            .await
            .map_err(|_| io::Error::other("attachment upload failed"))?;
            Ok(StagedFiles {
                key,
                request,
                message,
                batch,
            })
        }
    }

    #[cfg(feature = "lan")]
    pub async fn commit_files(&mut self, staged: StagedFiles) -> Result<RequestKey, SendError> {
        use super::remote::VisitorFrame;
        self.ready().map_err(SendError::Unsent)?;
        let StagedFiles {
            key,
            request,
            message,
            batch,
        } = staged;
        let current = &self.requests;
        if current.key(request.id) != key
            || current.last_id.checked_add(1) != Some(request.id)
            || !current.control.controller
            || current.control.generation != request.generation
            || current.binding != request.binding
            || current.recovery.is_some()
        {
            return Err(SendError::Unsent(invalid("upload lost ownership")));
        }
        let frame = VisitorFrame::Files {
            batch,
            message: &message,
        };
        let result = self.write(&frame).await;
        self.record_write(request, &message, result)
    }

    fn record_write(
        &mut self,
        request: Awaiting,
        message: &ClientMessage,
        result: io::Result<()>,
    ) -> Result<RequestKey, SendError> {
        let key = self.requests.key(request.id);
        match result {
            Err(error) if self.retired => return Err(SendError::Unknown(key, error)),
            Err(error) => return Err(SendError::Unsent(error)),
            Ok(()) => (),
        }
        self.requests.last_id = request.id;
        self.requests.recovery = None;
        if matches!(
            message,
            ClientMessage::Act {
                action: Action::DecideWorkspaceTrust { .. },
                ..
            }
        ) {
            self.requests.workspace_trust = None;
        }
        self.requests.replies.push(request);
        Ok(key)
    }

    pub async fn assignment_input(&mut self, pending: bool) -> io::Result<()> {
        self.ready()?;
        let control = self.requests.control;
        if control.controller {
            self.write(&ClientMessage::AssignmentInput {
                generation: control.generation,
                pending,
            })
            .await?;
        }
        Ok(())
    }

    pub async fn release_shell(&mut self, key: &RequestKey) -> io::Result<()> {
        self.ready()?;
        let (generation, hold) = self
            .requests
            .shell
            .filter(|(_, hold)| &self.requests.key(*hold) == key)
            .ok_or_else(|| invalid("stale local shell release"))?;
        self.write(&ClientMessage::ReleaseLocalShell { generation, hold })
            .await?;
        self.requests.shell = None;
        Ok(())
    }

    pub async fn detach(mut self) -> io::Result<()> {
        self.ready()?;
        self.write(&ClientMessage::Detach).await
    }
}
