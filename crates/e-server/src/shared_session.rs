//! Local connection handlers and conversation actor registry.

use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

use e_runtime::{
    local_ipc::{Connection, MAX_FRAME_BYTES},
    shared_session::{AttachTarget, ClientMessage, Cursor, ServerMessage},
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::timeout,
};

use crate::storage::{ConversationId, Store};

mod activation;
mod actor;
mod antigravity;
mod claude;
mod codex;
mod cursor;
mod dsh;
mod lifecycle;
mod pi;
mod presence;

const SESSION_LIMIT: usize = 32;
const QUEUE: usize = 32;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct Service(Arc<Registry>);

struct Registry {
    prompts: tokio::sync::OnceCell<Arc<crate::prompts::Authority>>,
    store: Store,
    sessions: Mutex<Sessions>,
    lifecycle: Arc<lifecycle::Lifecycle>,
    presence_changed: watch::Sender<()>,
}

#[derive(Default)]
struct Sessions {
    next_actor: u64,
    next_client: u64,
    entries: HashMap<ConversationId, Session>,
}

#[derive(Default)]
struct BranchLaunch {
    pi_approval: Option<(std::path::PathBuf, bool)>,
    executable: Option<(e_runtime::BackendId, std::path::PathBuf)>,
    dsh: Option<dsh::Options>,
}

struct Session {
    tx: mpsc::Sender<Command>,
    retiring: bool,
    task: JoinHandle<()>,
    presence: presence::Current,
}

impl Session {
    fn finished(&self) -> bool {
        self.task.is_finished() || (self.retiring && self.tx.is_closed())
    }
}

type Wire = Arc<ServerMessage>;

enum Command {
    SessionCreated(String),
    Start {
        prompt: String,
        title: Option<String>,
        route: e_runtime::shared_session::Route,
        reply: watch::Sender<actor::Startup>,
    },
    Join {
        client: u64,
        frontend: Option<crate::prompts::Registration>,
        cursor: Option<Cursor>,
        out: mpsc::Sender<Wire>,
        reply: oneshot::Sender<Result<Vec<Wire>, String>>,
    },
    Message {
        client: u64,
        message: ClientMessage,
    },
    Leave {
        client: u64,
        attachment: lifecycle::Attachment,
    },
}

impl Registry {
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
        let (tx, rx) = mpsc::channel(QUEUE);
        let (publisher, presence) = presence::channel(self.presence_changed.clone());
        let task = tokio::spawn(actor::run(
            self.store.clone(),
            id.clone(),
            instance,
            new,
            branch,
            Arc::downgrade(self),
            rx,
            publisher,
            self.lifecycle.actor(instance),
        ));
        sessions.entries.insert(
            id,
            Session {
                tx: tx.clone(),
                retiring: false,
                task,
                presence,
            },
        );
        Ok(tx)
    }

    fn start_independent(
        self: &Arc<Self>,
        parent: &ConversationId,
        new: activation::New,
        prompt: String,
        title: Option<String>,
    ) -> anyhow::Result<watch::Receiver<actor::Startup>> {
        let id = ConversationId::random()?;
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
        Self(Arc::new(Registry {
            prompts: Default::default(),
            store,
            sessions: Mutex::default(),
            lifecycle: lifecycle::Lifecycle::new(),
            presence_changed: watch::channel(()).0,
        }))
    }

    async fn session(&self, target: AttachTarget) -> anyhow::Result<(u64, mpsc::Sender<Command>)> {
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
                    dsh: None,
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
                    dsh: None,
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
                    dsh: None,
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
                    dsh: None,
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
                    dsh: None,
                }),
            ),
            AttachTarget::NewDsh { cwd, url, mode } => (
                ConversationId::random()?,
                Some(activation::New {
                    project_approval: None,
                    backend: e_runtime::BackendId::Dsh,
                    cwd,
                    executable: None,
                    route: None,
                    dsh: Some(dsh::Options::new(url, mode)?),
                }),
            ),
        };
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

    pub async fn serve(&self, mut connection: Connection) -> io::Result<()> {
        let prompts = self
            .0
            .prompts
            .get_or_try_init(|| async {
                tokio::task::spawn_blocking(crate::prompts::Authority::load)
                    .await
                    .map(Arc::new)
                    .map_err(io::Error::other)
            })
            .await?;
        let (target, frontend) = match timeout(WRITE_TIMEOUT, connection.recv()).await?? {
            Some(ClientMessage::Attach { target }) => (target, None),
            Some(ClientMessage::ReadPrompts { frontend }) => {
                return timeout(WRITE_TIMEOUT, connection.send(&prompts.settings(frontend)))
                    .await?;
            }
            Some(ClientMessage::AttachWithPrompts { target, frontend }) => {
                let (revision, settings) = prompts.registration(frontend);
                timeout(WRITE_TIMEOUT, connection.send(&settings)).await??;
                let sections = timeout(WRITE_TIMEOUT, connection.recv())
                    .await??
                    .ok_or_else(closed_service)?;
                match crate::prompts::Registration::new(frontend, revision, &settings, sections) {
                    Ok(registration) => (target, Some(registration)),
                    Err(e) => {
                        return connection
                            .send(&ServerMessage::Error {
                                message: e.to_string(),
                            })
                            .await
                    }
                }
            }
            Some(ClientMessage::ReadPermissionLevel) => {
                let value = tokio::task::spawn_blocking(crate::permissions::preference)
                    .await
                    .map_err(io::Error::other)?
                    .map_err(|e| e.to_string());
                return timeout(WRITE_TIMEOUT, connection.send(&value)).await?;
            }
            Some(ClientMessage::WatchPresence { conversations }) => {
                return presence::watch(&self.0, connection, conversations).await;
            }
            _ => return Ok(()),
        };
        let attachment = self.0.lifecycle.reserve().ok_or_else(closed_service)?;
        let cursor = match &target {
            AttachTarget::Existing { cursor, .. } => cursor.clone(),
            AttachTarget::NewCodex { .. }
            | AttachTarget::NewPi { .. }
            | AttachTarget::NewAntigravity { .. }
            | AttachTarget::NewClaude { .. }
            | AttachTarget::NewCursor { .. }
            | AttachTarget::NewDsh { .. } => None,
        };
        let (client, tx) = match self.session(target).await {
            Ok(session) => session,
            Err(error) => {
                return connection
                    .send(&ServerMessage::Error {
                        message: error.to_string(),
                    })
                    .await
            }
        };
        let (out, mut updates) = mpsc::channel(QUEUE);
        let (reply, joined) = oneshot::channel();
        tx.send(Command::Join {
            client,
            frontend,
            cursor,
            out,
            reply,
        })
        .await
        .map_err(closed)?;
        let initial = match joined.await.map_err(closed)? {
            Ok(initial) => initial,
            Err(message) => return connection.send(&ServerMessage::Error { message }).await,
        };
        attachment.confirm();
        let (mut reader, mut writer) = connection.split();
        let result = tokio::select! {
            result = async {
                for message in initial {
                    timeout(WRITE_TIMEOUT, writer.send(&*message)).await??;
                }
                while let Some(message) = updates.recv().await {
                    timeout(WRITE_TIMEOUT, writer.send(&*message)).await??;
                }
                Ok(())
            } => result,
            result = async {
                loop {
                    match reader.recv().await? {
                        None | Some(ClientMessage::Detach) => return Ok(()),
                        Some(ClientMessage::Attach { .. } | ClientMessage::AttachWithPrompts { .. } | ClientMessage::ReadPrompts { .. } | ClientMessage::WatchPresence { .. } | ClientMessage::ReadPermissionLevel) => return Err(io::Error::new(io::ErrorKind::InvalidData, "connection already subscribed")),
                        Some(message) => tx.send(Command::Message {client, message}).await.map_err(closed)?,
                    }
                }
            } => result,
        };
        drop(updates);
        // Keep the reservation until the actor processes earlier client commands and Leave.
        let _ = tx.send(Command::Leave { client, attachment }).await;
        result
    }

    pub(crate) async fn stop_when_idle(&self) {
        self.0.lifecycle.stop_when_idle().await;
    }

    pub async fn shutdown(&self) {
        self.0.lifecycle.stop();
        let sessions = std::mem::take(&mut self.0.sessions.lock().unwrap().entries);
        for (_, session) in sessions {
            let _ = session.task.await;
        }
        self.0.store.tracking.drain().await;
    }
}

fn closed_service() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "session service is stopping")
}

fn closed(_: impl std::fmt::Debug) -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "conversation actor stopped")
}

fn measure(message: &ServerMessage) -> anyhow::Result<usize> {
    let size = serde_json::to_vec(message)?.len();
    anyhow::ensure!(
        size <= MAX_FRAME_BYTES,
        "Session update exceeds local IPC frame limit"
    );
    Ok(size)
}
