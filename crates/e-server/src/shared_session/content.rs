use super::Command;
use crate::remote_resources::{ConversationResources, PendingSubmission, StagedUpload};
use anyhow::{ensure, Context, Result};
use e_runtime::{
    agent::{
        ActivityState, TimelineEvent, TimelineFact, TimelineRecord, ToolActivity, ToolCapability,
        ToolReference,
    },
    lan::streams::{Transfer, TransferRequest},
    remote_resources::{Occurrence, Publication, ResourceKind, MAX_UPLOADS},
    shared_session::{Action, ClientMessage, HistoryFact, ServerMessage, ToolStatus, Update},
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

    async fn owner(&self, upload: Option<Fence>) -> Result<ConversationResources> {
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
        let access = receive.await?;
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
                let resources = self.owner(Some(fence)).await?;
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
                self.owner(Some(fence)).await?;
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
                let Observed { tool, call, .. } = self
                    .tools
                    .lock()
                    .unwrap()
                    .iter()
                    .rev()
                    .find(|entry| &entry.occurrence == occurrence)
                    .cloned()
                    .context("unknown occurrence")?;
                let resources = self.owner(None).await?;
                use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
                use sha2::{Digest, Sha256};
                let revision = URL_SAFE_NO_PAD
                    .encode(Sha256::digest(serde_json::to_vec(&(occurrence, &tool))?));
                let resource = match kind {
                    ResourceKind::Preview => {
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
                        let image = match occurrence {
                            Occurrence::History(_) => {
                                resources
                                    .saved_image(call.as_deref().context("no saved call")?)
                                    .await?
                            }
                            Occurrence::Timeline { .. } => {
                                let Some(ToolReference::Path { path }) = tool.reference else {
                                    anyhow::bail!("missing image")
                                };
                                ensure!(
                                    !sensitive(&path) && !path.contains(PROTECTED_DETAIL),
                                    "private reference"
                                );
                                let key = call.unwrap_or_else(|| format!("image:{revision}"));
                                resources.publish_image(&key, path.into()).await?
                            }
                        };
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
                self.owner(None).await?;
                stream.finish(Some((resource, bytes))).await
            }
        }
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
                for entry in entries {
                    let (HistoryFact::Tool { facts, .. } | HistoryFact::ToolSnapshot { facts, .. }) =
                        &entry.fact
                    else {
                        continue;
                    };
                    if facts.valid()
                        && facts.operation == Some(Operation::Read)
                        && facts.status == ToolStatus::Completed
                    {
                        let Some(path) = facts.operand.as_ref() else {
                            continue;
                        };
                        // A history operand is display text. It cannot grant an image read.
                        self.remember(Observed {
                            occurrence: Occurrence::History(entry.sequence),
                            call: match &entry.fact {
                                HistoryFact::ToolSnapshot { snapshot, .. } => snapshot.call.clone(),
                                _ => None,
                            },
                            tool: ToolActivity {
                                metadata: None,
                                id: entry.sequence.to_string(),
                                capability: ToolCapability::Read,
                                label: "read".into(),
                                summary: String::new(),
                                state: ActivityState::Success,
                                reference: None,
                                items: vec![],
                                preview: Some(ToolPreview {
                                    name: "read".into(),
                                    primary: ToolPreviewPrimary::Location {
                                        path: path.clone(),
                                        lines: None,
                                    },
                                    secondary: None,
                                }),
                            },
                        });
                    }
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
