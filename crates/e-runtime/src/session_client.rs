//! Same-user conversation subscription. Presence watches use a separate connection.
use std::{io, path::PathBuf, time::Duration};

use crate::{
    agent::ModelSelection,
    local_ipc::{Connection, Reader, Writer},
    shared_session::{
        AttachMode, AttachTarget, ChildDecision, ChildTaskStatus, ClientMessage, Control, Cursor,
        HistoryEntry, ServerMessage, Submission, MAX_SNAPSHOT_FRAMES,
    },
    AgentEvent, BackendId, Binding,
};

const WRITE_TIMEOUT: Duration = Duration::from_secs(3);
const ATTACH_TIMEOUT: Duration = Duration::from_secs(15);

pub enum Advertisement {
    Standard,
    Charts,
}

pub struct HistoryPage {
    pub before: Option<u64>,
    pub entries: Vec<HistoryEntry>,
}

pub struct Attachment {
    pub conversation: String,
    pub backend: BackendId,
    pub route: Option<ModelSelection>,
    pub cwd: PathBuf,
    pub title: String,
    pub seed_draft: Option<String>,
    pub worktree_discovery_us: Option<u64>,
    pub control: Control,
    pub binding: Option<Binding>,
    /// None means resume. Keep the existing projection, including its binding.
    pub page: Option<HistoryPage>,
    pub events: Vec<AgentEvent>,
    pub children: Vec<ChildDecision>,
    pub child_tasks: Vec<ChildTaskStatus>,
    pub submissions: Vec<Submission>,
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

async fn receive(reader: &mut Reader) -> io::Result<ServerMessage> {
    match reader.recv().await? {
        None => Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "e-server disconnected",
        )),
        Some(ServerMessage::Error { message }) => Err(io::Error::other(message)),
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
            entry.sequence == 0
                || before.is_some_and(|next| entry.sequence < next)
                || exclusive.is_some_and(|limit| entry.sequence >= limit)
                || watermark.is_some_and(|end| entry.sequence > end)
        })
    {
        return Err(invalid("inconsistent session history page"));
    }
    Ok(())
}

pub async fn attach(
    connection: Connection,
    target: AttachTarget,
    advertisement: Advertisement,
) -> io::Result<(SessionClient, Attachment)> {
    let (mut reader, mut writer) = connection.split();
    let request = match advertisement {
        Advertisement::Standard => ClientMessage::Attach { target },
        Advertisement::Charts => ClientMessage::AttachWithCharts { target },
    };
    tokio::time::timeout(WRITE_TIMEOUT, writer.send(&request)).await??;
    let (cursor, attachment) =
        tokio::time::timeout(ATTACH_TIMEOUT, preamble(&mut reader, &request)).await??;
    Ok((
        SessionClient {
            reader,
            writer,
            cursor,
            pending: None,
            older: false,
            retired: false,
        },
        attachment,
    ))
}

async fn preamble(
    reader: &mut Reader,
    request: &ClientMessage,
) -> io::Result<(Cursor, Attachment)> {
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
        control,
        binding,
        before,
        worktree_discovery_us,
    } = receive(reader).await?
    else {
        return Err(invalid("expected session attachment"));
    };
    let requested = match request {
        ClientMessage::Attach {
            target:
                AttachTarget::Existing {
                    conversation: id,
                    cursor,
                },
        }
        | ClientMessage::AttachWithCharts {
            target:
                AttachTarget::Existing {
                    conversation: id,
                    cursor,
                },
        } => {
            if id != &conversation {
                return Err(invalid("wrong session identity"));
            }
            cursor.as_ref()
        }
        _ => None,
    };
    if conversation.is_empty() || stream.is_empty() {
        return Err(invalid("missing session identity"));
    }
    let mut attachment = Attachment {
        conversation,
        backend,
        route,
        cwd,
        title,
        seed_draft,
        control,
        binding,
        worktree_discovery_us,
        page: None,
        events: Vec::new(),
        children: Vec::new(),
        child_tasks: Vec::new(),
        submissions: Vec::new(),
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
            return Ok((cursor, attachment))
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
            ServerMessage::SnapshotChildTasks { tasks: active } if tasks.is_none() => {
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
    Ok((cursor, attachment))
}

pub struct SessionClient {
    reader: Reader,
    writer: Writer,
    cursor: Cursor,
    pending: Option<(std::sync::Arc<()>, Advance)>,
    older: bool,
    retired: bool,
}

enum Advance {
    Live(u64),
    History(Option<u64>),
}

pub struct DeliveryToken(std::sync::Arc<()>);

pub struct Delivery {
    pub message: ServerMessage,
    pub token: DeliveryToken,
}

impl SessionClient {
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
        self.retired = true;
        tokio::time::timeout(
            WRITE_TIMEOUT,
            self.writer.send(&ClientMessage::Older { before }),
        )
        .await??;
        self.retired = false;
        self.older = true;
        Ok(())
    }

    pub async fn next(&mut self) -> io::Result<Delivery> {
        self.ready()?;
        let message = receive(&mut self.reader).await;
        self.retired = true;
        let message = message?;
        let advance = match &message {
            ServerMessage::Update { sequence, .. }
                if self.cursor.sequence.checked_add(1) == Some(*sequence) =>
            {
                Advance::Live(*sequence)
            }
            ServerMessage::History { before, entries } if self.older => {
                validate_page(entries, *before, self.cursor.before, None)?;
                Advance::History(*before)
            }
            _ => return Err(invalid("unexpected session message or sequence gap")),
        };
        let token = DeliveryToken(std::sync::Arc::new(()));
        self.pending = Some((token.0.clone(), advance));
        self.retired = false;
        Ok(Delivery { message, token })
    }

    pub fn commit(&mut self, token: DeliveryToken) -> io::Result<()> {
        let (_, advance) = self
            .pending
            .take_if(|(owner, _)| std::sync::Arc::ptr_eq(owner, &token.0))
            .ok_or_else(|| invalid("stale session delivery"))?;
        match advance {
            Advance::Live(sequence) => self.cursor.sequence = sequence,
            Advance::History(before) => {
                self.cursor.before = before;
                self.older = false;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
