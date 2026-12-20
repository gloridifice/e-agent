use anyhow::{Result, ensure};
use e_client::{
    conversation::{Batch, PendingWrite, Source, remote_preview},
    directory::WorkspaceKey,
    fleet::WorkspaceUpdates,
    visitor::{RemoteResume, RemoteWorkspace},
};
use e_runtime::{
    host_catalog::{ConversationCursor, ConversationPage, Models},
    remote_resources::{Occurrence, ResourceKind},
    session_client::Intent,
    shared_session::{Route, ServerMessage},
};
use std::time::Duration;
use tokio::sync::mpsc;

mod transcript;
pub use transcript::Chat;

pub struct Open {
    pub key: WorkspaceKey,
    pub target: Target,
    pub ui: mpsc::Sender<Signal>,
}

pub enum Target {
    Browse,
    Chat {
        existing: Option<String>,
        route: Route,
    },
}

pub enum Signal {
    Catalog(ConversationPage, Option<Models>, mpsc::Sender<Op>),
    Branch(String),
    More(ConversationPage),
    Session(mpsc::Sender<Op>),
    Chat(Box<Chat>, Batch),
    Preview(Source, String),
    Receipt(bool),
    Error(&'static str),
    Lost,
    Retired,
}

pub enum Op {
    More(ConversationCursor),
    Write(Box<Intent>),
    Resource(Source, Occurrence, ResourceKind),
    Resync,
    Older,
    Refresh,
}

impl Open {
    pub async fn run(self, mount: Option<WorkspaceUpdates>) {
        let Some(mut mount) = mount else {
            let _ = self.ui.send(Signal::Retired).await;
            return;
        };
        let mut saved = None;
        let mut attempted = false;
        let mut retries = 0;
        loop {
            let current = mount.borrow_and_update().clone();
            if let Some(ws) = current {
                if attempted
                    && saved.is_none()
                    && matches!(self.target, Target::Chat { existing: None, .. })
                {
                    let _ = self
                        .ui
                        .send(Signal::Error(
                            "Creation uncertain. Check the host list before creating again.",
                        ))
                        .await;
                    break;
                }
                attempted = true;
                let outcome = tokio::select! {
                    _ = self.ui.closed() => return,
                    changed = mount.changed() => changed.is_ok(),
                    result = self.connected(&ws,&mut saved,&mut retries) => {
                        if result.is_ok() {return;}
                        retries += 1;
                        retries <= 3
                    }
                };
                if !outcome {
                    break;
                }
                if self.ui.send(Signal::Lost).await.is_err() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(350)).await;
            } else {
                tokio::select! {
                    _ = self.ui.closed() => return,
                    result = mount.changed() => if result.is_err() {break;},
                }
            }
        }
        let _ = self.ui.send(Signal::Retired).await;
    }

    async fn emit(&self, signal: Signal) -> Result<()> {
        self.ui
            .send(signal)
            .await
            .map_err(|_| anyhow::anyhow!("closed"))
    }

    async fn connected(
        &self,
        ws: &RemoteWorkspace,
        saved: &mut Option<RemoteResume>,
        retries: &mut usize,
    ) -> Result<()> {
        let (tx, mut ops) = mpsc::channel(8);
        let Target::Chat { existing, route } = &self.target else {
            let (page, models) = tokio::join!(ws.conversations(None), ws.models());
            self.emit(Signal::Catalog(page?, models.ok(), tx.clone()))
                .await?;
            let branch = ws.branch();
            tokio::pin!(branch);
            let mut probing = true;
            loop {
                tokio::select! {
                    result = &mut branch, if probing => {
                        probing = false;
                        if let Ok(Some((mount,b))) = result && mount.live() {
                            self.emit(Signal::Branch(format!("{}{} ↓{} ↑{}",b.name,if b.dirty {"*"} else {""},b.behind,b.ahead))).await?;
                        }
                    }
                    op = ops.recv() => match op {
                        Some(Op::More(cursor)) => self.emit(Signal::More(ws.conversations(Some(cursor)).await?)).await?,
                        Some(Op::Refresh) => {
                            let (page,models) = tokio::join!(ws.conversations(None),ws.models());
                            self.emit(Signal::Catalog(page?,models.ok(),tx.clone())).await?;
                        }
                        _ => return Ok(()),
                    }
                }
            }
        };
        let (mut session, attachment) = match saved.as_ref() {
            Some(point) => ws.resume(point).await?,
            None => ws.attach(existing.clone(), route.clone()).await?,
        };
        // Replacement snapshots avoid reinstalling an obsolete decision after suspension.
        let mut point = session.resume_point();
        point.require_snapshot();
        *saved = Some(ws.checkpoint(point));
        *retries = 0;
        let mut chat = transcript::Projection::new(attachment);
        let mut reset = true;
        self.emit(Signal::Session(tx)).await?;
        let mut pending = None;
        let mut resources = tokio::task::JoinSet::<Result<Signal>>::new();
        loop {
            ensure!(ws.live());
            let (state, batch) = chat.publish(session.can_page(), std::mem::take(&mut reset));
            self.emit(Signal::Chat(state, batch)).await?;
            tokio::select! {
                result = session.next() => {
                    let delivery = result?;
                    if let ServerMessage::Reply{error,..} = &delivery.message && pending.is_some() && pending == delivery.request {
                        pending = None;
                        self.emit(Signal::Receipt(error.is_none())).await?;
                    }
                    chat.apply(delivery.message);
                    session.commit(delivery.token)?;
                }
                Some(result) = resources.join_next() => {
                    ensure!(ws.live());
                    self.emit(result?.unwrap_or(Signal::Error("Resource unavailable or protected."))).await?;
                }
                op = ops.recv() => match op {
                    Some(Op::Refresh) => { if pending.is_none() {anyhow::bail!("refresh");} }
                    Some(Op::Older) if session.can_page() => session.older().await?,
                    Some(Op::Resync) => reset=true,
                    Some(Op::Resource(source,occurrence,kind)) if resources.is_empty() => {
                        let download = ws.resource(&session,occurrence,kind);
                        resources.spawn(async move { let (_,bytes) = download.await?;
                            Ok(match remote_preview(&bytes,|_,en|en) {
                                Ok(detail)=>Signal::Preview(source,detail.raw),
                                Err(error)=>Signal::Error(error),
                            })
                        });
                    }
                    Some(Op::Write(intent)) if pending.is_none() => {
                        match PendingWrite::track(session.request(*intent).await) {
                            Ok(write) => {pending=Some(write.key);ensure!(write.failure.is_none());}
                            Err(_) => self.emit(Signal::Receipt(false)).await?,
                        }
                    }
                    None => return Ok(()),
                    _ => (),
                }
            }
        }
    }
}
