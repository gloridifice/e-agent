#[cfg(test)]
mod tests;
use super::{Command, ResourceAccess};
use crate::remote_resources::{ConversationResources, PendingSubmission, StagedUpload};
use anyhow::{ensure, Context, Result};
use e_runtime::{
    agent::{ActivityState, TimelineEvent, TimelineFact, TimelineRecord},
    lan::streams::{Transfer, TransferRequest},
    remote_resources::{Occurrence, Publication, Resource, ResourceKind, MAX_UPLOADS},
    shared_session::{
        Action, ClientMessage, HistoryEntry, HistoryFact, ServerMessage, ToolStatus, Update,
    },
    tool_observation::Operation,
    tool_snapshot::ToolSnapshot,
    AgentEvent, Binding,
};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    sync::{mpsc, oneshot, watch},
    time::timeout,
};

#[derive(Default, Clone)]
pub(super) struct Streams(Arc<Mutex<HashMap<u64, Arc<Content>>>>);

pub(super) struct Registration {
    pub content: Arc<Content>,
    streams: Streams,
    index: u64,
    close: watch::Sender<()>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.streams.0.lock().unwrap().remove(&self.index);
        self.close.send_replace(());
    }
}

type Fence = (u64, u64, Option<Binding>);

struct Batch {
    index: u64,
    fence: Fence,
    resources: ConversationResources,
    files: Vec<StagedUpload>,
    _claimed: oneshot::Sender<()>,
}

const MAX_OCCURRENCES: usize = 4096;

#[derive(Clone)]
struct Observed {
    occurrence: Occurrence,
    snapshot: Option<ToolSnapshot>,
    image: bool,
    completed: bool,
    legacy_path: Option<String>,
}

pub(super) struct Content {
    actor: OnceLock<(u64, mpsc::WeakSender<Command>)>,
    closed: watch::Receiver<()>,
    batch: Mutex<Option<Batch>>,
    cancel: watch::Sender<()>,
    history: Mutex<BTreeMap<u64, Observed>>,
    tools: Mutex<VecDeque<Observed>>,
}

impl Streams {
    pub(super) fn register(&self, index: u64) -> Registration {
        let (close, closed) = watch::channel(());
        let content = Arc::new(Content {
            actor: OnceLock::new(),
            closed,
            batch: Mutex::default(),
            cancel: watch::channel(()).0,
            history: Mutex::default(),
            tools: Mutex::default(),
        });
        self.0.lock().unwrap().insert(index, content.clone());
        Registration {
            content,
            streams: self.clone(),
            index,
            close,
        }
    }

    pub(super) async fn transfer(&self, transfer: Transfer) -> Result<()> {
        let session = match transfer.request {
            TransferRequest::Upload { session, .. } | TransferRequest::Download { session, .. } => {
                session
            }
        };
        let content = self
            .0
            .lock()
            .unwrap()
            .get(&session)
            .cloned()
            .context("unknown subscription")?;
        let mut closed = content.closed.clone();
        let upload = matches!(transfer.request, TransferRequest::Upload { .. });
        let mut cancel = content.cancel.subscribe();
        tokio::select! {
            biased;
            _ = closed.changed() => Ok(()),
            _ = cancel.changed(), if upload => Ok(()),
            result = timeout(Duration::from_secs(65), content.transfer(transfer)) => result?,
        }
    }
}

impl Content {
    pub(super) fn bind(&self, client: u64, tx: &mpsc::Sender<Command>) {
        let _ = self.actor.set((client, tx.downgrade()));
    }

    pub(super) fn cancel_upload(&self) {
        self.cancel.send_replace(());
        let abandoned = self.batch.lock().unwrap().take();
        drop(abandoned);
    }

    async fn access(&self, upload: Option<Fence>) -> Result<ResourceAccess> {
        let (client, tx) = self.actor.get().context("unbound stream")?;
        let (reply, receive) = oneshot::channel();
        tx.upgrade()
            .context("retired conversation")?
            .try_send(Command::Resources {
                client: *client,
                upload,
                reply,
            })
            .map_err(|_| anyhow::anyhow!("conversation busy"))?;
        Ok(receive.await?)
    }

    async fn resources(access: &ResourceAccess) -> Result<ConversationResources> {
        let resources = access
            .store
            .get_or_try_init(|| ConversationResources::open(&access.lease))
            .await?;
        Ok(resources.clone())
    }

    pub(super) async fn prepare(
        &self,
        index: u64,
        message: &ClientMessage,
    ) -> Result<PendingSubmission> {
        let ClientMessage::Act {
            id,
            generation,
            binding,
            action: Action::Submit { text, .. },
        } = message
        else {
            anyhow::bail!("not a submission")
        };
        let batch = self
            .batch
            .lock()
            .unwrap()
            .take_if(|b| b.index == index && b.fence == (*id, *generation, *binding))
            .context("expired or mismatched upload")?;
        batch.resources.prepare(text.clone(), batch.files).await
    }

    async fn transfer(&self, mut stream: Transfer) -> Result<()> {
        match stream.request {
            TransferRequest::Upload {
                id,
                generation,
                binding,
                count,
                ..
            } => {
                ensure!(
                    (1..=MAX_UPLOADS).contains(&(count as usize)),
                    "invalid upload count"
                );
                let fence = (id, generation, binding);
                let resources = Self::resources(&self.access(Some(fence)).await?).await?;
                let mut files = Vec::new();
                let mut indices = std::collections::HashSet::new();
                for _ in 0..count {
                    let meta = stream.file().await?;
                    ensure!(indices.insert(meta.index), "duplicate attachment");
                    files.push(
                        resources
                            .stage(meta, (&mut stream.body).take(meta.length))
                            .await?,
                    );
                }
                stream.body.read_to_end(0).await?;
                self.access(Some(fence)).await?;
                let index = stream.body.id().index();
                let (claimed, wait) = oneshot::channel();
                {
                    let mut slot = self.batch.lock().unwrap();
                    ensure!(
                        slot.as_ref().is_none_or(|old| old.index < index),
                        "superseded upload"
                    );
                    *slot = Some(Batch {
                        index,
                        fence,
                        resources,
                        files,
                        _claimed: claimed,
                    });
                }
                let _expiry = Expire(self, index);
                stream.finish(None).await?;
                let _ = timeout(Duration::from_secs(10), wait).await;
                Ok(())
            }
            TransferRequest::Download {
                ref occurrence,
                kind,
                ..
            } => {
                stream.body.read_to_end(0).await?;
                let access = self.access(None).await?;
                let body = self.download(&access, occurrence, kind).await?;
                self.access(None).await?;
                stream.finish(Some(body)).await
            }
        }
    }

    async fn download(
        &self,
        access: &ResourceAccess,
        occurrence: &Occurrence,
        kind: ResourceKind,
    ) -> Result<(Resource, Vec<u8>)> {
        let entry = match occurrence {
            Occurrence::History(sequence) => self
                .history
                .lock()
                .unwrap()
                .get(sequence)
                .cloned()
                .context("unseen history")?,
            Occurrence::Timeline { .. } => self
                .tools
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|entry| &entry.occurrence == occurrence)
                .cloned()
                .context("unknown occurrence")?,
        };
        match kind {
            ResourceKind::Preview => {
                let activity = match entry.occurrence {
                    Occurrence::Timeline { activity, .. } => Some(activity),
                    Occurrence::History(_) => None,
                };
                crate::remote_resources::inspection::read(
                    &access.lease,
                    entry.snapshot,
                    activity,
                    entry.legacy_path,
                )
                .await
            }
            ResourceKind::ImagePng | ResourceKind::ThumbnailPng => {
                ensure!(
                    entry.image && entry.completed,
                    "not a successful image read"
                );
                let resources = Self::resources(access).await?;
                let call = entry
                    .snapshot
                    .and_then(|s| s.call)
                    .context("no saved call")?;
                let Publication::Image { full, thumbnail } = resources.saved_image(&call).await?
                else {
                    anyhow::bail!("not an image")
                };
                let resource = if kind == ResourceKind::ImagePng {
                    full
                } else {
                    thumbnail
                };
                Ok((resource, resources.read(resource.key).await?))
            }
        }
    }

    fn history_tool(entry: &HistoryEntry) -> Option<Observed> {
        let (facts, snapshot) = match &entry.fact {
            HistoryFact::ToolSnapshot {
                facts, snapshot, ..
            } => (facts, Some(snapshot.clone())),
            HistoryFact::Tool { facts, .. } => (facts, None),
            _ => return None,
        };
        if !facts.valid() {
            return None;
        }
        let read =
            facts.operation == Some(Operation::Read) && facts.status == ToolStatus::Completed;
        Some(Observed {
            occurrence: Occurrence::History(entry.sequence),
            image: read
                && facts
                    .operand
                    .as_deref()
                    .is_some_and(|path| image::ImageFormat::from_path(path).is_ok()),
            completed: facts.status == ToolStatus::Completed,
            legacy_path: if read && snapshot.is_none() {
                facts.operand.clone()
            } else {
                None
            },
            snapshot,
        })
    }

    // Keep host-owned descriptors, never bodies or selectors supplied by the visitor.
    pub(super) fn observe(&self, message: &ServerMessage) {
        let (event, sequence) = match message {
            ServerMessage::Update {
                update: Update::Control(_) | Update::Binding(_),
                ..
            } => {
                self.cancel_upload();
                return;
            }
            ServerMessage::History { entries, .. } => {
                let mut history = self.history.lock().unwrap();
                for entry in entries {
                    if let Some(tool) = Self::history_tool(entry) {
                        history.insert(entry.sequence, tool);
                        if history.len() > MAX_OCCURRENCES {
                            history.pop_first();
                        }
                    }
                }
                return;
            }
            ServerMessage::SnapshotEvent { event } => (event, None),
            ServerMessage::Update {
                update: Update::Agent(event),
                sequence,
            } => (event, Some(*sequence)),
            _ => return,
        };
        let AgentEvent::Timeline(timeline) = event else {
            return;
        };
        let records: &[TimelineRecord] = match timeline {
            TimelineEvent::Append(record) => std::slice::from_ref(record),
            TimelineEvent::Snapshot { records, .. } | TimelineEvent::History { records, .. } => {
                records
            }
        };
        for record in records {
            let TimelineFact::ToolSnapshot { fact, snapshot } = &record.fact else {
                continue;
            };
            let Some(call) = &snapshot.call else {
                continue;
            };
            let tool = match fact.as_ref() {
                TimelineFact::ToolCall(tool)
                | TimelineFact::SubagentStarted { activity: tool, .. } => tool,
                TimelineFact::ToolResult { activity_id, .. }
                | TimelineFact::SubagentFinished {
                    id: activity_id, ..
                } => {
                    if let Some(entry) = self.tools.lock().unwrap().iter_mut().rev().find(|entry| {
                        matches!(&entry.occurrence, Occurrence::Timeline { activity, .. } if activity == activity_id)
                            && entry.snapshot.as_ref().and_then(|s| s.call.as_ref()) == Some(call)
                    }) {
                        entry.snapshot = Some(snapshot.clone());
                        entry.completed = matches!(fact.as_ref(), TimelineFact::ToolResult { state: ActivityState::Success, .. });
                    }
                    continue;
                }
                _ => continue,
            };
            if tool.id.len() > 256 {
                continue;
            }
            self.remember(Observed {
                occurrence: Occurrence::Timeline {
                    sequence: if matches!(timeline, TimelineEvent::Append(_)) {
                        sequence
                    } else {
                        record.sequence
                    },
                    activity: tool.id.clone(),
                },
                snapshot: Some(snapshot.clone()),
                image: crate::live_transcript::image_path(tool).is_some(),
                completed: tool.state == ActivityState::Success,
                legacy_path: None,
            });
        }
    }

    fn remember(&self, entry: Observed) {
        let mut tools = self.tools.lock().unwrap();
        tools.push_back(entry);
        if tools.len() > MAX_OCCURRENCES {
            tools.pop_front();
        }
    }
}

struct Expire<'a>(&'a Content, u64);
impl Drop for Expire<'_> {
    fn drop(&mut self) {
        self.0.batch.lock().unwrap().take_if(|b| b.index == self.1);
    }
}
