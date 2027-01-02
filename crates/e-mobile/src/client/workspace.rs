use anyhow::{Result, ensure};
use e_client::{
    conversation::{Batch, PendingWrite, Source, remote_preview},
    directory::WorkspaceKey,
    fleet::WorkspaceUpdates,
    visitor::{RemoteResume, RemoteWorkspace},
};
use e_runtime::{
    host_catalog::{ConversationCursor, ConversationPage, Models},
    remote_resources::{MAX_IMAGE_PIXELS, Occurrence, ResourceKind, UploadSource},
    session_client::{Intent, StagedFiles},
    shared_session::{Route, ServerMessage},
};
use std::time::Duration;
use tokio::sync::mpsc;

mod transcript;
pub use transcript::Chat;

pub struct Open {
    pub palette: (bool, e_native_ui::theme::Colors),
    pub key: WorkspaceKey,
    pub target: Target,
    pub ui: mpsc::Sender<Signal>,
    pub catalog_changes: tokio::sync::watch::Receiver<()>,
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
    Recent(ConversationPage),
    Session(mpsc::Sender<Op>, Option<Route>),
    Chat(Box<Chat>, Batch),
    Preview(Source, String),
    Image(Source, Vec<u8>),
    Thumbnail(Source, Option<Vec<u8>>),
    Suggestions(u64, Option<Vec<String>>),
    Withdraw(e_runtime::shared_session::WithdrawalReview),
    Receipt(bool),
    Error(&'static str),
    Lost,
    Retired,
}

pub enum Op {
    More(ConversationCursor),
    Write(Box<Intent>, Vec<crate::picker::File>),
    Complete(u64, String),
    Resource(Source, Occurrence, ResourceKind),
    Resync,
    Older,
    ReloadCatalog,
}

fn thumbnail(bytes: Vec<u8>) -> Option<Vec<u8>> {
    if bytes.len() > 512 * 1024 {
        return None;
    }
    let (width, height) =
        image::ImageReader::with_format(std::io::Cursor::new(&bytes), image::ImageFormat::Png)
            .into_dimensions()
            .ok()?;
    ((1..=256).contains(&width) && (1..=256).contains(&height)).then_some(bytes)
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
                let restore_sidebar = attempted && matches!(self.target, Target::Chat { .. });
                attempted = true;
                let outcome = tokio::select! {
                    _ = self.follow_catalog(&ws, restore_sidebar) => return,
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

    async fn follow_catalog(&self, ws: &RemoteWorkspace, mut refresh: bool) {
        let mut changes = self.catalog_changes.clone();
        while refresh || changes.changed().await.is_ok() {
            refresh = false;
            changes.borrow_and_update();
            if let Ok(page) = ws.conversations(None).await
                && ws.live()
            {
                let _ = self.emit(Signal::Recent(page)).await;
            }
        }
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
                        Some(Op::ReloadCatalog) => {
                            let (page,models) = tokio::join!(ws.conversations(None),ws.models());
                            self.emit(Signal::Catalog(page?,models.ok(),tx.clone())).await?;
                        }
                        _ => return Ok(()),
                    }
                }
            }
        };
        let opening_existing = saved.is_none() && existing.is_some();
        let (mut session, attachment) = match saved.as_ref() {
            Some(point) => ws.resume(point).await?,
            None => ws.attach(existing.clone(), route.clone()).await?,
        };
        session
            .svg_palette(self.palette.0, &self.palette.1.svg_roles())
            .await?;
        // Only transport recovery needs a new snapshot; foregrounding keeps this stream.
        let mut point = session.resume_point();
        point.require_snapshot();
        *saved = Some(ws.checkpoint(point));
        let initial_route = opening_existing.then(|| Route {
            backend: attachment.backend,
            model: attachment.route.clone(),
        });
        let mut chat = transcript::Projection::new(attachment);
        // Do not expose intermediate decisions or an empty view during initial replay.
        while session.synchronized_stream().is_none() {
            let delivery = session.next().await?;
            chat.apply(delivery.message, delivery.replayed);
            session.commit(delivery.token)?;
        }
        ensure!(ws.live());
        *retries = 0;
        let mut reset = true;
        self.emit(Signal::Session(tx, initial_route)).await?;
        let mut pending = None;
        let mut uploads = tokio::task::JoinSet::<std::io::Result<StagedFiles>>::new();
        let mut resources = tokio::task::JoinSet::<Result<Signal>>::new();
        let mut thumbnails = tokio::task::JoinSet::new();
        let mut completions = tokio::task::JoinSet::new();
        loop {
            ensure!(ws.live());
            let (state, batch) = chat.publish(session.can_page(), std::mem::take(&mut reset));
            self.emit(Signal::Chat(state, batch)).await?;
            tokio::select! {
                result = session.next() => {
                    let delivery = result?;
                    if pending.is_some() && pending == delivery.request {
                        let response = match &delivery.message {
                            ServerMessage::Reply { error, .. } => Some(Signal::Receipt(error.is_none())),
                            ServerMessage::WithdrawalRequired { review, .. } => Some(Signal::Withdraw(*review)),
                            _ => None,
                        };
                        if let Some(response) = response {
                            pending = None;
                            self.emit(response).await?;
                        }
                    }
                    if matches!(delivery.message, ServerMessage::HistoryUnavailable { .. }) {
                        self.emit(Signal::Error("Could not load earlier history. Try again.")).await?;
                    } else {
                        chat.apply(delivery.message, delivery.replayed);
                    }
                    session.commit(delivery.token)?;
                }
                Some(staged) = uploads.join_next() => {
                    ensure!(ws.live());
                    if let Ok(files) = staged? && let Ok(write) = PendingWrite::track(session.commit_files(files).await) {
                        pending=Some(write.key); ensure!(write.failure.is_none());
                    } else {self.emit(Signal::Receipt(false)).await?;}
                }
                Some(result) = completions.join_next() => {
                    if let Ok(signal) = result {
                        ensure!(ws.live());
                        self.emit(signal).await?;
                    }
                }
                Some(result) = thumbnails.join_next() => {
                    ensure!(ws.live());
                    self.emit(result?).await?;
                }
                Some(result) = resources.join_next() => {
                    ensure!(ws.live());
                    self.emit(result?.unwrap_or(Signal::Error("Resource unavailable or protected."))).await?;
                }
                op = ops.recv() => match op {
                    Some(Op::Complete(id, query)) => {
                        completions.abort_all();
                        let workspace = ws.clone();
                        completions.spawn(async move {
                            Signal::Suggestions(id, workspace.complete(query).await.ok())
                        });
                    }
                    Some(Op::Older) if session.can_page() => session.older().await?,
                    Some(Op::Resync) => reset=true,
                    Some(Op::Resource(source, occurrence, ResourceKind::ThumbnailPng)) => {
                        let download = ws.resource(&session, occurrence, ResourceKind::ThumbnailPng);
                        thumbnails.spawn(async move {
                            let bytes = download.await.ok().and_then(|(_, bytes)| thumbnail(bytes));
                            Signal::Thumbnail(source, bytes)
                        });
                    }
                    Some(Op::Resource(source,occurrence,kind)) if resources.is_empty() => {
                        let download = ws.resource(&session,occurrence,kind);
                        resources.spawn(async move { let (_,bytes) = download.await?;
                            if kind==ResourceKind::ImagePng {
                                let (width,height)=image::ImageReader::with_format(std::io::Cursor::new(&bytes),image::ImageFormat::Png).into_dimensions()?;
                                ensure!(u64::from(width)*u64::from(height)<=MAX_IMAGE_PIXELS);
                                return Ok(Signal::Image(source,bytes));
                            }
                            Ok(match remote_preview(&bytes,|_,en|en) {
                                Ok(detail)=>Signal::Preview(source,detail.raw),
                                Err(error)=>Signal::Error(error),
                            })
                        });
                    }
                    Some(Op::Write(mut intent,files)) if pending.is_none() && uploads.is_empty() => {
                        chat.prepare(&mut intent);
                        if !files.is_empty() {
                            let files=files.into_iter().enumerate().map(|(i,file)|(i as u64+1,file.kind,UploadSource::Bytes(file.bytes))).collect();
                            uploads.spawn(ws.stage_files(&session,*intent,files));
                            continue;
                        }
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
