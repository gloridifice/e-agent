use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use e_runtime::{
    agent::ModelProvider,
    session_diagnostics::{Owner, Phase, Scope},
    shared_session::Route,
    BackendId,
};
use tokio::sync::OnceCell;

use super::{
    db::Database, root, workspace_path, ArtifactId, Conversation, ConversationId, ConversationInfo,
    Delivery, Error, GitProject, OperationId, RecordPage, Result, ResumePickerEntry, ResumeSummary,
    Store, UsedModel, Watermark,
};

#[derive(Default)]
pub struct BotIndex {
    pub legacy: std::collections::HashMap<String, Vec<String>>,
    pub last_failed: std::collections::HashMap<String, bool>,
    pub routes: std::collections::HashMap<String, Route>,
}

/// Private history metadata and catalog reads, without initialization or migration.
#[derive(Clone)]
pub struct Inspection {
    pub(super) root: Option<PathBuf>,
}

impl Inspection {
    pub fn new(root: Option<PathBuf>) -> Self {
        Self { root }
    }

    pub(super) async fn read<T: Default + Send + 'static>(
        &self,
        query: impl FnOnce(&Database, i64) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let root = self.root.clone();
        blocking(move || match Database::open_existing(root)? {
            Some((db, version)) => query(&db, version),
            None => Ok(T::default()),
        })
        .await
    }

    /// Sparse metadata for the local project tree; never load assignment summaries.
    pub async fn bot_index(&self) -> Result<BotIndex> {
        self.read(|db, version| {
            let mut index = BotIndex::default();
            if version < 28 {
                return Ok(index);
            }
            let mut legacy = db.sql.prepare(
                "SELECT DISTINCT owner, target FROM bot_tasks WHERE legacy=1 ORDER BY owner,target",
            )?;
            let mut rows = legacy.query([])?;
            while let Some(row) = rows.next()? {
                index
                    .legacy
                    .entry(row.get(0)?)
                    .or_default()
                    .push(row.get(1)?);
            }
            let mut routes = db.sql.prepare(
                "SELECT id, shared_route FROM conversations WHERE id IN (SELECT target FROM bot_tasks)
                 AND deleted=0 AND shared_route IS NOT NULL",
            )?;
            let mut rows = routes.query([])?;
            while let Some(row) = rows.next()? {
                index.routes.insert(row.get(0)?, serde_json::from_str(&row.get::<_, String>(1)?)?);
            }
            let mut failed = db.sql.prepare(
                "SELECT t.target, json_extract(r.body,'$.outcome')='failed'
                 FROM (SELECT DISTINCT target FROM bot_tasks) AS t JOIN records AS r ON r.seq=(
                    SELECT seq FROM records WHERE conversation=t.target
                    AND json_extract(body, '$.kind')='run_outcome' ORDER BY seq DESC LIMIT 1)",
            )?;
            index.last_failed = failed
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(index)
        })
        .await
    }

    pub async fn bot_target_origins(&self) -> Result<std::collections::HashMap<String, i64>> {
        self.read(|db, _| {
            if !db.sql.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='bot_target_origins')",
                [],
                |r| r.get::<_, bool>(0),
            )? {
                return Ok(Default::default());
            }
            let mut query = db.sql.prepare(
                "SELECT o.target, o.created_ms FROM bot_target_origins o
                 JOIN conversations c ON c.id=o.target WHERE c.deleted=0",
            )?;
            let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    pub async fn worktree_counts(&self) -> Result<super::tracking::Counts> {
        self.read(|db, _| super::tracking::counts(db)).await
    }

    pub async fn recent(&self) -> Result<Vec<ResumeSummary>> {
        self.read(Database::recent).await
    }

    pub async fn list(&self, after: Option<ConversationId>) -> Result<Vec<ConversationInfo>> {
        self.read(move |db, version| db.conversations(version, after))
            .await
    }

    pub async fn picker_page(
        &self,
        before: Option<(i64, ConversationId)>,
    ) -> Result<Vec<ResumeSummary>> {
        self.read(move |db, version| db.picker_page(version, None, None, before))
            .await
    }

    pub async fn host_picker_roots(
        &self,
        conversation: Option<ConversationId>,
    ) -> Result<Vec<PathBuf>> {
        self.read(move |db, version| db.host_picker_roots(version, conversation.as_ref()))
            .await
    }

    pub async fn host_picker_page(
        &self,
        workspace: &Path,
        before: Option<(i64, ConversationId)>,
    ) -> Result<Vec<ResumeSummary>> {
        let workspace = workspace_path(workspace)?;
        self.read(move |db, version| {
            db.filtered_picker_page(version, None, None, before, Some(&workspace))
        })
        .await
    }

    pub async fn temporary_roots(&self) -> Result<Vec<PathBuf>> {
        self.read(|db, version| {
            if version < 16 {
                return Ok(Vec::new());
            }
            let mut query = db.sql.prepare("SELECT workspace FROM temporary_sessions")?;
            let rows = query.query_map([], |row| Ok(PathBuf::from(row.get::<_, String>(0)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    pub async fn recent_for_picker(
        &self,
        workspace: &Path,
        project: Option<&GitProject>,
    ) -> Result<Vec<ResumePickerEntry>> {
        let workspace = workspace_path(workspace)?;
        let common_dir = project.map(|p| workspace_path(&p.common_dir)).transpose()?;
        Ok(self
            .read(move |db, version| {
                db.picker_page(version, Some(&workspace), common_dir.as_deref(), None)
            })
            .await?
            .into_iter()
            .map(|row| ResumePickerEntry {
                id: row.id,
                title: row.title,
                workspace: row.workspace,
                activity_unix_ms: row.activity_unix_ms,
            })
            .collect())
    }

    pub async fn conversation_info(&self, id: ConversationId) -> Result<Option<ConversationInfo>> {
        self.read(move |db, version| db.inspect_active(&id, version))
            .await
    }

    pub async fn is_scratch_workspace(&self, path: PathBuf) -> Result<bool> {
        let state = self.root.clone();
        blocking(move || match super::environment::state_root(state, false) {
            Ok(dir) => Ok(root::is_scratch(&dir, &path)),
            Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        })
        .await
    }

    pub async fn last_used_model(&self) -> Result<Option<UsedModel>> {
        self.read(|db, version| {
            if version < 6 {
                return Ok(None);
            }
            db.last_used_model()
        })
        .await
    }

    pub async fn detached_model_catalogs(&self) -> Result<Vec<(BackendId, Vec<ModelProvider>)>> {
        self.read(|db, version| {
            if version < 10 {
                return Ok(Vec::new());
            }
            let mut stmt = db
                .sql
                .prepare("SELECT backend, catalog FROM detached_model_catalogs")?;
            let mut rows = stmt.query([])?;
            let mut catalogs = Vec::new();
            while let Some(row) = rows.next()? {
                let backend: String = row.get(0)?;
                let catalog: Vec<u8> = row.get(1)?;
                if let (Some(backend), Ok(providers)) = (
                    BackendId::from_name(&backend),
                    serde_json::from_slice(&catalog),
                ) {
                    catalogs.push((backend, providers));
                }
            }
            Ok(catalogs)
        })
        .await
    }

    pub async fn pending(
        &self,
        id: ConversationId,
        after: Option<OperationId>,
    ) -> Result<Vec<Delivery>> {
        let root = self.root.clone();
        blocking(move || {
            Database::open_inspection(root, &id)?
                .0
                .unsettled(&id, after)
        })
        .await
    }

    /// Capture one watermark. Ordinary history requires inactivity; a delegated transcript is live-readable.
    pub async fn history(&self, id: ConversationId) -> Result<HistoryReader> {
        let state = self.root.clone();
        blocking(move || {
            let (db, version) = Database::open_inspection(state, &id)?;
            let lease = if db.inspect_delegated(&id, version)? {
                None
            } else {
                Some(Arc::new(lock_inactive(&db, version, &id)?))
            };
            Ok(HistoryReader {
                root: db.root.clone(),
                through: db.watermark(&id)?,
                id,
                lease,
            })
        })
        .await
    }

    pub async fn pastes(&self, id: ConversationId) -> Result<Vec<(ArtifactId, i64)>> {
        let state = self.root.clone();
        blocking(move || {
            let (db, version) = Database::open_inspection(state, &id)?;
            let _lease = lock_inactive(&db, version, &id)?;
            super::list_pastes(&db, &id)
        })
        .await
    }

    pub async fn paste(&self, id: ConversationId, artifact: ArtifactId) -> Result<String> {
        let state = self.root.clone();
        blocking(move || {
            let (db, version) = Database::open_inspection(state, &id)?;
            let _lease = lock_inactive(&db, version, &id)?;
            super::verified_paste_path(&db, &id, &artifact)
        })
        .await
    }

    #[cfg(feature = "host")]
    pub async fn publication(&self, id: ConversationId) -> Result<Conversation> {
        let state = self.root.clone();
        let key = id.clone();
        let (root, lease) = blocking(move || {
            let (db, version) = Database::open_inspection(state, &key)?;
            let lease = lock_inactive(&db, version, &key)?;
            Ok((db.root, lease))
        })
        .await?;
        let store = Store::open(Some(root)).await?;
        Ok(Conversation::new(store, id, lease))
    }
}

fn lock_inactive(db: &Database, version: i64, id: &ConversationId) -> Result<fs::File> {
    if db.inspect_delegated(id, version)? {
        return Err(Error::Conflict(
            "delegated child history is read-only; use /tasks or history read",
        ));
    }
    let lease = db.acquire(id)?;
    db.require_inspectable(id, version)?;
    Ok(lease)
}

pub struct HistoryReader {
    root: PathBuf,
    id: ConversationId,
    through: Watermark,
    lease: Option<Arc<fs::File>>,
}

impl HistoryReader {
    pub async fn page(&self, after: Watermark) -> Result<RecordPage> {
        let (root, id, through, lease) = (
            self.root.clone(),
            self.id.clone(),
            self.through,
            self.lease.clone(),
        );
        blocking(move || {
            let _lease = lease;
            let (db, _) = Database::open_inspection(Some(root), &id)?;
            db.records(&id, through, after, false)
        })
        .await
    }
}

pub(super) async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(move || measure_read(job))
        .await
        .map_err(|_| Error::Closed)?
}

pub(super) fn measure_read<T>(read: impl FnOnce() -> Result<T>) -> Result<T> {
    let owner = Owner::new(Scope::Storage);
    let span = owner.span(Phase::StorageRead);
    let result = read();
    span.finish(result.is_ok());
    result
}

#[derive(Clone)]
struct WriteAccess {
    root: Option<PathBuf>,
    worker: Arc<OnceCell<Store>>,
}

impl WriteAccess {
    fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            worker: Arc::new(OnceCell::new()),
        }
    }

    async fn open(&self) -> Result<&Store> {
        self.worker
            .get_or_try_init(|| Store::open(self.root.clone()))
            .await
    }
}

/// Loads the startup catalog and saves successful discovery results. Cannot operate a conversation.
#[derive(Clone)]
pub struct CatalogRefresh(WriteAccess);

impl CatalogRefresh {
    pub fn new(root: Option<PathBuf>) -> Self {
        Self(WriteAccess::new(root))
    }

    pub async fn load(&self) -> Result<(Option<UsedModel>, Vec<(BackendId, Vec<ModelProvider>)>)> {
        Inspection::new(self.0.root.clone()).startup_catalog().await
    }

    pub async fn save(&self, backend: BackendId, providers: &[ModelProvider]) -> Result<()> {
        self.0
            .open()
            .await?
            .save_detached_model_catalog(backend, providers)
            .await
    }
}

impl Inspection {
    /// Retry read-only startup once if SQLite needs to roll back an interrupted write.
    pub async fn startup_catalog(
        &self,
    ) -> Result<(Option<UsedModel>, Vec<(BackendId, Vec<ModelProvider>)>)> {
        let read = async || {
            Ok((
                self.last_used_model().await?,
                self.detached_model_catalogs().await?,
            ))
        };
        match read().await {
            Err(Error::Sqlite(e))
                if e.sqlite_extended_error_code()
                    == Some(rusqlite::ffi::SQLITE_READONLY_ROLLBACK) =>
            {
                let root = self.root.clone();
                blocking(move || Database::recover_rollback(root)).await?;
                read().await
            }
            result => result,
        }
    }
}

/// Explicit offline maintenance. The storage worker owns membership, leases and cleanup.
#[derive(Clone)]
pub struct WorkspaceMaintenance(WriteAccess);

impl WorkspaceMaintenance {
    pub fn new(root: Option<PathBuf>) -> Self {
        Self(WriteAccess::new(root))
    }

    pub async fn create_temporary(
        &self,
        parent: Option<PathBuf>,
        route: Route,
    ) -> Result<(ConversationId, PathBuf)> {
        self.0.open().await?.create_temporary(parent, route).await
    }

    pub async fn delete_temporary(&self, id: ConversationId) -> Result<()> {
        self.0.open().await?.delete_temporary(id).await
    }

    pub async fn delete_project(&self, workspace: PathBuf) -> Result<()> {
        self.0.open().await?.delete_project(workspace).await
    }

    pub async fn delete_session(&self, workspace: PathBuf, id: ConversationId) -> Result<()> {
        self.0.open().await?.delete_session(workspace, id).await
    }

    pub async fn create_scratch_workspace(&self) -> Result<PathBuf> {
        self.0.open().await?.create_scratch_workspace().await
    }

    pub async fn clean_scratch_workspace(&self, path: PathBuf) -> Result<()> {
        self.0.open().await?.clean_scratch_workspace(path).await
    }
}
