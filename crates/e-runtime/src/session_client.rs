//! Per-stream conversation subscriptions. Only same-user IPC advertises prompt sections.
use std::{io, path::PathBuf, time::Duration};

use crate::{
    agent::ModelSelection,
    session_diagnostics::Phase,
    session_frame::{Reader, Writer},
    shared_session::{
        AttachMode, ChildDecision, ChildTaskStatus, ClientMessage, Control, Cursor, HistoryEntry,
        ServerMessage, Submission, MAX_SNAPSHOT_FRAMES,
    },
    AgentEvent, BackendId, Binding,
};

#[cfg(feature = "local")]
use crate::{local_ipc::Connection, shared_session::AttachTarget};
pub mod remote;
mod requests;
#[cfg(feature = "lan")]
pub use requests::StagedFiles;
pub use requests::{Intent, PendingWrite, RequestKey, SendError};

const WRITE_TIMEOUT: Duration = Duration::from_secs(3);
const ATTACH_TIMEOUT: Duration = Duration::from_secs(15);

/// Read the policy of the service owning this state root, not the client's config.
#[cfg(feature = "local")]
pub async fn permission_level(
    endpoint: &crate::local_ipc::Endpoint,
) -> io::Result<crate::PermissionLevel> {
    tokio::time::timeout(WRITE_TIMEOUT, async {
        let mut connection = endpoint.connect().await?;
        connection.send(&ClientMessage::ReadPermissionLevel).await?;
        connection
            .recv::<Result<crate::PermissionLevel, String>>()
            .await?
            .ok_or_else(|| invalid("Missing permission setting"))?
            .map_err(io::Error::other)
    })
    .await?
}

#[cfg(feature = "local")]
pub async fn prompt_settings(
    endpoint: &crate::local_ipc::Endpoint,
    frontend: crate::prompt::Frontend,
) -> io::Result<crate::prompt::Settings> {
    tokio::time::timeout(WRITE_TIMEOUT, async {
        let mut connection = endpoint.connect().await?;
        connection
            .send(&ClientMessage::ReadPrompts { frontend })
            .await?;
        connection
            .recv::<Result<crate::prompt::Settings, String>>()
            .await?
            .ok_or_else(|| invalid("Missing prompt settings"))?
            .map_err(io::Error::other)
    })
    .await?
}

#[cfg(feature = "local")]
pub enum Advertisement {
    Standard,
    Prompts(crate::prompt::Frontend, crate::prompt::Publish),
}

pub struct HistoryPage {
    pub before: Option<u64>,
    pub entries: Vec<HistoryEntry>,
}

pub struct Attachment {
    pub conversation: String,
    pub stream: String,
    pub backend: BackendId,
    pub route: Option<ModelSelection>,
    pub cwd: PathBuf,
    pub title: String,
    pub seed_draft: Option<String>,
    pub worktree_discovery_us: Option<u64>,
    pub worktree_count: u32,
    pub permissions: crate::Permissions,
    pub control: Control,
    pub binding: Option<Binding>,
    /// None means resume. Keep the existing projection, including its binding.
    pub page: Option<HistoryPage>,
    pub events: Vec<AgentEvent>,
    pub children: Vec<ChildDecision>,
    pub child_tasks: Vec<ChildTaskStatus>,
    pub callbacks_paused: bool,
    pub submissions: Vec<Submission>,
    replay_through: u64,
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

#[derive(Debug)]
struct ServiceFailure(String);

impl std::fmt::Display for ServiceFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "e-server: {}", self.0)
    }
}

impl std::error::Error for ServiceFailure {}

pub fn reconnectable(error: &io::Error) -> bool {
    !error
        .get_ref()
        .is_some_and(|source| source.is::<ServiceFailure>())
}

async fn receive(reader: &mut Reader) -> io::Result<ServerMessage> {
    match reader.recv().await? {
        None => Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "e-server disconnected",
        )),
        Some(ServerMessage::Error { message }) => Err(io::Error::other(ServiceFailure(message))),
        Some(message) => Ok(message),
    }
}

fn validate_page(
    entries: &[HistoryEntry],
    before: Option<u64>,
    exclusive: Option<u64>,
    watermark: Option<u64>,
) -> io::Result<()> {
    if before == Some(0)
        || before.is_some_and(|next| {
            exclusive.is_some_and(|limit| next >= limit) || watermark.is_some_and(|end| next > end)
        })
        || entries
            .windows(2)
            .any(|pair| pair[0].sequence >= pair[1].sequence)
        || entries.iter().any(|entry| {
            use crate::shared_session::HistoryFact;
            entry.sequence == 0
                || matches!(&entry.fact, HistoryFact::Tool { facts, .. } | HistoryFact::ToolSnapshot { facts, .. } if !facts.valid())
                || before.is_some_and(|next| entry.sequence < next)
                || exclusive.is_some_and(|limit| entry.sequence >= limit)
                || watermark.is_some_and(|end| entry.sequence > end)
        })
    {
        return Err(invalid("inconsistent session history page"));
    }
    Ok(())
}

#[cfg(feature = "local")]
pub async fn attach(
    connection: Connection,
    target: AttachTarget,
    advertisement: Advertisement,
) -> io::Result<(SessionClient, Attachment)> {
    attach_local(connection, target, advertisement, None).await
}

#[cfg(feature = "local")]
async fn attach_local(
    connection: Connection,
    target: AttachTarget,
    advertisement: Advertisement,
    previous: Option<[u8; 16]>,
) -> io::Result<(SessionClient, Attachment)> {
    use rand::RngCore;
    let span = connection.diagnostic_span(Phase::AttachRejected);
    let (mut reader, mut writer) = connection.split();
    let mut local_link = None;
    let request = match advertisement {
        Advertisement::Standard => ClientMessage::Attach { target },
        Advertisement::Prompts(frontend, _) => {
            let mut current = [0; 16];
            rand::rngs::OsRng
                .try_fill_bytes(&mut current)
                .map_err(|_| io::Error::other("Cannot establish local subscription identity"))?;
            local_link = Some(current);
            ClientMessage::AttachWithPrompts {
                target,
                frontend,
                continuity: Some(crate::shared_session::LocalContinuity { current, previous }),
            }
        }
    };
    let result = async {
        tokio::time::timeout(WRITE_TIMEOUT, writer.send(&request)).await??;
        if let Advertisement::Prompts(_, publish) = advertisement {
            let settings =
                tokio::time::timeout(ATTACH_TIMEOUT, reader.recv::<crate::prompt::Settings>())
                    .await??
                    .ok_or_else(|| invalid("Missing registration settings"))?;
            let sections = publish(&settings).map_err(invalid)?;
            tokio::time::timeout(WRITE_TIMEOUT, writer.send(&sections)).await??;
        }
        let expected = match &request {
            ClientMessage::Attach {
                target:
                    AttachTarget::Existing {
                        conversation,
                        cursor,
                    },
            }
            | ClientMessage::AttachWithPrompts {
                target:
                    AttachTarget::Existing {
                        conversation,
                        cursor,
                    },
                ..
            } => Some((conversation.as_str(), cursor.as_ref())),
            _ => None,
        };
        tokio::time::timeout(ATTACH_TIMEOUT, preamble(&mut reader, expected)).await?
    }
    .await;
    let (cursor, attachment, mode) = match result {
        Ok(result) => result,
        Err(error) => {
            span.finish(false);
            return Err(error);
        }
    };
    span.finish_as(mode, true);
    let (mut client, attachment) = subscribed(reader, writer, cursor, attachment);
    client.local_link = local_link;
    Ok((client, attachment))
}

fn subscribed(
    reader: Reader,
    writer: Writer,
    cursor: Cursor,
    attachment: Attachment,
) -> (SessionClient, Attachment) {
    (
        SessionClient {
            #[cfg(feature = "local")]
            local_link: None,
            #[cfg(feature = "lan")]
            remote: None,
            reader,
            writer,
            cursor,
            conversation: attachment.conversation.clone(),
            requests: requests::Requests::new(attachment.control, attachment.binding),
            replay_through: attachment.replay_through,
            pending: None,
            older: false,
            retired: false,
        },
        attachment,
    )
}

async fn preamble(
    reader: &mut Reader,
    expected: Option<(&str, Option<&Cursor>)>,
) -> io::Result<(Cursor, Attachment, Phase)> {
    let ServerMessage::Attached {
        conversation,
        backend,
        route,
        cwd,
        title,
        seed_draft,
        stream,
        mode,
        sequence,
        replay_through,
        control,
        binding,
        before,
        worktree_discovery_us,
        worktree_count,
        permissions,
    } = receive(reader).await?
    else {
        return Err(invalid("expected session attachment"));
    };
    if expected.is_some_and(|(id, _)| id != conversation) {
        return Err(invalid("wrong session identity"));
    }
    let requested = expected.and_then(|(_, cursor)| cursor);
    if conversation.is_empty() || stream.is_empty() {
        return Err(invalid("missing session identity"));
    }
    if replay_through < sequence
        || matches!(mode, AttachMode::Snapshot { .. }) && replay_through != sequence
    {
        return Err(invalid("inconsistent session replay boundary"));
    }
    let mut attachment = Attachment {
        conversation,
        stream: stream.clone(),
        backend,
        route,
        cwd,
        title,
        seed_draft,
        control,
        binding,
        worktree_discovery_us,
        worktree_count,
        permissions,
        page: None,
        events: Vec::new(),
        children: Vec::new(),
        child_tasks: Vec::new(),
        callbacks_paused: false,
        submissions: Vec::new(),
        replay_through,
    };
    let cursor = Cursor {
        stream,
        sequence,
        before,
    };
    let (watermark, count) = match mode {
        AttachMode::Resume
            if requested.is_some_and(|c| {
                c.stream == cursor.stream && c.sequence == sequence && c.before == before
            }) =>
        {
            return Ok((cursor, attachment, Phase::AttachResume))
        }
        AttachMode::Initial if requested.is_none() && sequence == 0 => (None, 0),
        AttachMode::Snapshot {
            durable_through,
            state_events,
        } if state_events <= MAX_SNAPSHOT_FRAMES => (Some(durable_through), state_events),
        _ => return Err(invalid("inconsistent session attachment mode or cursor")),
    };
    let ServerMessage::History {
        before: next,
        entries,
    } = receive(reader).await?
    else {
        return Err(invalid("expected session history"));
    };
    if next != before {
        return Err(invalid("mismatched initial history cursor"));
    }
    validate_page(&entries, before, None, watermark)?;
    attachment.page = Some(HistoryPage { before, entries });
    let (mut children, mut tasks, mut submissions) = (None, None, None);
    for _ in 0..count {
        match receive(reader).await? {
            ServerMessage::SnapshotEvent { event } => attachment.events.push(event),
            ServerMessage::SnapshotChildDecisions { decisions }
                if binding.is_some() && children.is_none() =>
            {
                children = Some(decisions)
            }
            ServerMessage::SnapshotChildTasks {
                tasks: active,
                callbacks_paused,
            } if tasks.is_none() => {
                attachment.callbacks_paused = callbacks_paused;
                tasks = Some(active)
            }
            ServerMessage::SnapshotSubmissions { entries } if submissions.is_none() => {
                submissions = Some(entries)
            }
            _ => return Err(invalid("invalid session snapshot section")),
        }
    }
    attachment.children = children.unwrap_or_default();
    attachment.child_tasks = tasks.unwrap_or_default();
    attachment.submissions = submissions.unwrap_or_default();
    let mode = if watermark.is_some() {
        Phase::AttachSnapshot
    } else {
        Phase::AttachInitial
    };
    Ok((cursor, attachment, mode))
}

pub struct SessionClient {
    #[cfg(feature = "local")]
    local_link: Option<[u8; 16]>,
    #[cfg(feature = "lan")]
    remote: Option<(crate::lan::visit::Transport, String, u64)>,
    reader: Reader,
    writer: Writer,
    cursor: Cursor,
    conversation: String,
    requests: requests::Requests,
    replay_through: u64,
    pending: Option<(std::sync::Arc<()>, Advance)>,
    older: bool,
    retired: bool,
}

enum Advance {
    Private,
    Update(u64),
    History(Option<u64>),
}

pub struct DeliveryToken(std::sync::Arc<()>);

pub struct Delivery {
    pub request: Option<RequestKey>,
    pub message: ServerMessage,
    pub replayed: bool,
    pub token: DeliveryToken,
}

#[derive(Clone)]
pub struct ResumePoint {
    #[cfg(feature = "local")]
    local_link: Option<[u8; 16]>,
    conversation: String,
    cursor: Option<Cursor>,
    binding: Option<Binding>,
}

impl ResumePoint {
    /// A possibly delivered decision requires the server's current pending set,
    /// not a transient replay of the previous review.
    pub fn require_snapshot(&mut self) {
        self.cursor = None;
    }

    #[cfg(feature = "local")]
    pub async fn reconnect(
        &self,
        connection: Connection,
        advertisement: Advertisement,
    ) -> io::Result<(SessionClient, Attachment)> {
        let target = AttachTarget::Existing {
            conversation: self.conversation.clone(),
            cursor: self.cursor.clone(),
        };
        let (client, attachment) =
            attach_local(connection, target, advertisement, self.local_link).await?;
        Ok(self.restore_binding(client, attachment))
    }

    fn restore_binding(
        &self,
        mut client: SessionClient,
        mut attachment: Attachment,
    ) -> (SessionClient, Attachment) {
        if attachment.page.is_none() {
            attachment.binding = self.binding;
            client.requests = requests::Requests::new(attachment.control, self.binding);
        }
        (client, attachment)
    }
}

impl SessionClient {
    pub fn resume_point(&self) -> ResumePoint {
        ResumePoint {
            #[cfg(feature = "local")]
            local_link: self.local_link,
            conversation: self.conversation.clone(),
            cursor: self.cursor(),
            binding: self.requests.binding(),
        }
    }

    /// A replacement projection is authoritative only after its replay prefix.
    pub fn synchronized_stream(&self) -> Option<&str> {
        (self.pending.is_none() && self.cursor.sequence >= self.replay_through)
            .then_some(&self.cursor.stream)
    }

    pub fn can_page(&self) -> bool {
        !self.older && self.cursor.before.is_some() && self.ready().is_ok()
    }

    /// A failed application must reopen without a cursor, never resume a partial projection.
    pub fn cursor(&self) -> Option<Cursor> {
        self.pending.is_none().then(|| self.cursor.clone())
    }

    fn ready(&self) -> io::Result<()> {
        if self.retired || self.pending.is_some() {
            return Err(invalid(
                "subscription is retired or awaiting delivery commit",
            ));
        }
        Ok(())
    }

    pub async fn older(&mut self) -> io::Result<()> {
        self.ready()?;
        let before = self
            .cursor
            .before
            .filter(|_| !self.older)
            .ok_or_else(|| invalid("history is exhausted or pending"))?;
        self.write(&ClientMessage::Older { before }).await?;
        self.older = true;
        Ok(())
    }

    async fn write(&mut self, message: &impl serde::Serialize) -> io::Result<()> {
        self.retired = true;
        let result = tokio::time::timeout(WRITE_TIMEOUT, self.writer.send(message)).await?;
        self.retired = self.writer.failed();
        result
    }

    pub async fn next(&mut self) -> io::Result<Delivery> {
        self.ready()?;
        let message = receive(&mut self.reader).await;
        self.retired = true;
        let mut message = message?;
        let mut request = None;
        let advance = match &message {
            ServerMessage::Update { sequence, update }
                if self.cursor.sequence.checked_add(1) == Some(*sequence) =>
            {
                self.requests.update(update);
                Advance::Update(*sequence)
            }
            ServerMessage::History { before, entries } if self.older => {
                validate_page(entries, *before, self.cursor.before, None)?;
                Advance::History(*before)
            }
            ServerMessage::HistoryUnavailable { before, .. }
                if self.older && Some(*before) == self.cursor.before =>
            {
                Advance::History(self.cursor.before)
            }
            _ => {
                request = self.requests.private(&mut message)?;
                Advance::Private
            }
        };
        let replayed =
            matches!(advance, Advance::Update(sequence) if sequence <= self.replay_through);
        let token = DeliveryToken(std::sync::Arc::new(()));
        self.pending = Some((token.0.clone(), advance));
        self.retired = false;
        Ok(Delivery {
            message,
            replayed,
            token,
            request,
        })
    }

    pub fn commit(&mut self, token: DeliveryToken) -> io::Result<()> {
        let (_, advance) = self
            .pending
            .take_if(|(owner, _)| std::sync::Arc::ptr_eq(owner, &token.0))
            .ok_or_else(|| invalid("stale session delivery"))?;
        match advance {
            Advance::Private => (),
            Advance::Update(sequence) => self.cursor.sequence = sequence,
            Advance::History(before) => {
                self.cursor.before = before;
                self.older = false;
            }
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "local"))]
mod tests;
