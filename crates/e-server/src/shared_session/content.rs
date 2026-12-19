use super::{Command, ResourceAccess};
use crate::remote_resources::{ConversationResources, PendingSubmission, StagedUpload};
use crate::storage::{Conversation, LocalRecord, RecordContent, Watermark};
use anyhow::{ensure, Context, Result};
use e_runtime::{
    agent::{
        ActivityState, TimelineEvent, TimelineFact, TimelineRecord, ToolActivity, ToolCapability,
    },
    lan::streams::{Transfer, TransferRequest},
    remote_resources::{Occurrence, Publication, ResourceKind, MAX_UPLOADS},
    shared_session::{Action, ClientMessage, ServerMessage, ToolStatus, Update},
    tool_data::{ToolPreview, ToolPreviewPrimary},
    tool_observation::{sensitive, Operation, PROTECTED_DETAIL},
    AgentEvent, Binding,
};
use std::{
    collections::{HashMap, VecDeque},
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

#[derive(Clone)]
struct Observed {
    occurrence: Occurrence,
    tool: ToolActivity,
    call: Option<String>,
}

pub(super) struct Content {
    actor: OnceLock<(u64, mpsc::WeakSender<Command>)>,
    closed: watch::Receiver<()>,
    batch: Mutex<Option<Batch>>,
    cancel: watch::Sender<()>,
    history: Mutex<Option<(u64, u64)>>,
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
                let Observed { tool, call, .. } = match occurrence {
                    Occurrence::History(sequence) => {
                        self.history_tool(&access.lease, *sequence).await?
                    }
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
                let resources = Self::resources(&access).await?;
                let resource = match kind {
                    ResourceKind::Preview => {
                        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
                        use sha2::{Digest, Sha256};
                        let revision = URL_SAFE_NO_PAD
                            .encode(Sha256::digest(serde_json::to_vec(&(occurrence, &tool))?));
                        let Publication::Preview(preview) = resources
                            .publish_preview(&format!("preview:{revision}"), &tool)
                            .await?
                        else {
                            anyhow::bail!("not a preview")
                        };
                        preview
                    }
                    ResourceKind::ImagePng | ResourceKind::ThumbnailPng => {
                        ensure!(
                            tool.state == ActivityState::Success
                                && matches!(
                                    tool.capability,
                                    ToolCapability::View | ToolCapability::Read
                                ),
                            "not a successful image read"
                        );
                        let image = resources
                            .saved_image(call.as_deref().context("no saved call")?)
                            .await?;
                        let Publication::Image { full, thumbnail } = image else {
                            anyhow::bail!("not an image")
                        };
                        if kind == ResourceKind::ImagePng {
                            full
                        } else {
                            thumbnail
                        }
                    }
                };
                let bytes = resources.read(resource.key).await?;
                self.access(None).await?;
                stream.finish(Some((resource, bytes))).await
            }
        }
    }

    async fn history_tool(&self, lease: &Conversation, sequence: u64) -> Result<Observed> {
        ensure!(
            self.history
                .lock()
                .unwrap()
                .is_some_and(|(low, high)| (low..=high).contains(&sequence)),
            "unseen history"
        );
        let before = sequence
            .checked_add(1)
            .and_then(Watermark::from_sequence)
            .context("invalid sequence")?;
        let (mark, LocalRecord::Captured(record)) = lease
            .recent_records(Some(before))
            .await?
            .entries
            .pop()
            .context("missing history")?
        else {
            anyhow::bail!("not a captured tool")
        };
        let RecordContent::ToolSummary { facts, preview, .. } = record.content else {
            anyhow::bail!("not a tool")
        };
        ensure!(
            mark.sequence() == sequence
                && facts.valid()
                && facts.operation == Some(Operation::Read)
                && facts.status == ToolStatus::Completed,
            "not a completed read"
        );
        let path = facts.operand.context("missing operand")?;
        Ok(Observed {
            occurrence: Occurrence::History(sequence),
            call: preview.and_then(|(_, snapshot)| snapshot.call),
            tool: ToolActivity {
                metadata: None,
                id: sequence.to_string(),
                capability: ToolCapability::Read,
                label: "read".into(),
                summary: String::new(),
                state: ActivityState::Success,
                reference: None,
                items: vec![],
                preview: Some(ToolPreview {
                    name: "read".into(),
                    primary: ToolPreviewPrimary::Location { path, lines: None },
                    secondary: None,
                }),
            },
        })
    }

    // Only compact calls that have a corresponding projected timeline record qualify.
    // A server-generated call ID can identify a publication, never a raw blob read.
    pub(super) fn observe(&self, message: &ServerMessage) {
        let event = match message {
            ServerMessage::Update {
                update: Update::Control(_) | Update::Binding(_),
                ..
            } => {
                self.cancel_upload();
                return;
            }
            ServerMessage::History { entries, .. } => {
                // Older pages follow the server-owned cursor. Retain the delivered range,
                // not every tool body, and resolve only immutable records from this lease.
                if let (Some(first), Some(last)) = (entries.first(), entries.last()) {
                    let mut history = self.history.lock().unwrap();
                    let (low, high) = history.get_or_insert((first.sequence, last.sequence));
                    *low = (*low).min(first.sequence);
                    *high = (*high).max(last.sequence);
                }
                return;
            }
            ServerMessage::SnapshotEvent { event }
            | ServerMessage::Update {
                update: Update::Agent(event),
                ..
            } => event,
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
            let (fact, call) = match &record.fact {
                TimelineFact::ToolSnapshot { fact, snapshot } => {
                    (fact.as_ref(), snapshot.call.as_ref())
                }
                fact => (fact, None),
            };
            if let TimelineFact::ToolResult {
                activity_id, state, ..
            } = fact
            {
                if let Some(entry) = self.tools.lock().unwrap().iter_mut().rev().find(|entry| {
                    matches!(entry.occurrence, Occurrence::Timeline { .. })
                        && entry.tool.id == *activity_id
                        && entry.call.as_ref() == call
                }) {
                    entry.tool.state = *state;
                }
                continue;
            }
            let TimelineFact::ToolCall(tool) = fact else {
                continue;
            };
            if tool.label.contains(PROTECTED_DETAIL)
                || sensitive(&tool.label)
                || sensitive(&tool.summary)
                || tool.id.len() > 256
                || serde_json::to_vec(tool).map_or(true, |data| data.len() > 16384)
            {
                continue;
            }
            self.remember(Observed {
                occurrence: Occurrence::Timeline {
                    sequence: record.sequence,
                    activity: tool.id.clone(),
                },
                call: call.cloned(),
                tool: tool.clone(),
            });
        }
    }

    fn remember(&self, entry: Observed) {
        let mut tools = self.tools.lock().unwrap();
        tools.push_back(entry);
        if tools.len() > 128 {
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
