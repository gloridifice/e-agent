//! Desktop subscriptions. Only this runtime owns IPC streams and storage handles.
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use async_channel::{Receiver, Sender, bounded};
use e_runtime::{
    BackendId, Binding,
    agent::{
        AgentEvent, AgentStatus, CatalogEvent, InteractionEvent, ModelProvider, SessionEvent,
        TimelineEvent, TimelineFact, TokenUsage,
    },
    local_ipc::{Endpoint, Reader, Writer},
    prompt_queue::PromptDelivery,
    shared_session::{
        Action, AttachMode, AttachTarget, ChildTaskStatus, ClientMessage, Control, Route,
        ServerMessage, Update, cancellable_submission,
    },
};
use e_server::storage::{MAX_TEXT_BYTES, Store, resolve_state_root};
use tokio::{task::JoinSet, time::timeout};

use crate::port::{
    Command, Commands, Directory, Event, Events, Key, Queued, Session, Status, TranscriptOrigin,
};

mod catalog;
mod decisions;
#[cfg(test)]
mod tests;
mod transcript;

mod preferences;
use crate::i18n::tr;
use catalog::Catalog;
use decisions::Decisions;
pub(crate) use preferences::Preferences;
use transcript::Transcript;
pub(crate) use transcript::snapshot_detail;

type Models = (BackendId, Vec<ModelProvider>);

pub fn start(state_dir: Option<PathBuf>) -> (Commands, Events) {
    let (commands, inbox) = bounded(64);
    let (out, events) = bounded(16);
    let startup_errors = out.clone();
    if let Err(error) = std::thread::Builder::new()
        .name("desktop-ipc".into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(anyhow::Error::from)
                .and_then(|runtime| {
                    runtime.block_on(async {
                        let root = resolve_state_root(state_dir)?;
                        let prefs = Preferences::load().unwrap_or_else(|error| {
                            let _ =
                                out.try_send(Event::Error(None, format!("config.toml: {error:#}")));
                            Preferences::default()
                        });
                        run(root, prefs, inbox, out.clone()).await
                    })
                });
            if let Err(error) = result {
                let _ = out.send_blocking(Event::Error(
                    None,
                    format!(
                        "{}: {error:#}",
                        tr("桌面服务不可用", "Desktop service unavailable")
                    ),
                ));
            }
        })
    {
        let _ = startup_errors.try_send(Event::Error(
            None,
            format!(
                "{}: {error}",
                tr("启动 IPC 线程失败", "Failed to start IPC thread")
            ),
        ));
    }
    (commands, events)
}

async fn run(
    root: PathBuf,
    prefs: Preferences,
    inbox: Receiver<Command>,
    out: Sender<Event>,
) -> Result<()> {
    let endpoint = Arc::new(Endpoint::new(&root)?);
    let snapshots: Arc<std::path::Path> = root.clone().into();
    let store = Store::open(Some(root)).await?;
    let mut paste_limit = prefs.paste_limit();
    let default_mode = prefs.default_mode.clone();
    let mut catalog = Catalog::new(&store, prefs).await?;
    let (models, updates) = bounded::<Models>(16);
    let mut peers: HashMap<Key, (Commands, tokio::task::AbortHandle)> = HashMap::new();
    let mut workers = JoinSet::new();
    loop {
        let command = tokio::select! {
            _ = out.closed() => break,
            command = inbox.recv() => match command { Ok(command) => command, Err(_) => break },
            Some(result) = workers.join_next(), if !workers.is_empty() => {
                match result {
                    Ok(key) => { peers.remove(&key); }
                    Err(error) if error.is_cancelled() => {}
                    Err(error) => { out.send(Event::Error(None, error.to_string())).await?; }
                }
                continue;
            }
            Ok((backend, providers)) = updates.recv() => {
                if let Err(error) = catalog.replace(&store, backend, providers).await {
                    out.send(Event::Error(None, format!(
                        "{}: {error:#}",
                        tr("保存模型列表失败", "Failed to save model catalog")
                    ))).await?;
                }
                catalog.publish(&out).await?;
                continue;
            }
        };
        let key = match command {
            Command::PasteLimit(bytes) => {
                match tokio::task::spawn_blocking(move || Preferences::save_paste_limit(bytes))
                    .await?
                {
                    Ok(saved) => {
                        paste_limit = saved;
                        out.send(Event::PasteLimit(saved)).await?;
                    }
                    Err(error) => {
                        out.send(Event::Error(
                            None,
                            format!(
                                "{}: {error:#}",
                                tr("保存粘贴阈值失败", "Failed to save paste threshold")
                            ),
                        ))
                        .await?;
                    }
                }
                continue;
            }
            Command::Preference(route, edit) => {
                match catalog.preference(&store, route, edit).await {
                    Ok(()) => catalog.publish(&out).await?,
                    Err(error) => {
                        out.send(Event::Error(
                            None,
                            format!(
                                "{}: {error:#}",
                                tr("保存模型偏好失败", "Failed to save model preferences")
                            ),
                        ))
                        .await?
                    }
                }
                continue;
            }
            Command::CreateTemporary(root, route, dock) => {
                let mode = if route.backend == BackendId::Dsh {
                    default_mode.clone()
                } else {
                    None
                };
                match store.create_temporary(root, route.clone(), mode).await {
                    Ok((id, cwd)) => {
                        out.send(Event::TemporaryCreated(
                            Session {
                                id: id.as_str().into(),
                                cwd,
                                route,
                                title: String::new(),
                                temporary: true,
                            },
                            dock,
                        ))
                        .await?
                    }
                    Err(e) => {
                        out.send(Event::Error(
                            None,
                            format!(
                                "{}: {e}",
                                tr("无法创建临时会话", "Cannot create temporary session")
                            ),
                        ))
                        .await?
                    }
                }
                continue;
            }
            Command::DeleteTemporary(key, id) => {
                if let Some((_, task)) = peers.remove(&key) {
                    task.abort();
                }
                let store = store.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    let result = delete_temporary(&store, &id).await;
                    let _ = out.send(Event::TemporaryDeleted(key, result)).await;
                });
                continue;
            }
            Command::DeleteProject(path) => {
                use e_server::storage::{ConflictReason, Error};
                let result = store
                    .delete_project(path.clone())
                    .await
                    .map_err(|e| match e {
                        Error::Busy => tr("存储繁忙，请稍后重试", "Storage busy. Try again later.").into(),
                        Error::Locked => {
                            tr("会话仍被占用，请关闭相关客户端并等待任务结束后重试", "Session in use. Close connected clients and wait for tasks to finish before retrying.").into()
                        }
                        Error::Maintenance(ConflictReason::PrivateCheckpoint, _) => {
                            tr("终端客户端留有私有草稿记录（可能为空），为保护草稿，未删除项目历史", "Project history kept to protect a private terminal draft, which may be empty.")
                                .into()
                        }
                        Error::Maintenance(ConflictReason::CrossWorkspaceDelegation, _) => {
                            tr("此项目包含其他工作目录的子会话，无法整组删除", "Cannot delete this project because it has child sessions in other directories.").into()
                        }
                        Error::Maintenance(ConflictReason::OutstandingWork, _) => tr("请先处理未完成的任务、消息投递或草稿", "Resolve unfinished tasks, pending deliveries or drafts first.").into(),
                        Error::Maintenance(ConflictReason::WorkspaceOwnership, _) => tr("请单独删除临时会话", "Delete temporary sessions individually.").into(),
                        _ => format!("{}: {e}", tr("项目历史清理未完成，请检查存储后重试", "Project history deletion incomplete. Check storage and retry")),
                    });
                out.send(Event::ProjectDeleted(path, result)).await?;
                continue;
            }
            Command::List => {
                catalog.publish(&out).await?;
                match catalog::recent(&store).await {
                    Ok(rows) => out.send(Event::Sessions(rows)).await?,
                    Err(error) => {
                        out.send(Event::Error(
                            None,
                            format!(
                                "{}: {error:#}",
                                tr("读取会话失败", "Failed to read sessions")
                            ),
                        ))
                        .await?;
                    }
                }
                out.send(Event::PasteLimit(paste_limit)).await?;
                continue;
            }
            Command::Attach {
                key,
                cwd,
                route,
                existing,
            } => {
                if peers.len() >= crate::port::MAX_OPEN_SESSIONS {
                    out.send(Event::Disconnected(
                        key,
                        tr(
                            "打开的会话过多，请先关闭其他会话",
                            "Too many sessions open. Close another session first.",
                        )
                        .into(),
                    ))
                    .await?;
                    continue;
                }
                let target = match catalog.target(cwd, route, existing) {
                    Ok(target) => target,
                    Err(error) => {
                        out.send(Event::Disconnected(key, error.to_string()))
                            .await?;
                        continue;
                    }
                };
                let (tx, rx) = bounded(16);
                let endpoint = endpoint.clone();
                let out = out.clone();
                let models = models.clone();
                let snapshots = snapshots.clone();
                let task = workers.spawn(async move {
                    if let Err(error) =
                        subscribe(&endpoint, target, key, &rx, &out, models, snapshots).await
                    {
                        rx.close();
                        while let Ok(command) = rx.try_recv() {
                            reject(
                                &out,
                                key,
                                command,
                                tr("连接已关闭，未发送", "Connection closed. Not sent."),
                            )
                            .await;
                        }
                        let _ = out
                            .send(Event::Disconnected(key, format!("{error:#}")))
                            .await;
                    }
                    key
                });
                peers.insert(key, (tx, task));
                continue;
            }
            Command::Detach(key) => {
                // Closing both halves is a service detach, even mid-handshake or with a full queue.
                if let Some((_, task)) = peers.remove(&key) {
                    task.abort();
                }
                continue;
            }
            Command::Rename(key, _)
            | Command::Refine(key, ..)
            | Command::TakeControl(key)
            | Command::Older(key)
            | Command::Edit(key, ..)
            | Command::Interrupt(key)
            | Command::CancelChild(key, _)
            | Command::Decide(key, ..)
            | Command::Native(key, ..)
            | Command::Send(key, ..) => key,
        };
        if let Some((tx, _)) = peers.get(&key) {
            if let Err(error) = tx.try_send(command) {
                reject(
                    &out,
                    key,
                    error.into_inner(),
                    tr(
                        "服务繁忙或连接已关闭，未发送",
                        "Service busy or disconnected. Not sent.",
                    ),
                )
                .await;
            }
        } else {
            reject(
                &out,
                key,
                command,
                tr("未连接到此会话", "Not connected to this session"),
            )
            .await;
        }
    }
    workers.shutdown().await;
    Ok(())
}

async fn delete_temporary(store: &Store, id: &str) -> Result<(), String> {
    use e_server::storage::{ConflictReason, ConversationId, Error};
    let id = ConversationId::parse(id).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match store.delete_temporary(id.clone()).await {
            Ok(()) => return Ok(()),
            Err(Error::Locked) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
            Err(Error::Busy) => {
                return Err(tr("存储繁忙，请稍后重试", "Storage busy. Try again later.").into());
            }
            Err(Error::Maintenance(ConflictReason::CrossWorkspaceDelegation, _)) => {
                return Err(tr(
                    "此会话包含其他工作目录的子会话，无法删除",
                    "Cannot delete a session with children in other workspaces.",
                )
                .into());
            }
            Err(Error::Maintenance(ConflictReason::WorkspaceOwnership, _)) => {
                return Err(tr(
                    "无法独占临时工作目录，未删除会话",
                    "Temporary workspace not exclusively owned. Session kept.",
                )
                .into());
            }
            Err(e @ (Error::Locked | Error::Maintenance(ConflictReason::OutstandingWork, _))) => {
                return Err(format!(
                    "{}: {e}",
                    tr(
                        "请先停止任务并关闭其他连接，再重试删除",
                        "Stop pending work and close other connections before retrying"
                    )
                ));
            }
            Err(e) => {
                return Err(format!(
                    "{}: {e}",
                    tr(
                        "删除失败，请检查文件占用、权限或目录归属后重试",
                        "Deletion failed. Check open files, permissions and workspace ownership, then retry"
                    )
                ));
            }
        }
    }
}

async fn reject(out: &Sender<Event>, key: Key, command: Command, reason: &str) {
    let event = match command {
        Command::Send(_, text, ..) | Command::Native(_, text, ..) => {
            Event::Rejected(key, text, reason.into())
        }
        Command::Refine(_, id, _) => Event::Refined(key, id, None),
        Command::Edit(..) => Event::Edited(key, Err(reason.into())),
        _ => Event::Error(Some(key), reason.into()),
    };
    let _ = out.send(event).await;
}

async fn send(writer: &mut Writer, message: ClientMessage) -> Result<()> {
    timeout(Duration::from_secs(3), writer.send(&message))
        .await
        .context(tr("写入 e-server 超时", "Timed out writing to e-server"))??;
    Ok(())
}

async fn receive(reader: &mut Reader) -> Result<ServerMessage> {
    match reader.recv().await?.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            tr("e-server 已断开连接", "e-server disconnected"),
        )
    })? {
        ServerMessage::Error { message } => bail!("e-server: {message}"),
        message => Ok(message),
    }
}

async fn subscribe(
    endpoint: &Endpoint,
    target: AttachTarget,
    key: Key,
    rx: &Receiver<Command>,
    out: &Sender<Event>,
    models: Sender<Models>,
    snapshots: Arc<std::path::Path>,
) -> Result<()> {
    let (mut reader, mut writer) = endpoint
        .connect_or_launch()
        .await
        .context(tr("连接 e-server 失败", "Failed to connect to e-server"))?
        .split();
    send(&mut writer, ClientMessage::AttachWithCharts { target }).await?;
    let mut client = timeout(
        Duration::from_secs(15),
        Client::attach(
            &mut reader,
            key,
            out.clone(),
            models.clone(),
            &snapshots,
            None,
        ),
    )
    .await
    .context(tr("打开会话超时", "Timed out opening session"))??;
    loop {
        let connected = std::time::Instant::now();
        let result = client.listen(&mut reader, &mut writer, rx).await;
        drop((reader, writer));
        if client.transcript.deadline.is_some() {
            client.flush().await?;
        }
        if client.decisions.blocked() {
            out.send(Event::Decision(key, None)).await?;
        }
        if let Some(request) = client.pending.take()
            && let Some(text) = request.text
        {
            let warning = tr(
                "连接中断，送达情况未知；请先检查会话，勿重复发送",
                "Disconnected. Delivery unknown. Check the session before resending.",
            );
            out.send(if request.edit {
                Event::Edited(key, Err(warning.into()))
            } else {
                Event::Rejected(key, text, warning.into())
            })
            .await?;
        }
        if !result.as_ref().is_err_and(|e| e.is::<std::io::Error>()) {
            return result;
        }
        out.send(Event::Directory(key, None)).await?;
        out.send(Event::Control(key, false)).await?;
        if connected.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let target = AttachTarget::Existing {
            conversation: client.session.id.clone(),
            cursor: Some(e_runtime::shared_session::Cursor {
                stream: client.stream.clone(),
                sequence: client.sequence,
                before: client.transcript.before,
            }),
        };
        (reader, writer) = endpoint.connect_or_launch().await?.split();
        send(&mut writer, ClientMessage::AttachWithCharts { target }).await?;
        while let Ok(command) = rx.try_recv() {
            reject(
                out,
                key,
                command,
                tr("连接已重置，未发送", "Connection reset. Not sent."),
            )
            .await;
        }
        client = timeout(
            Duration::from_secs(15),
            Client::attach(
                &mut reader,
                key,
                out.clone(),
                models.clone(),
                &snapshots,
                Some(client),
            ),
        )
        .await
        .context(tr("重新连接超时", "Reconnection timed out"))??;
    }
}

struct Request {
    id: u64,
    text: Option<String>,
    recovering: bool,
    edit: bool,
}

const HISTORY_BATCH: usize = 50;

struct Client {
    key: Key,
    out: Sender<Event>,
    models: Sender<Models>,
    session: Session,
    stream: String,
    sequence: u64,
    control: Control,
    binding: Option<Binding>,
    directory: Arc<Directory>,
    next_id: u64,
    pending: Option<Request>,
    loading: bool,
    history_remaining: usize,
    transcript: Transcript,
    waiting: Vec<Arc<Queued>>,
    decisions: Decisions,
    context_window: Option<u64>,
    usage: Option<TokenUsage>,
    published_context: Option<(u64, Option<u64>)>,
    tasks: Vec<ChildTaskStatus>,
    tasks_changed: bool,
    status: Option<Status>,
    agent: AgentStatus,
    barrier: bool,
}

impl Client {
    async fn attach(
        reader: &mut Reader,
        key: Key,
        out: Sender<Event>,
        models: Sender<Models>,
        snapshots: &Arc<std::path::Path>,
        previous: Option<Self>,
    ) -> Result<Self> {
        let ServerMessage::Attached {
            conversation,
            backend,
            route,
            cwd,
            title,
            stream,
            mode,
            sequence,
            control,
            binding,
            before,
            ..
        } = receive(reader).await?
        else {
            bail!(tr("缺少会话标识", "Missing session ID"))
        };
        if let Some(old) = &previous {
            ensure!(
                old.session.id == conversation,
                tr(
                    "重新连接时会话标识不匹配",
                    "Session ID mismatch on reconnect"
                )
            );
        }
        if matches!(mode, AttachMode::Resume) {
            let mut client = previous.context(tr("未请求续传", "Resume not requested"))?;
            ensure!(
                client.stream == stream
                    && client.sequence == sequence
                    && client.transcript.before == before,
                tr("续传位置不一致", "Resume position mismatch")
            );
            client.control = control;
            client.loading = false;
            client.decisions.control_changed();
            client.renew_directory().await?;
            client
                .out
                .send(Event::Control(key, control.controller))
                .await?;
            return Ok(client);
        }
        let ServerMessage::History {
            before: cursor,
            entries,
        } = receive(reader).await?
        else {
            bail!(tr("缺少初始历史记录", "Missing initial history"))
        };
        ensure!(
            cursor == before,
            tr("历史游标不匹配", "History cursor mismatch")
        );
        let count = match mode {
            AttachMode::Initial => 0,
            AttachMode::Snapshot {
                durable_through,
                state_events,
            } => {
                ensure!(
                    entries
                        .iter()
                        .all(|entry| entry.sequence <= durable_through),
                    tr("历史记录超出快照范围", "History outside snapshot range")
                );
                state_events
            }
            AttachMode::Resume => bail!(tr("未请求续传", "Resume not requested")),
        };
        let mut client = Self {
            key,
            out,
            models,
            session: Session {
                temporary: false,
                id: conversation,
                cwd,
                title,
                route: Route {
                    backend,
                    model: route,
                },
            },
            stream,
            sequence,
            control,
            binding,
            directory: Arc::default(),
            next_id: 0,
            pending: None,
            loading: false,
            history_remaining: HISTORY_BATCH.saturating_sub(entries.len()),
            transcript: Transcript::default(),
            waiting: vec![],
            decisions: Decisions::default(),
            context_window: None,
            usage: entries.is_empty().then(TokenUsage::default),
            published_context: None,
            tasks: Vec::new(),
            tasks_changed: previous.is_some(),
            status: None,
            agent: AgentStatus::Idle,
            barrier: false,
        };
        if let Some(old) = previous {
            client.published_context = old.published_context;
            if old.binding == client.binding {
                client.context_window = old.context_window;
                client.usage = old.usage;
            }
            if !old.waiting.is_empty() {
                client.out.send(Event::Queue(key, vec![])).await?;
            }
            client.decisions = old.decisions;
            client.decisions.retire();
        }
        client
            .transcript
            .source(snapshots.clone(), client.session.id.clone());
        client.transcript.history(entries, before)?;
        client.transcript.restoring = true;
        for _ in 0..count {
            match receive(reader).await? {
                ServerMessage::SnapshotEvent { event } => client.agent_event(event).await?,
                ServerMessage::SnapshotChildDecisions { decisions } if binding.is_some() => {
                    client.decisions.children(decisions)
                }
                ServerMessage::SnapshotChildTasks { tasks } => {
                    client.tasks = tasks;
                    client.tasks_changed = true;
                }
                ServerMessage::SnapshotSubmissions { entries } => {
                    client.transcript.submissions(entries)
                }
                _ => bail!(tr("无效的会话快照", "Invalid session snapshot")),
            }
        }
        client
            .out
            .send(Event::Attached(key, client.session.clone()))
            .await?;
        client
            .out
            .send(Event::Control(key, control.controller))
            .await?;
        client.publish_directory().await?;
        client.publish_queue().await?;
        client.transcript.finish_restore();
        client.flush().await?;
        Ok(client)
    }

    async fn listen(
        &mut self,
        reader: &mut Reader,
        writer: &mut Writer,
        rx: &Receiver<Command>,
    ) -> Result<()> {
        let mut batch = 0;
        let mut since = Instant::now();
        loop {
            self.publish_state().await?;
            if self.history_remaining > 0
                && !self.loading
                && let Some(before) = self.transcript.before
            {
                self.loading = true;
                send(writer, ClientMessage::Older { before }).await?;
            }
            if batch >= 64 || since.elapsed() >= Duration::from_millis(2) {
                plot!("Live.BatchSize", batch);
                tokio::task::yield_now().await;
                since = Instant::now();
                batch = 0;
            }
            batch += 1;
            tokio::select! {
                _ = e_runtime::wait_for_deadline(self.transcript.deadline) => self.flush().await?,
                Ok(command) = rx.recv() => self.command(writer, command).await?,
                message = receive(reader) => self.inbound(message?).await?,
            }
        }
    }

    fn native_available(&self) -> bool {
        self.control.controller
            && self.binding.is_some()
            && self.session.route.backend == BackendId::Pi
    }

    async fn publish_directory(&self) -> Result<()> {
        let directory = self.native_available().then(|| self.directory.clone());
        self.out.send(Event::Directory(self.key, directory)).await?;
        Ok(())
    }

    async fn renew_directory(&mut self) -> Result<()> {
        // A queued invocation may not follow a new connection or control generation.
        self.waiting.clear();
        self.publish_queue().await?;
        self.directory = Arc::new((*self.directory).clone());
        self.publish_directory().await
    }

    async fn publish_queue(&mut self) -> Result<()> {
        let waiting = self.transcript.waiting(&self.waiting);
        if !waiting.is_empty() || !self.waiting.is_empty() {
            self.out
                .send(Event::Queue(self.key, waiting.clone()))
                .await?;
        }
        self.waiting = waiting;
        Ok(())
    }

    async fn flush(&mut self) -> Result<()> {
        if let Some((index, suffix)) = self.transcript.take_append() {
            self.out
                .send(Event::StreamAppend(self.key, index, suffix))
                .await?;
            return Ok(());
        }
        let items = self.transcript.items(&self.decisions);
        self.out
            .send(Event::Responding(self.key, self.transcript.responding()))
            .await?;
        self.out
            .send(Event::LastAnswer(
                self.key,
                self.transcript.last_answer_index(),
            ))
            .await?;
        self.out
            .send(Event::Transcript(
                self.key,
                items,
                self.transcript.before.is_some(),
                std::mem::replace(&mut self.transcript.origin, TranscriptOrigin::Live),
            ))
            .await?;
        Ok(())
    }

    async fn publish_state(&mut self) -> Result<()> {
        let context = self
            .context_window
            .map(|window| (window, self.usage.map(|u| u.context_percent(window))));
        if self.published_context != context {
            self.published_context = context;
            let label = context.map(|(window, percent)| e_frontend::context_label(percent, window));
            self.out.send(Event::ContextUsage(self.key, label)).await?;
        }
        if self.tasks_changed || (self.decisions.changed && !self.tasks.is_empty()) {
            let rows = self
                .tasks
                .iter()
                .map(|task| crate::port::ChildRow {
                    waiting: self.decisions.waiting_for(&task.task),
                    task: task.clone(),
                })
                .collect();
            self.out.send(Event::Children(self.key, rows)).await?;
            self.tasks_changed = false;
        }
        if self.decisions.changed {
            let review = self.decisions.publish(self.control.controller);
            self.out.send(Event::Decision(self.key, review)).await?;
            self.transcript.dirty();
        }
        let status = if self.decisions.blocked()
            || self.transcript.blocked()
            || matches!(self.agent, AgentStatus::Waiting | AgentStatus::Error)
        {
            Status::Blocked
        } else if self.agent != AgentStatus::Idle || self.barrier || self.transcript.busy() {
            Status::Working
        } else if !self.tasks.is_empty() {
            Status::ChildrenOnly
        } else {
            Status::Idle
        };
        if self.status.replace(status) != Some(status) {
            self.out.send(Event::State(self.key, status)).await?;
        }
        Ok(())
    }

    async fn command(&mut self, writer: &mut Writer, command: Command) -> Result<()> {
        if matches!(command, Command::Older(_)) {
            if self.history_remaining == 0 {
                self.history_remaining = HISTORY_BATCH;
            }
            return Ok(());
        }
        let deciding = matches!(command, Command::Decide(..));
        let blocked = if matches!(&command, Command::Send(_, text, ..) | Command::Native(_, text, ..) | Command::Edit(_, _, text) if text.len() > MAX_TEXT_BYTES)
        {
            Some(tr(
                "消息超过服务允许的长度，未发送",
                "Message exceeds server length limit. Not sent.",
            ))
        } else if matches!(&command, Command::Native(_, _, directory, _) if !self.native_available() || !Arc::ptr_eq(directory, &self.directory))
        {
            Some(tr(
                "命令目录或会话已切换，请重新确认",
                "Commands or session changed. Confirm again.",
            ))
        } else if matches!(&command, Command::Edit(_, target, _) if !target.entry.editable() || !self.waiting.iter().any(|row| row.same_revision(target)))
        {
            Some(tr(
                "排队消息已变更，未保存",
                "Queued message changed. Edit not saved.",
            ))
        } else if !self.control.controller && !matches!(command, Command::TakeControl(_)) {
            Some(tr(
                "当前只读，请先接管会话",
                "Read-only. Take control of this session first.",
            ))
        } else if self
            .pending
            .as_ref()
            .is_some_and(|request| !request.recovering || !deciding)
        {
            Some(tr(
                "请等待上一个请求确认",
                "Wait for the previous request to be acknowledged.",
            ))
        } else {
            None
        };
        if let Some(reason) = blocked {
            reject(&self.out, self.key, command, reason).await;
            return Ok(());
        }
        let edit = matches!(command, Command::Edit(..));
        let mut text = None;
        let delivery = |requested| {
            if self.transcript.compacting() {
                PromptDelivery::AfterTurn
            } else {
                requested
            }
        };
        let action = match command {
            Command::Native(_, original, directory, requested) => {
                let action = match directory.action(&original, delivery(requested)) {
                    Ok(action) => action,
                    Err(reason) => {
                        self.out
                            .send(Event::Rejected(self.key, original, reason.into()))
                            .await?;
                        return Ok(());
                    }
                };
                text = Some(original);
                Some(action)
            }
            Command::Send(_, original, route, requested) => {
                text = Some(original.clone());
                Some(Action::Submit {
                    text: original,
                    route,
                    delivery: delivery(requested),
                })
            }
            Command::Edit(_, target, replacement) => {
                text = Some(replacement.clone());
                Some(Action::EditQueuedPrompt {
                    submission: target.entry.id,
                    expected: target.entry.text.clone(),
                    text: replacement,
                })
            }
            Command::CancelChild(_, task) => {
                if !self.tasks.iter().any(|row| row.task == task) {
                    return Ok(());
                }
                Some(Action::CancelChild { task })
            }
            Command::Interrupt(_) => Some(
                cancellable_submission(&self.transcript.queue)
                    .map_or(Action::Interrupt, |submission| Action::CancelQueuedPrompt {
                        submission,
                    }),
            ),
            Command::Rename(_, title) => Some(Action::Rename { title }),
            Command::Refine(_, request, text) => Some(Action::Refine { request, text }),
            Command::TakeControl(_) => None,
            Command::Decide(_, nonce, allow) => {
                let Some(action) = self.decisions.answer(nonce, allow) else {
                    reject(
                        &self.out,
                        self.key,
                        command,
                        tr("此请求已失效", "This request has expired"),
                    )
                    .await;
                    return Ok(());
                };
                if matches!(action, Action::ConfirmRecovery { .. }) {
                    text = self.pending.take().and_then(|request| request.text);
                    if !allow && let Some(original) = text.take() {
                        self.out
                            .send(Event::Rejected(
                                self.key,
                                original,
                                tr("已取消恢复，未发送", "Recovery canceled. Not sent.").into(),
                            ))
                            .await?;
                    }
                }
                Some(action)
            }
            _ => unreachable!(),
        };
        self.next_id = self
            .next_id
            .checked_add(1)
            .context(tr("请求编号耗尽", "Request IDs exhausted"))?;
        let id = self.next_id;
        let generation = self.control.generation;
        self.pending = Some(Request {
            id,
            text,
            recovering: false,
            edit,
        });
        let message = match action {
            Some(action) => ClientMessage::Act {
                generation,
                id,
                binding: self.binding,
                action,
            },
            None => ClientMessage::TakeControl { generation, id },
        };
        send(writer, message).await
    }

    async fn inbound(&mut self, message: ServerMessage) -> Result<()> {
        match message {
            ServerMessage::Refined { request, text } => {
                self.out
                    .send(Event::Refined(self.key, request, text))
                    .await?
            }
            ServerMessage::History { before, entries } if self.loading => {
                self.loading = false;
                self.history_remaining = self.history_remaining.saturating_sub(entries.len());
                self.transcript.history(entries, before)?;
            }
            ServerMessage::Update { sequence, update } => {
                ensure!(
                    self.sequence.checked_add(1) == Some(sequence),
                    tr(
                        "会话更新不连续，请重新打开",
                        "Missing updates. Reopen this session."
                    )
                );
                self.sequence = sequence;
                self.update(update).await?;
            }
            ServerMessage::RecoveryRequired { id } => {
                let request = self
                    .pending
                    .as_mut()
                    .filter(|request| request.id == id && !request.recovering)
                    .context(tr("无效的恢复请求", "Invalid recovery request"))?;
                self.decisions.recovery(
                    id,
                    request
                        .text
                        .as_deref()
                        .context(tr("缺少待恢复输入", "Missing input to recover"))?,
                );
                request.recovering = true;
            }
            ServerMessage::Reply { id, error } => {
                ensure!(
                    self.pending
                        .as_ref()
                        .is_some_and(|request| request.id == id),
                    tr("请求编号不匹配", "Request ID mismatch")
                );
                let request = self.pending.take().unwrap();
                if request.edit {
                    let result = match error {
                        Some(error) => Err(error),
                        None => Ok(request.text.context("Missing edited text")?),
                    };
                    self.out.send(Event::Edited(self.key, result)).await?;
                } else if let Some(error) = error {
                    let event = match request.text {
                        Some(text) => Event::Rejected(self.key, text, error),
                        None => Event::Error(Some(self.key), error),
                    };
                    self.out.send(event).await?;
                } else if request.text.is_some() {
                    self.out.send(Event::Accepted(self.key)).await?;
                }
            }
            _ => bail!(tr("意外的会话消息", "Unexpected session message")),
        }
        Ok(())
    }

    async fn update(&mut self, update: Update) -> Result<()> {
        let key = self.key;
        match update {
            Update::Control(control) => {
                if control.generation != self.control.generation {
                    self.decisions.control_changed();
                    if self
                        .pending
                        .as_ref()
                        .is_some_and(|request| request.recovering)
                        && let Some(text) = self.pending.take().and_then(|request| request.text)
                    {
                        self.out
                            .send(Event::Rejected(
                                key,
                                text,
                                tr(
                                    "控制权已转移，未恢复发送",
                                    "Control transferred. Recovered input was not sent.",
                                )
                                .into(),
                            ))
                            .await?;
                    }
                }
                if control.controller != self.control.controller {
                    self.out
                        .send(Event::Control(key, control.controller))
                        .await?;
                }
                let changed = self.control.generation != control.generation
                    || self.control.controller != control.controller;
                self.control = control;
                if changed {
                    self.renew_directory().await?;
                }
            }
            Update::Binding(binding) => {
                if self.binding != binding {
                    self.binding = binding;
                    self.context_window = None;
                    self.usage = None;
                    self.directory = Arc::default();
                    self.publish_directory().await?;
                    self.agent = AgentStatus::Idle;
                    self.barrier = false;
                    self.decisions.retire();
                    self.transcript.retire();
                }
            }
            Update::Route(route) => {
                let switched = self.session.route.backend != route.backend;
                self.session.route = route.clone();
                if switched {
                    self.directory = Arc::default();
                    self.publish_directory().await?;
                }
                self.out.send(Event::Route(key, route)).await?;
            }
            Update::Title(title) => {
                self.session.title.clone_from(&title);
                self.out.send(Event::Title(key, title)).await?;
            }
            Update::Workspace(cwd) => {
                self.session.cwd = cwd;
                self.out
                    .send(Event::Attached(key, self.session.clone()))
                    .await?;
            }
            Update::Agent(event) => self.agent_event(event).await?,
            Update::SubmissionEcho { submission, record } => {
                self.transcript.echo(submission, record)
            }
            Update::Submissions(entries) => {
                self.transcript.submissions(entries);
                self.publish_queue().await?;
            }
            Update::SessionCreated(_) => self.out.send(Event::RefreshSessions).await?,
            Update::Notice(message) => self.transcript.notice(message),
            Update::Failure(message) => self.failure(message).await?,
            Update::ChildDecisions(decisions) => self.decisions.children(decisions),
            Update::ChildTask(task) => {
                if let Some(old) = self.tasks.iter_mut().find(|old| old.task == task.task) {
                    *old = task;
                } else {
                    self.tasks.push(task);
                }
                self.tasks_changed = true;
            }
            Update::ChildSettled {
                task,
                label,
                succeeded,
                first_line,
            } => {
                let log = self
                    .tasks
                    .iter()
                    .find(|entry| entry.task == task)
                    .and_then(|entry| entry.command_log.clone());
                self.tasks.retain(|entry| entry.task != task);
                self.tasks_changed = true;
                self.transcript.settle(label, succeeded, first_line, log);
            }
        }
        Ok(())
    }

    async fn failure(&mut self, message: String) -> Result<()> {
        self.transcript.notice(message.clone());
        self.out.send(Event::Error(Some(self.key), message)).await?;
        Ok(())
    }

    async fn agent_event(&mut self, event: AgentEvent) -> Result<()> {
        match event {
            AgentEvent::Session(SessionEvent::Attached(session)) => {
                self.agent = session.status;
                self.decisions.session = Some(session.id);
            }
            AgentEvent::Session(SessionEvent::Status(status)) => {
                if matches!(status, AgentStatus::Idle | AgentStatus::Error) {
                    self.transcript.idle();
                }
                self.agent = status;
            }
            AgentEvent::Session(SessionEvent::ControlPending(pending)) => self.barrier = pending,
            AgentEvent::Session(SessionEvent::ExtensionStatus { key, text }) => {
                self.transcript.extension(key, text)
            }
            AgentEvent::Session(SessionEvent::Title(title)) => {
                self.session.title = title;
                self.out
                    .send(Event::Attached(self.key, self.session.clone()))
                    .await?;
            }
            AgentEvent::Timeline(TimelineEvent::Append(record)) => {
                match &record.fact {
                    TimelineFact::AssistantChunk {
                        usage: Some(sample),
                        ..
                    }
                    | TimelineFact::AssistantMessage {
                        usage: Some(sample),
                        ..
                    } if *sample != TokenUsage::default() => self.usage = Some(*sample),
                    TimelineFact::CompactionFinished { error: None, .. }
                    | TimelineFact::AutoCompactionFinished { error: None, .. } => self.usage = None,
                    _ => {}
                }
                self.transcript.append(record);
            }
            AgentEvent::Catalog(CatalogEvent::Commands(commands)) => {
                Arc::make_mut(&mut self.directory).commands = commands;
                self.publish_directory().await?;
            }
            AgentEvent::Catalog(CatalogEvent::Skills(skills)) => {
                Arc::make_mut(&mut self.directory).skills = skills;
                self.publish_directory().await?;
            }
            AgentEvent::Catalog(CatalogEvent::Models { providers, current }) => {
                self.context_window = current
                    .as_ref()
                    .or(self.session.route.model.as_ref())
                    .and_then(|model| {
                        providers
                            .iter()
                            .find(|p| p.id == model.provider)?
                            .models
                            .iter()
                            .find(|m| m.id == model.model)?
                            .context_window
                            .filter(|n| *n > 0)
                    });
                self.models
                    .send((self.session.route.backend, providers))
                    .await?;
            }
            AgentEvent::Interaction(InteractionEvent::Error { message, .. }) => {
                self.failure(message).await?
            }
            AgentEvent::Interaction(InteractionEvent::CommandResult { outcome, text, .. }) => {
                match outcome.as_str() {
                    "unconfirmed" => {
                        self.failure(
                            tr(
                                "命令是否结束尚未确认，后续请求仍在等待",
                                "Command completion unconfirmed. Later requests are waiting.",
                            )
                            .into(),
                        )
                        .await?
                    }
                    "error" => {
                        self.failure(
                            text.unwrap_or_else(|| tr("命令执行失败", "Command failed").into()),
                        )
                        .await?
                    }
                    _ => {
                        if let Some(text) = text {
                            self.transcript.notice(text);
                        }
                    }
                }
            }
            AgentEvent::Interaction(event) => {
                self.decisions
                    .observe(event, self.binding, self.session.route.backend)?
            }
            // Native history and editor replacements do not own shared history or a private draft.
            _ => {}
        }
        Ok(())
    }
}
