//! Local connection handlers and conversation actor registry.

use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

use e_runtime::{
    local_ipc::{Connection, MAX_FRAME_BYTES},
    shared_session::{
        AttachTarget, ClientMessage, Cursor, ServerMessage, ServiceStatus, ShutdownReply,
    },
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::timeout,
};

use crate::storage::{ConversationId, Store};

mod activation;
mod activity;
mod actor;
mod antigravity;
mod catalog;
mod claude;
mod codex;
#[cfg(feature = "lan")]
mod content;
mod continuation;
mod cursor;
mod diagnostics;
mod dsh;
#[cfg(feature = "lan")]
mod gateway;
#[cfg(feature = "lan")]
mod identity;
mod lifecycle;
mod local_frontend;
#[cfg(feature = "lan")]
mod outgoing;
mod pi;
mod presence;
mod project_memory;
mod remote;
use local_frontend::LocalFrontend;
use remote::Remote;

impl e_agent_adapter::mcp::Endpoint for crate::delegation::Bridge {
    fn host_mcp(&self) -> e_runtime::HostMcpServer {
        self.host_mcp()
    }

    fn tool_names(&self) -> Vec<String> {
        self.tool_names().collect()
    }

    fn listed(&self) -> bool {
        self.listed()
    }
}

fn parent_mcp(
    backend: e_runtime::BackendId,
    guidance: crate::prompts::Inputs,
) -> (
    e_agent_adapter::mcp::ParentMcp<crate::delegation::Bridge>,
    oneshot::Receiver<Option<crate::delegation::Bridge>>,
) {
    let (bot, memory) = (guidance.bot, guidance.memory);
    e_agent_adapter::mcp::ParentMcp::new(guidance.for_backend(backend), move || {
        crate::delegation::Bridge::shared_mcp(backend, bot, memory)
    })
}

#[cfg(any(feature = "lan", test))]
#[must_use = "dropping the hold closes the authenticated link"]
pub(crate) struct RemoteHold {
    registry: Arc<Registry>,
    name: String,
    link: watch::Receiver<()>,
    _attachment: lifecycle::Attachment,
}

const HISTORY_REVIEW_PREFIX: &str = "e-history-once-";
const SESSION_LIMIT: usize = e_runtime::session_activity::MAX_ACTORS;
pub(crate) const ACTIVITY_CONNECTIONS: usize = {
    #[cfg(feature = "lan")]
    let proxy = outgoing::ACTIVITY_READERS;
    #[cfg(not(feature = "lan"))]
    let proxy = 0;
    activity::LOCAL_READERS + proxy
};
const QUEUE: usize = 32;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct Service(Arc<Registry>);

struct Registry {
    #[cfg(feature = "lan")]
    gateway: tokio::sync::OnceCell<Arc<gateway::Gateway>>,
    #[cfg(feature = "lan")]
    identity: identity::Provider,
    #[cfg(feature = "lan")]
    outgoing: outgoing::Outgoing,
    prompts: tokio::sync::OnceCell<Arc<crate::prompts::Authority>>,
    bot_log: std::sync::OnceLock<mpsc::Sender<String>>,
    dispatch_log: std::sync::OnceLock<mpsc::Sender<String>>,
    store: Store,
    memory_policy: Arc<project_memory::Policy>,
    sessions: Mutex<Sessions>,
    lifecycle: Arc<lifecycle::Lifecycle>,
    activity: Arc<activity::Hub>,
    presence_changed: watch::Sender<()>,
    catalog_changed: watch::Sender<()>,
}

#[derive(Default)]
struct Sessions {
    next_actor: u64,
    next_client: u64,
    #[cfg(any(feature = "lan", test))]
    links: HashMap<String, watch::Sender<()>>,
    entries: HashMap<ConversationId, Session>,
}

#[derive(Default)]
struct BranchLaunch {
    pi_approval: Option<(std::path::PathBuf, bool)>,
    executable: Option<(e_runtime::BackendId, std::path::PathBuf)>,
}

struct Session {
    tx: mpsc::Sender<Command>,
    retiring: bool,
    task: JoinHandle<()>,
    presence: presence::Current,
    bot_results: Arc<tokio::sync::Notify>,
}

impl Session {
    fn finished(&self) -> bool {
        self.task.is_finished() || (self.retiring && self.tx.is_closed())
    }
}

type Wire = Arc<ServerMessage>;

type ResourceStore = Arc<tokio::sync::OnceCell<crate::remote_resources::ConversationResources>>;

struct Joined {
    initial: Vec<Wire>,
    visitor: Option<ResourceStore>,
}

#[cfg(feature = "lan")]
struct ResourceAccess {
    lease: crate::storage::Conversation,
    store: ResourceStore,
}

enum Command {
    SessionCreated(String),
    BotControl(Box<actor::BotControl>),
    BotManage(Box<actor::BotManage>),
    Start {
        assignment: Option<Box<e_runtime::bot::Task>>,
        local_origin: bool,
        prompt: String,
        title: Option<String>,
        route: e_runtime::shared_session::Route,
        reply: watch::Sender<actor::Startup>,
    },
    Join {
        client: u64,
        selected_workspace: Option<cursor::SelectedWorkspace>,
        remote: Option<Remote>,
        frontend: Option<LocalFrontend>,
        cursor: Option<Cursor>,
        out: mpsc::Sender<Wire>,
        reply: oneshot::Sender<Result<Joined, String>>,
    },
    Message {
        client: u64,
        message: ClientMessage,
    },
    #[cfg(feature = "lan")]
    Resources {
        client: u64,
        upload: Option<(u64, u64, Option<e_runtime::Binding>)>,
        reply: oneshot::Sender<ResourceAccess>,
    },
    #[cfg(feature = "lan")]
    Files {
        client: u64,
        message: ClientMessage,
        files: anyhow::Result<crate::remote_resources::PendingSubmission>,
    },
    #[cfg(any(feature = "lan", test))]
    ReleaseRemote {
        link: watch::Receiver<()>,
        done: oneshot::Sender<()>,
    },
    Leave {
        client: u64,
        explicit: bool,
        attachment: lifecycle::Attachment,
    },
}

impl Registry {
    fn catalog_changed(&self, _workspace: &std::path::Path) {
        self.catalog_changed.send_replace(());
        #[cfg(feature = "lan")]
        if let Some(gateway) = self.gateway.get() {
            gateway.catalog_changed(_workspace);
        }
    }

    fn retire_if_detached(&self, id: &ConversationId) -> bool {
        let mut sessions = self.sessions.lock().unwrap();
        let Some(session) = sessions.entries.get_mut(id) else {
            return true;
        };
        // Each attaching or attached client holds a sender from this same lock.
        if session.tx.strong_count() != 1 {
            return false;
        }
        session.retiring = true;
        true
    }

    fn start_actor(
        self: &Arc<Self>,
        sessions: &mut Sessions,
        id: ConversationId,
        new: Option<activation::New>,
        branch: BranchLaunch,
    ) -> anyhow::Result<mpsc::Sender<Command>> {
        anyhow::ensure!(
            sessions.entries.len() < SESSION_LIMIT,
            "Session service conversation capacity reached"
        );
        sessions.next_actor = sessions
            .next_actor
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Conversation instances exhausted"))?;
        let instance = sessions.next_actor;
        let activity = self.lifecycle.actor(instance).ok_or_else(closed_service)?;
        let (tx, rx) = mpsc::channel(QUEUE);
        let (publisher, presence) = presence::channel(self.presence_changed.clone());
        let bot_results = Arc::new(tokio::sync::Notify::new());
        let task = tokio::spawn(actor::run(
            self.store.clone(),
            id.clone(),
            instance,
            new,
            branch,
            Arc::downgrade(self),
            rx,
            bot_results.clone(),
            publisher,
            activity,
        ));
        sessions.entries.insert(
            id,
            Session {
                tx: tx.clone(),
                retiring: false,
                task,
                presence,
                bot_results,
            },
        );
        Ok(tx)
    }

    async fn assignment_session(
        self: &Arc<Self>,
        id: ConversationId,
        reopen: bool,
    ) -> anyhow::Result<mpsc::Sender<Command>> {
        loop {
            let retiring = {
                let mut sessions = self.sessions.lock().unwrap();
                anyhow::ensure!(!self.lifecycle.stopping(), "Session service is stopping");
                sessions.entries.retain(|_, s| !s.finished());
                match sessions.entries.get(&id) {
                    Some(s) if !s.retiring => return Ok(s.tx.clone()),
                    _ if !reopen => anyhow::bail!("No live assignment to control"),
                    Some(s) => s.tx.clone(),
                    None => {
                        return self.start_actor(&mut sessions, id, None, BranchLaunch::default())
                    }
                }
            };
            retiring.closed().await;
        }
    }

    fn start_independent(
        self: &Arc<Self>,
        parent: &ConversationId,
        new: activation::New,
        prompt: String,
        title: Option<String>,
        assignment: Option<Box<e_runtime::bot::Task>>,
        local_origin: bool,
    ) -> anyhow::Result<watch::Receiver<actor::Startup>> {
        let id = match &assignment {
            Some(task) => ConversationId::parse(&task.target)?,
            None => ConversationId::random()?,
        };
        let route = e_runtime::shared_session::Route {
            backend: new.backend,
            model: new.route.clone(),
        };
        let (reply, monitor) = watch::channel(None);
        let origin = {
            let mut sessions = self.sessions.lock().unwrap();
            anyhow::ensure!(!self.lifecycle.stopping(), "Session service is stopping");
            sessions.entries.retain(|_, session| !session.finished());
            anyhow::ensure!(!sessions.entries.contains_key(&id), "Session ID collision");
            let origin = sessions
                .entries
                .get(parent)
                .ok_or_else(|| anyhow::anyhow!("Parent retired"))?
                .tx
                .downgrade();
            let tx = self.start_actor(
                &mut sessions,
                id.clone(),
                Some(new),
                BranchLaunch::default(),
            )?;
            tx.try_send(Command::Start {
                assignment,
                local_origin,
                prompt,
                title,
                route,
                reply,
            })
            .map_err(|_| anyhow::anyhow!("Session failed to start"))?;
            origin
        };
        let mut started = monitor.clone();
        tokio::spawn(async move {
            let accepted = started
                .wait_for(|value| value.is_some())
                .await
                .is_ok_and(|v| matches!(&*v, Some(Ok(_))));
            if accepted {
                if let Some(tx) = origin.upgrade() {
                    let _ = tx.send(Command::SessionCreated(id.as_str().into())).await;
                }
            }
        });
        Ok(monitor)
    }

    fn start_branch(
        self: &Arc<Self>,
        id: ConversationId,
        options: BranchLaunch,
    ) -> anyhow::Result<()> {
        let mut sessions = self.sessions.lock().unwrap();
        anyhow::ensure!(!self.lifecycle.stopping(), "Session service is stopping");
        sessions.entries.retain(|_, session| !session.finished());
        anyhow::ensure!(
            !sessions.entries.contains_key(&id),
            "Branch conversation already opened"
        );
        self.start_actor(&mut sessions, id, None, options)?;
        Ok(())
    }
}

impl Service {
    pub fn new(store: Store) -> Self {
        Self::with_project_memory(store, None)
    }

    pub(crate) fn with_project_memory(store: Store, path: Option<std::path::PathBuf>) -> Self {
        let memory_policy = project_memory::Policy::new(path, store.project_memory_default);
        Self(Arc::new(Registry {
            #[cfg(feature = "lan")]
            gateway: Default::default(),
            #[cfg(feature = "lan")]
            identity: identity::Provider::new(store.root.clone()),
            #[cfg(feature = "lan")]
            outgoing: Default::default(),
            prompts: Default::default(),
            bot_log: Default::default(),
            dispatch_log: Default::default(),
            store,
            memory_policy,
            sessions: Mutex::default(),
            lifecycle: lifecycle::Lifecycle::new(),
            activity: Default::default(),
            presence_changed: watch::channel(()).0,
            catalog_changed: watch::channel(()).0,
        }))
    }

    async fn session(&self, target: AttachTarget) -> anyhow::Result<(u64, mpsc::Sender<Command>)> {
        e_runtime::platform::prepare_search_path().await;
        let (id, new) = match target {
            AttachTarget::Existing { conversation, .. } => {
                (ConversationId::parse(&conversation)?, None)
            }
            AttachTarget::NewCodex {
                cwd,
                executable,
                route,
            } => (
                ConversationId::random()?,
                Some(activation::New {
                    project_approval: None,
                    backend: e_runtime::BackendId::Codex,
                    cwd,
                    executable,
                    route,
                }),
            ),
            AttachTarget::NewPi {
                project_approval,
                cwd,
                executable,
                route,
            } => (
                ConversationId::random()?,
                Some(activation::New {
                    project_approval,
                    backend: e_runtime::BackendId::Pi,
                    cwd,
                    executable,
                    route,
                }),
            ),
            AttachTarget::NewAntigravity {
                cwd,
                executable,
                route,
            } => (
                ConversationId::random()?,
                Some(activation::New {
                    project_approval: None,
                    backend: e_runtime::BackendId::Antigravity,
                    cwd,
                    executable,
                    route,
                }),
            ),
            AttachTarget::NewCursor {
                cwd,
                executable,
                route,
            } => (
                ConversationId::random()?,
                Some(activation::New {
                    project_approval: None,
                    backend: e_runtime::BackendId::Cursor,
                    cwd,
                    executable,
                    route,
                }),
            ),
            AttachTarget::NewOmp {
                cwd,
                executable,
                route,
            } => (
                ConversationId::random()?,
                Some(activation::New {
                    project_approval: None,
                    backend: e_runtime::BackendId::Omp,
                    cwd,
                    executable,
                    route,
                }),
            ),
            AttachTarget::NewClaude {
                cwd,
                executable,
                route,
            } => (
                ConversationId::random()?,
                Some(activation::New {
                    project_approval: None,
                    backend: e_runtime::BackendId::Claude,
                    cwd,
                    executable,
                    route,
                }),
            ),
            AttachTarget::NewDsh { cwd, executable } => (
                ConversationId::random()?,
                Some(activation::New {
                    project_approval: None,
                    backend: e_runtime::BackendId::Dsh,
                    cwd,
                    executable,
                    route: None,
                }),
            ),
        };
        if new
            .as_ref()
            .is_some_and(|plan| !plan.backend.available_for_selection())
        {
            anyhow::bail!(e_runtime::BackendId::OMP_OPT_IN);
        }
        loop {
            let retiring = {
                let mut sessions = self.0.sessions.lock().unwrap();
                anyhow::ensure!(!self.0.lifecycle.stopping(), "Session service is stopping");
                sessions.entries.retain(|_, session| !session.finished());
                let session = sessions.entries.get(&id);
                anyhow::ensure!(
                    new.is_none() || session.is_none(),
                    "Conversation ID collision"
                );
                if let Some(session) = session.filter(|session| session.retiring) {
                    session.tx.clone()
                } else {
                    let client = sessions
                        .next_client
                        .checked_add(1)
                        .ok_or_else(|| anyhow::anyhow!("Client IDs exhausted"))?;
                    let tx = match session {
                        Some(session) => session.tx.clone(),
                        None => {
                            self.0
                                .start_actor(&mut sessions, id, new, BranchLaunch::default())?
                        }
                    };
                    sessions.next_client = client;
                    return Ok((client, tx));
                }
            };
            // The actor keeps its receiver through worker cleanup and lease release.
            retiring.closed().await;
        }
    }

    async fn prompts(&self) -> io::Result<&Arc<crate::prompts::Authority>> {
        self.0
            .prompts
            .get_or_try_init(|| async {
                tokio::task::spawn_blocking(crate::prompts::Authority::load)
                    .await
                    .map(Arc::new)
                    .map_err(io::Error::other)
            })
            .await
    }

    async fn inspect_service(&self, mut connection: Connection) -> io::Result<()> {
        let (active_work, other_clients) = self.0.lifecycle.inspect(connection.peer_pid());
        let status = ServiceStatus {
            executable: std::env::current_exe()?,
            pid: std::process::id(),
            active_work,
            other_clients,
        };
        timeout(WRITE_TIMEOUT, connection.send(&status)).await?
    }

    async fn shutdown_for_update(&self, mut connection: Connection) -> io::Result<()> {
        let lifecycle = &self.0.lifecycle;
        let reply = match lifecycle.try_stop_for_update(connection.peer_pid()) {
            Ok(()) => ShutdownReply::Accepted,
            Err(reason) => ShutdownReply::Blocked { reason },
        };
        let result = timeout(WRITE_TIMEOUT, connection.send(&reply)).await;
        if matches!(reply, ShutdownReply::Accepted) {
            lifecycle.stop();
        }
        result?
    }

    pub(crate) async fn serve_probe(&self, mut connection: Connection) -> io::Result<()> {
        match timeout(WRITE_TIMEOUT, connection.recv()).await?? {
            Some(ClientMessage::InspectService) => self.inspect_service(connection).await,
            Some(ClientMessage::ShutdownForUpdate) => self.shutdown_for_update(connection).await,
            Some(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not an update probe request",
            )),
            None => Ok(()),
        }
    }

    pub async fn serve(&self, mut connection: Connection) -> io::Result<()> {
        let lifecycle = &self.0.lifecycle;
        let pid = connection.peer_pid();
        let (target, frontend, attachment) = match timeout(WRITE_TIMEOUT, connection.recv())
            .await??
        {
            Some(ClientMessage::InspectService) => return self.inspect_service(connection).await,
            Some(ClientMessage::ShutdownForUpdate) => {
                return self.shutdown_for_update(connection).await
            }
            Some(ClientMessage::Attach { target }) => {
                let attachment = lifecycle.reserve(pid).ok_or_else(closed_service)?;
                self.prompts().await?;
                (target, None, attachment)
            }
            Some(ClientMessage::ReadPrompts { frontend }) => {
                let prompts = self.prompts().await?;
                return timeout(WRITE_TIMEOUT, connection.send(&prompts.settings(frontend)))
                    .await?;
            }
            Some(ClientMessage::AttachWithPrompts {
                target,
                frontend,
                continuity,
            }) => {
                let attachment = lifecycle.reserve(pid).ok_or_else(closed_service)?;
                let (revision, settings) = self.prompts().await?.registration(frontend);
                timeout(WRITE_TIMEOUT, connection.send(&settings)).await??;
                let sections = timeout(WRITE_TIMEOUT, connection.recv())
                    .await??
                    .ok_or_else(closed_service)?;
                match crate::prompts::Registration::new(frontend, revision, &settings, sections) {
                    Ok(registration) => (
                        target,
                        Some(LocalFrontend {
                            registration,
                            pid,
                            continuity,
                        }),
                        attachment,
                    ),
                    Err(e) => {
                        return connection
                            .send(&ServerMessage::Error {
                                message: e.to_string(),
                            })
                            .await
                    }
                }
            }
            #[cfg(feature = "lan")]
            Some(ClientMessage::ManageHost) => return self.manage_host(connection).await,
            #[cfg(feature = "lan")]
            Some(ClientMessage::VisitHost) => {
                return self.visit_host(connection).await.map_err(io::Error::other)
            }
            #[cfg(feature = "lan")]
            Some(ClientMessage::VisitStream) => {
                let _observer = lifecycle.observe(pid).ok_or_else(closed_service)?;
                return self
                    .0
                    .outgoing
                    .stream(connection)
                    .await
                    .map_err(io::Error::other);
            }
            Some(ClientMessage::LocalCatalog { request }) => {
                return self.catalog(connection, request).await;
            }
            Some(ClientMessage::ReadPermissionLevel) => {
                let value = tokio::task::spawn_blocking(crate::permissions::preference)
                    .await
                    .map_err(io::Error::other)?
                    .map_err(|e| e.to_string());
                return timeout(WRITE_TIMEOUT, connection.send(&value)).await?;
            }
            Some(ClientMessage::WatchActivity) => {
                let _observer = lifecycle.observe(pid).ok_or_else(closed_service)?;
                return self.0.activity.watch(connection).await;
            }
            Some(ClientMessage::WatchCatalog) => {
                let _observer = lifecycle.observe(pid).ok_or_else(closed_service)?;
                let mut changes = self.0.catalog_changed.subscribe();
                let (mut reader, mut writer) = connection.split();
                tokio::select! {
                    result = async {
                        loop {
                            timeout(WRITE_TIMEOUT, writer.send(&())).await??;
                            changes.changed().await.map_err(closed)?;
                        }
                    } => return result,
                    result = reader.recv::<ClientMessage>() => return result.map(|_| ()),
                }
            }
            Some(ClientMessage::WatchPresence { conversations }) => {
                let _observer = lifecycle.observe(pid).ok_or_else(closed_service)?;
                return presence::watch(&self.0, connection, conversations).await;
            }
            _ => return Ok(()),
        };
        self.subscribe(connection.split(), target, frontend, None, attachment)
            .await
    }

    async fn subscribe(
        &self,
        (mut reader, mut writer): (e_runtime::local_ipc::Reader, e_runtime::local_ipc::Writer),
        target: AttachTarget,
        frontend: Option<LocalFrontend>,
        remote: Option<Remote>,
        attachment: lifecycle::Attachment,
    ) -> io::Result<()> {
        let visitor = remote.is_some();
        let error_message = |message: String| ServerMessage::Error {
            message: if visitor {
                "Session unavailable".into()
            } else {
                message
            },
        };
        let (cursor, workspace) = match &target {
            AttachTarget::Existing { cursor, .. } => (cursor.clone(), None),
            AttachTarget::NewCodex { cwd, .. }
            | AttachTarget::NewPi { cwd, .. }
            | AttachTarget::NewAntigravity { cwd, .. }
            | AttachTarget::NewClaude { cwd, .. }
            | AttachTarget::NewCursor { cwd, .. }
            | AttachTarget::NewOmp { cwd, .. }
            | AttachTarget::NewDsh { cwd, .. } => (None, cwd.as_deref()),
        };
        let selected_workspace = workspace
            .filter(|_| !visitor)
            .and_then(cursor::SelectedWorkspace::capture);
        let (client, tx) = match self.session(target).await {
            Ok(session) => session,
            Err(error) => {
                return timeout(
                    WRITE_TIMEOUT,
                    writer.send(&error_message(error.to_string())),
                )
                .await?
            }
        };
        #[cfg(feature = "lan")]
        let content = remote.as_ref().and_then(|r| r.content.clone());
        #[cfg(feature = "lan")]
        if let Some(content) = &content {
            content.bind(client, &tx);
        }
        let (out, mut updates) = mpsc::channel(QUEUE);
        let (reply, joined) = oneshot::channel();
        tx.send(Command::Join {
            client,
            selected_workspace,
            remote,
            frontend,
            cursor,
            out,
            reply,
        })
        .await
        .map_err(closed)?;
        let mut departure = Departure {
            tx: &tx,
            client,
            attachment: Some(attachment),
            explicit: false,
        };
        let Joined {
            initial,
            visitor: projection,
        } = match joined.await.map_err(closed)? {
            Ok(joined) => joined,
            Err(message) => {
                return timeout(WRITE_TIMEOUT, writer.send(&error_message(message))).await?
            }
        };
        departure.attachment.as_ref().unwrap().confirm();
        let result = tokio::select! {
            result = async {
                let mut initial = initial.into_iter();
                loop {
                    let message = match initial.next() {
                        Some(message) => message,
                        None => match updates.recv().await { Some(message) => message, None => break },
                    };
                    #[cfg(feature = "lan")]
                    if let Some(content) = &content { content.observe(&message); }
                    write_update(&mut writer, message, projection.as_ref()).await?;
                }
                Ok(())
            } => result,
            result = async {
                loop {
                    #[cfg(feature = "lan")]
                    let frame = if let Some(content) = &content {
                        use e_runtime::session_client::remote::VisitorFrame;
                        match reader.recv().await? {
                            Some(VisitorFrame::Ordinary(message)) => {
                                if matches!(message, ClientMessage::Act { .. } | ClientMessage::TakeControl { .. }) {
                                    content.cancel_upload();
                                }
                                Some(message)
                            }
                            Some(VisitorFrame::Files { batch, message: message @ ClientMessage::Act { action: e_runtime::shared_session::Action::Submit { .. }, .. } }) => {
                                let files = content.prepare(batch, &message).await;
                                tx.send(Command::Files { client, message, files }).await.map_err(closed)?;
                                continue;
                            }
                            Some(_) => return Err(io::ErrorKind::InvalidData.into()),
                            None => None,
                        }
                    } else { reader.recv().await? };
                    #[cfg(not(feature = "lan"))]
                    let frame = reader.recv().await?;
                    match frame {
                        None => return Ok(()),
                        Some(ClientMessage::Detach) => {
                            departure.explicit = true;
                            return Ok(());
                        }
                        Some(message @ (ClientMessage::Act { .. } | ClientMessage::Older { .. } | ClientMessage::TakeControl { .. } | ClientMessage::SvgPalette { .. })) => {
                            tx.send(Command::Message { client, message }).await.map_err(closed)?;
                        }
                        Some(message @ (ClientMessage::ReleaseLocalShell { .. } | ClientMessage::AssignmentInput { .. })) if !visitor => {
                            tx.send(Command::Message { client, message }).await.map_err(closed)?;
                        }
                        Some(_) => return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid subscription message")),
                    }
                }
            } => result,
        };
        drop(updates);
        if let Ok(permit) = tx.reserve().await {
            permit.send(departure.command());
        }
        result
    }

    pub(crate) async fn stop_when_idle(&self) {
        self.0.lifecycle.stop_when_idle().await;
    }

    pub(crate) async fn wait_stopped(&self) {
        self.0.lifecycle.wait_stopped().await;
    }

    pub async fn shutdown(&self) {
        self.0.lifecycle.stop();
        #[cfg(feature = "lan")]
        if let Some(gateway) = self.0.gateway.get() {
            gateway.stop().await;
        }
        let sessions = std::mem::take(&mut self.0.sessions.lock().unwrap().entries);
        for (_, session) in sessions {
            let _ = session.task.await;
        }
        self.0.store.tracking.drain().await;
    }
}

async fn write_update(
    writer: &mut e_runtime::local_ipc::Writer,
    message: Wire,
    visitor: Option<&ResourceStore>,
) -> io::Result<()> {
    let message = if let Some(resources) = visitor {
        let Some(projected) = remote::project(message, resources.get()) else {
            return Ok(());
        };
        projected
    } else {
        message
    };
    timeout(WRITE_TIMEOUT, writer.send(&*message)).await?
}

// A cancelled gateway task must leave even if it was still waiting for Join.
struct Departure<'a> {
    tx: &'a mpsc::Sender<Command>,
    client: u64,
    attachment: Option<lifecycle::Attachment>,
    explicit: bool,
}

impl Departure<'_> {
    fn command(&mut self) -> Command {
        Command::Leave {
            client: self.client,
            explicit: self.explicit,
            attachment: self.attachment.take().unwrap(),
        }
    }
}

impl Drop for Departure<'_> {
    fn drop(&mut self) {
        if self.attachment.is_some() {
            if let Err(mpsc::error::TrySendError::Full(command)) = self.tx.try_send(self.command())
            {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(command).await;
                });
            }
        }
    }
}

fn closed_service() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "session service is stopping")
}

fn closed(_: impl std::fmt::Debug) -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "conversation actor stopped")
}

#[cfg(test)]
mod tracking_tests;

fn measure(message: &ServerMessage) -> anyhow::Result<usize> {
    let size = serde_json::to_vec(message)?.len();
    anyhow::ensure!(
        size <= MAX_FRAME_BYTES,
        "Session update exceeds local IPC frame limit"
    );
    Ok(size)
}
