//! Execution-host directory. Only local management may register, refresh or change sharing.
mod files;
mod models;
#[cfg(test)]
pub(crate) mod tests;

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

use anyhow::{ensure, Context, Result};
use e_runtime::host_catalog::{
    Conversation, ConversationCursor, ConversationPage, Workspace, WorkspaceId,
};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use tokio::{sync::Semaphore, task::spawn_blocking};

use crate::storage::{self, ConversationId, Inspection, PAGE_SIZE};

#[derive(Clone)]
pub struct HostCatalog {
    state: PathBuf,
    config_file: PathBuf,
    inspection: Inspection,
    workers: Arc<Semaphore>,
    hidden: Arc<RwLock<HashSet<ConversationId>>>,
    #[cfg(feature = "lan")]
    sharing: tokio::sync::watch::Sender<()>,
}

const DENIED: &str = "workspace or conversation unavailable";

#[derive(Debug)]
pub(crate) struct WorkspaceUnavailable;

impl std::fmt::Display for WorkspaceUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(DENIED)
    }
}

struct Registry {
    db: Connection,
    private: Vec<PathBuf>,
}

impl Registry {
    fn open(state: PathBuf, temporary: Vec<PathBuf>, initialize: bool) -> Result<Self> {
        let dir = state.join("host-catalog");
        storage::ensure_private_directory(&dir)?;
        let path = dir.join("workspaces.sqlite3");
        for suffix in ["", "-journal", "-shm", "-wal"] {
            storage::root::check_if_exists(
                &dir.join(format!("workspaces.sqlite3{suffix}")),
                false,
            )?;
        }
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        if initialize {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let db = Connection::open_with_flags(path, flags)?;
        if initialize {
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS workspaces (
                id TEXT PRIMARY KEY NOT NULL, path TEXT UNIQUE NOT NULL, canonical TEXT UNIQUE NOT NULL,
                identity TEXT UNIQUE NOT NULL, shared INTEGER NOT NULL DEFAULT 1
            )",
            )?;
        }
        let mut private = vec![state.canonicalize()?];
        for path in temporary {
            if files::local(&path) {
                private.push(path.canonicalize().unwrap_or(path));
            }
        }
        Ok(Self { db, private })
    }

    fn identify(&self, path: &Path) -> Result<(PathBuf, String)> {
        let canonical = files::ordinary(path)?;
        ensure!(
            !self.private.iter().any(|p| canonical.starts_with(p)),
            DENIED
        );
        Ok((canonical, storage::directory_identity(path)?))
    }

    fn register(
        &self,
        path: &Path,
        canonical: &Path,
        identity: &str,
    ) -> Result<Option<WorkspaceId>> {
        // Keep stale rows as tombstones: neither a moved directory nor its replacement
        // may silently regain access through a later history refresh.
        let id = ConversationId::random()?;
        let path = path.to_str().context(DENIED)?;
        let key = canonical.to_str().context(DENIED)?;
        self.db.execute(
            "INSERT INTO workspaces(id,path,canonical,identity) VALUES(?,?,?,?) ON CONFLICT DO NOTHING",
            params![id, path, key, identity],
        )?;
        Ok(self
            .db
            .query_row(
                "SELECT id FROM workspaces WHERE canonical=? AND identity=?",
                params![key, identity],
                |row| row.get(0).map(WorkspaceId),
            )
            .optional()?)
    }

    fn resolve(&self, id: &WorkspaceId) -> Result<PathBuf> {
        self.locate(id, true).context(WorkspaceUnavailable)
    }

    fn locate(&self, id: &WorkspaceId, require_shared: bool) -> Result<PathBuf> {
        ensure!(id.0.len() == 32, DENIED);
        let (path, key, identity): (String, String, String) = self
            .db
            .query_row(
                "SELECT path,canonical,identity FROM workspaces WHERE id=? AND (NOT ? OR shared=1)",
                params![id.0, require_shared],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .context(DENIED)?;
        let path = PathBuf::from(path);
        ensure!(
            self.identify(&path)? == (PathBuf::from(key), identity),
            DENIED
        );
        Ok(path)
    }
}

impl HostCatalog {
    /// `config_file` is A's config.toml, not a value supplied by a visitor.
    pub async fn open(state: Option<PathBuf>, config_file: PathBuf) -> Result<Self> {
        ensure!(
            config_file.is_absolute(),
            "expected absolute host configuration path"
        );
        let state = spawn_blocking(move || -> Result<_> {
            let state = storage::resolve_state_root(state)?;
            Registry::open(state.clone(), Vec::new(), true)?;
            Ok(state)
        })
        .await??;
        let catalog = Self {
            inspection: Inspection::new(Some(state.clone())),
            state,
            config_file,
            workers: Arc::new(Semaphore::new(4)),
            hidden: Default::default(),
            #[cfg(feature = "lan")]
            sharing: tokio::sync::watch::channel(()).0,
        };
        catalog.refresh().await?;
        Ok(catalog)
    }

    async fn registry<T: Send + 'static>(
        &self,
        f: impl FnOnce(Registry) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        // A periodic identity check must queue behind other reads, not retire a busy mount.
        let permit = self.workers.clone().acquire_owned().await?;
        let temporary = self.inspection.temporary_roots().await?;
        let state = self.state.clone();
        spawn_blocking(move || {
            let _permit = permit;
            f(Registry::open(state, temporary, false)?)
        })
        .await?
    }

    /// Merge local picker history at startup and on local directory invalidation.
    pub async fn refresh(&self) -> Result<()> {
        let paths = self.inspection.host_picker_roots(None).await?;
        self.registry(move |registry| {
            for path in paths {
                if let Ok((key, identity)) = registry.identify(&path) {
                    registry.register(&path, &key, &identity)?;
                }
            }
            Ok(())
        })
        .await
    }

    pub async fn register(&self, path: PathBuf) -> Result<WorkspaceId> {
        self.registry(move |registry| {
            let (key, identity) = registry.identify(&path)?;
            registry.register(&path, &key, &identity)?.context(DENIED)
        })
        .await
    }

    #[cfg(feature = "lan")]
    pub(crate) fn sharing_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.sharing.subscribe()
    }

    pub async fn set_shared(&self, id: &WorkspaceId, shared: bool) -> Result<()> {
        let id = id.clone();
        #[cfg(feature = "lan")]
        let sharing = self.sharing.clone();
        self.registry(move |registry| {
            ensure!(
                registry.db.execute(
                    "UPDATE workspaces SET shared=? WHERE id=?",
                    params![shared, id.0]
                )? == 1,
                DENIED
            );
            #[cfg(feature = "lan")]
            sharing.send_replace(());
            Ok(())
        })
        .await
    }

    pub async fn list_workspaces(&self) -> Result<Vec<Workspace>> {
        Ok(self
            .projects(true)
            .await?
            .into_iter()
            .map(|(w, _)| w)
            .collect())
    }

    #[cfg(feature = "lan")]
    pub(crate) async fn managed_workspaces(&self) -> Result<Vec<(Workspace, bool)>> {
        self.projects(false).await
    }

    async fn projects(&self, require_shared: bool) -> Result<Vec<(Workspace, bool)>> {
        self.registry(move |registry| {
            let mut stmt = registry.db.prepare(
                "SELECT id,shared FROM workspaces WHERE NOT ? OR shared=1 ORDER BY path",
            )?;
            let mut result = Vec::new();
            for row in stmt.query_map([require_shared], |r| {
                Ok((WorkspaceId(r.get(0)?), r.get(1)?))
            })? {
                let (id, shared) = row?;
                if let Ok(path) = registry.locate(&id, require_shared) {
                    result.push((
                        Workspace {
                            id,
                            name: path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned(),
                            path: path.to_string_lossy().into_owned(),
                        },
                        shared,
                    ));
                }
            }
            Ok(result)
        })
        .await
    }

    #[cfg(feature = "lan")]
    pub(crate) async fn check_publication(
        &self,
        workspace: &Path,
        conversation: &ConversationId,
    ) -> Result<()> {
        let path = workspace.to_str().context(DENIED)?.to_owned();
        self.registry(move |registry| {
            let id = registry.db.query_row(
                "SELECT id FROM workspaces WHERE path=?",
                [&path],
                |row| Ok(WorkspaceId(row.get(0)?)),
            )?;
            ensure!(registry.resolve(&id)? == Path::new(&path), DENIED);
            Ok(())
        })
        .await?;
        self.check_conversation(workspace, conversation.clone())
            .await
    }

    async fn check_conversation(&self, path: &Path, id: ConversationId) -> Result<()> {
        ensure!(
            self.inspection
                .host_picker_roots(Some(id))
                .await?
                .first()
                .is_some_and(|root| root.as_os_str() == path.as_os_str()),
            DENIED
        );
        Ok(())
    }

    pub async fn resolve(&self, id: &WorkspaceId, conversation: Option<&str>) -> Result<PathBuf> {
        let workspace = id.clone();
        let path = self
            .registry(move |registry| registry.resolve(&workspace))
            .await?;
        if let Some(conversation) = conversation {
            self.check_conversation(&path, ConversationId::parse(conversation)?)
                .await?;
        }
        Ok(path)
    }

    /// A live actor lease keeps its ordinary conversation membership stable until
    /// a checkout change. Recheck the pinned directory without rereading history.
    #[cfg(feature = "lan")]
    pub(crate) async fn activity_root(&self, id: WorkspaceId, path: PathBuf) -> Result<()> {
        let permit = self.workers.clone().acquire_owned().await?;
        let state = self.state.clone();
        spawn_blocking(move || {
            let _permit = permit;
            let current = Registry::open(state, Vec::new(), false)?.resolve(&id)?;
            ensure!(
                current.as_os_str() == path.as_os_str(),
                WorkspaceUnavailable
            );
            Ok(())
        })
        .await?
    }

    #[cfg(feature = "lan")]
    pub(crate) fn replace_hidden(&self, ids: HashSet<ConversationId>) {
        *self.hidden.write().unwrap() = ids;
    }

    pub async fn list_conversations(
        &self,
        id: &WorkspaceId,
        cursor: Option<ConversationCursor>,
    ) -> Result<ConversationPage> {
        let before = match cursor {
            Some(c) => Some((c.activity_unix_ms, ConversationId::parse(&c.id)?)),
            None => None,
        };
        let path = self.resolve(id, None).await?;
        let rows = self.inspection.host_picker_page(&path, before).await?;
        let next = rows
            .last()
            .filter(|_| rows.len() == PAGE_SIZE)
            .map(|r| ConversationCursor {
                activity_unix_ms: r.activity_unix_ms.unwrap_or_default(),
                id: r.id.as_str().to_owned(),
            });
        let hidden = self.hidden.read().unwrap();
        let conversations = rows
            .into_iter()
            .map(|r| Conversation {
                hidden: hidden.contains(&r.id),
                id: r.id.as_str().to_owned(),
                title: r.title.chars().take(256).collect(),
                activity_unix_ms: r.activity_unix_ms,
            })
            .collect();
        Ok(ConversationPage {
            conversations,
            next,
        })
    }
}
