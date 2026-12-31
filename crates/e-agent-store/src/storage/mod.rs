//! Application-owned history data. All SQLite and filesystem work runs on one bounded worker.
mod access;
#[cfg(feature = "host")]
mod bot;
#[cfg(feature = "host")]
pub use bot::MemoryScope;
mod bot_history;
mod config_edit;
pub mod observation;
mod project_memory_upgrade;
pub use config_edit::ConfigEdit;
pub mod context;
pub use context::{ContextKind, ContextMessage, ContextQuery, ContextRange};
mod db;
mod environment;
pub mod error;
pub mod model;
pub use environment::{config_root, initialize_environment};
pub mod root;
mod tasks;
mod temporary;
mod usage_stats;
#[cfg(windows)]
pub use temporary::directory_handle;
pub use temporary::identity as directory_identity;
#[cfg(test)]
mod tests;
pub mod tracking;

pub use access::{BotIndex, CatalogRefresh, HistoryReader, Inspection, WorkspaceMaintenance};
pub use error::{ConflictReason, Error, Result};
pub use model::*;
pub use tasks::{
    AppTask, CallbackIdentity, CallbackPolicy, ReadyReturn, ReturnClaim, ReturnDestination,
    ReturnEvidence, ReturnMode, ReturnPage, TaskAdmission, TaskChildState, TaskDeliveryState,
    TaskDetails, TaskTranscript, ACTIVE_TASK_LIMIT, COMMAND_LIMIT, DELEGATION_BATCH_LIMIT,
    WATCH_LIMIT, WATCH_TARGET,
};

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};

use e_runtime::{agent::ModelProvider, BackendId};
use rusqlite::{params, OptionalExtension};
use tokio::sync::{mpsc, oneshot, Semaphore};

use crate::artifacts::{self, Artifact, ArtifactKind};
use db::Database;

const QUEUE_CAPACITY: usize = 8;
const WRITE_LOCK_TIMEOUT: Duration = Duration::from_secs(3);
const PAGE_ADMISSION_TIMEOUT: Duration = Duration::from_millis(750);
const MAX_HANDOFF_ITEMS: usize = 256;
pub const MAX_INDEX_PARTS: usize = 64;
pub const MAX_INDEX_ATTACHMENTS: usize = 64;
type IndexAttachments = HashMap<(BindingId, ArtifactId), Artifact>;

type Job = Box<dyn FnOnce(&mut Database) + Send>;

/// Prepares the private state root without opening SQLite or acquiring a conversation lease.
pub fn resolve_state_root(override_path: Option<PathBuf>) -> Result<PathBuf> {
    environment::state_root(override_path, true)
}

/// Creates or verifies an owner-only directory under an already verified private parent.
pub fn ensure_private_directory(path: &Path) -> Result<()> {
    root::private_directory(path, true)
}

#[derive(Clone)]
pub struct Store {
    pub root: PathBuf,
    tx: mpsc::Sender<Job>,
    pages: Arc<Semaphore>,
    pub tracking: tracking::Tracker,
    pub project_memory_default: bool,
}

impl Store {
    pub async fn open(state_root: Option<PathBuf>) -> Result<Self> {
        Self::open_with_settings(state_root, config_root()).await
    }

    async fn open_with_settings(
        state_root: Option<PathBuf>,
        settings: Option<PathBuf>,
    ) -> Result<Self> {
        let (tx, mut rx) = mpsc::channel::<Job>(QUEUE_CAPACITY);
        let (ready, opened) = oneshot::channel();
        thread::Builder::new()
            .name("eagent-history".into())
            .spawn(move || {
                let mut db =
                    match Database::open_writer(state_root, settings.as_deref()).and_then(|db| {
                        let default = db.sql.query_row(
                            "SELECT enabled FROM project_memory_defaults WHERE singleton=1",
                            [],
                            |row| row.get::<_, bool>(0),
                        )?;
                        Ok((db, default))
                    }) {
                        Ok(db) => {
                            let (db, default) = db;
                            let counts = tracking::counts(&db).unwrap_or_else(|err| {
                                eprintln!("Worktree tracking unavailable: {err}");
                                Default::default()
                            });
                            if ready.send(Ok((db.root.clone(), counts, default))).is_err() {
                                return;
                            }
                            db
                        }
                        Err(error) => {
                            let _ = ready.send(Err(error));
                            return;
                        }
                    };
                while let Some(work) = rx.blocking_recv() {
                    work(&mut db);
                }
            })?;
        let (root, counts, project_memory_default) = opened.await.map_err(|_| Error::Closed)??;
        Ok(Self {
            tx,
            root,
            pages: Arc::new(Semaphore::new(QUEUE_CAPACITY / 2)),
            tracking: tracking::Tracker::new(counts),
            project_memory_default,
        })
    }

    async fn request<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Database) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (tx, rx) = oneshot::channel();
        // A full queue can be waiting on the worker's SQLite writer lock.
        let permit = tokio::time::timeout(WRITE_LOCK_TIMEOUT, self.tx.reserve())
            .await
            .map_err(|_| Error::Busy)?
            .map_err(|_| Error::Closed)?;
        permit.send(Box::new(move |db| {
            let _ = tx.send(f(db));
        }));
        // A submitted job may commit even if the waiting caller is dropped.
        rx.await.map_err(|_| Error::Closed)?
    }

    #[cfg(windows)]
    pub async fn editor_pane_directory(&self) -> Result<PathBuf> {
        self.request(|db| {
            let path = db.root.join("editor-panes");
            root::ensure_directory(&path)?;
            Ok(path)
        })
        .await
    }

    pub async fn create_scratch_workspace(&self) -> Result<PathBuf> {
        self.request(|db| root::create_scratch(&db.root)).await
    }

    pub async fn clean_scratch_workspace(&self, path: PathBuf) -> Result<()> {
        let workspace = workspace_path(&path)?;
        self.request(move |db| {
            if !db.workspace_is_referenced(&workspace)? {
                root::remove_empty_scratch(&db.root, &path)?;
            }
            Ok(())
        })
        .await
    }

    pub async fn is_scratch_workspace(&self, path: PathBuf) -> Result<bool> {
        self.request(move |db| Ok(root::is_scratch(&db.root, &path)))
            .await
    }

    pub async fn inspect_pending(
        root: Option<PathBuf>,
        id: ConversationId,
        after: Option<OperationId>,
    ) -> Result<Vec<Delivery>> {
        Inspection::new(root).pending(id, after).await
    }

    fn inspection(&self) -> Inspection {
        Inspection::new(Some(self.root.clone()))
    }

    pub async fn last_used_model(&self) -> Result<Option<UsedModel>> {
        self.inspection().last_used_model().await
    }

    pub async fn detached_model_catalogs(&self) -> Result<Vec<(BackendId, Vec<ModelProvider>)>> {
        self.inspection().detached_model_catalogs().await
    }

    pub async fn save_detached_model_catalog(
        &self,
        backend: BackendId,
        providers: &[ModelProvider],
    ) -> Result<()> {
        let catalog = serde_json::to_vec(providers)?;
        self.request(move |db| {
            db.sql.execute(
                "INSERT INTO detached_model_catalogs (backend, catalog) VALUES (?, ?)
                 ON CONFLICT(backend) DO UPDATE SET catalog=excluded.catalog",
                params![backend.name(), catalog],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn recent(&self) -> Result<Vec<ResumeSummary>> {
        self.inspection().recent().await
    }

    pub async fn recent_for_picker(
        &self,
        workspace: &Path,
        project: Option<&GitProject>,
    ) -> Result<Vec<ResumePickerEntry>> {
        self.inspection()
            .recent_for_picker(workspace, project)
            .await
    }

    /// Across all projects, ordered by descending activity and conversation ID.
    pub async fn picker_page(
        &self,
        before: Option<(i64, ConversationId)>,
    ) -> Result<Vec<ResumeSummary>> {
        self.inspection().picker_page(before).await
    }

    pub async fn list(&self, after: Option<ConversationId>) -> Result<Vec<ConversationInfo>> {
        self.inspection().list(after).await
    }

    /// Read workspace metadata without acquiring or reconciling a conversation lease.
    pub async fn conversation_info(&self, id: ConversationId) -> Result<Option<ConversationInfo>> {
        self.inspection().conversation_info(id).await
    }

    pub async fn create(
        &self,
        id: ConversationId,
        workspace: PathBuf,
        title: String,
    ) -> Result<Conversation> {
        self.create_in_project(id, workspace, title, None).await
    }

    pub async fn create_in_project(
        &self,
        id: ConversationId,
        workspace: PathBuf,
        title: String,
        checkout: Option<GitCheckout>,
    ) -> Result<Conversation> {
        self.insert_conversation(id, workspace, title, checkout, None, true)
            .await
    }

    pub async fn create_provisional(
        &self,
        id: ConversationId,
        workspace: PathBuf,
        checkout: Option<GitCheckout>,
        previous: Option<&Path>,
    ) -> Result<Conversation> {
        self.insert_conversation(
            id,
            workspace,
            DEFAULT_CONVERSATION_TITLE.into(),
            checkout,
            previous,
            false,
        )
        .await
    }

    async fn insert_conversation(
        &self,
        id: ConversationId,
        workspace: PathBuf,
        title: String,
        checkout: Option<GitCheckout>,
        previous: Option<&Path>,
        saved: bool,
    ) -> Result<Conversation> {
        label(&title, 512)?;
        let workspace = workspace_path(&workspace)?;
        let previous = previous.map(workspace_path).transpose()?;
        let (main, common, root) = checkout
            .as_ref()
            .map(checkout_paths)
            .transpose()?
            .map_or((None, None, None), |(main, common, root)| {
                (Some(main), Some(common), Some(root))
            });
        let key = id.clone();
        let file = self
            .request(move |db| {
                let file = db.acquire(&key)?;
                let tx = db.sql.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                temporary::reject_nested(&tx, Path::new(&workspace))?;
                tx.execute(
                    "INSERT INTO conversations (id, workspace, title, project_root, git_common_dir, worktree_root, previous_workspace, saved)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    params![key, workspace, title, main, common, root, previous, saved],
                )?;
                tx.commit()?;
                Ok(file)
            })
            .await?;
        Ok(Conversation::new(self.clone(), id, file))
    }

    pub async fn recoverable_ids(&self, ids: Vec<ConversationId>) -> Result<Vec<ConversationId>> {
        self.request(move |db| {
            let mut recoverable = Vec::new();
            for id in ids {
                if db.is_recoverable(&id)? {
                    recoverable.push(id);
                }
            }
            Ok(recoverable)
        })
        .await
    }

    pub async fn acquire(&self, id: ConversationId) -> Result<Conversation> {
        let key = id.clone();
        let file = self
            .request(move |db| {
                if db.is_delegated(&key)? {
                    return Err(Error::Conflict(
                        "delegated child history is read-only; use /tasks or history read",
                    ));
                }
                db.require_recoverable(&key)?;
                let file = db.acquire(&key)?;
                db.require_recoverable(&key)?;
                db.reconcile(&key)?;
                Ok(file)
            })
            .await?;
        Ok(Conversation::new(self.clone(), id, file))
    }

    pub async fn delegated_watermark(&self, id: ConversationId) -> Result<Option<Watermark>> {
        self.request(move |db| {
            if !db.is_delegated(&id)? {
                return Ok(None);
            }
            db.require_recoverable(&id)?;
            Ok(Some(db.watermark(&id)?))
        })
        .await
    }

    pub async fn delegated_records(
        &self,
        id: ConversationId,
        through: Watermark,
        after: Watermark,
    ) -> Result<RecordPage> {
        self.request(move |db| {
            if !db.is_delegated(&id)? {
                return Err(Error::Missing("delegated child conversation not found"));
            }
            db.records(&id, through, after, false)
        })
        .await
    }

    /// Deletes application history for one exact execution directory, never a Git scope.
    pub async fn delete_project(&self, workspace: PathBuf) -> Result<()> {
        let workspace = workspace_path(&workspace)?;
        self.request(move |db| db.delete_group(&workspace, None))
            .await
    }

    pub(super) async fn delete_session(
        &self,
        workspace: PathBuf,
        id: ConversationId,
    ) -> Result<()> {
        let workspace = workspace_path(&workspace)?;
        self.request(move |db| db.delete_session(&workspace, &id))
            .await
    }

    /// Also retries interrupted deletion. Stop native control and drop every lease first.
    pub async fn delete(&self, id: ConversationId) -> Result<()> {
        self.request(move |db| {
            if db.is_delegated(&id)? {
                return Err(Error::Conflict(
                    "delegated child history belongs to its parent task",
                ));
            }
            let _file = db.acquire(&id)?;
            db.delete(&id)
        })
        .await
    }
}

fn list_pastes(db: &Database, id: &ConversationId) -> Result<Vec<(ArtifactId, i64)>> {
    let mut query = db.sql.prepare(
        "SELECT id, bytes FROM artifacts WHERE conversation = ? AND kind = ? ORDER BY id LIMIT ?",
    )?;
    let rows = query
        .query_map(
            params![
                id,
                ArtifactKind::Paste as i64,
                artifacts::MAX_FILES as i64 + 1
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.len() > artifacts::MAX_FILES {
        return Err(Error::Limit("conversation artifact count exceeded"));
    }
    Ok(rows)
}

fn verified_paste_path(
    db: &Database,
    id: &ConversationId,
    artifact: &ArtifactId,
) -> Result<String> {
    let file = db.artifact(id, artifact)?;
    if file.kind != ArtifactKind::Paste {
        return Err(Error::Invalid("expected a paste artifact"));
    }
    artifacts::verify(&file)?;
    artifacts::quoted_path(&file.path)
}

fn workspace_path(path: &Path) -> Result<String> {
    path.to_str()
        .filter(|p| !p.contains('\0') && p.len() <= 8192 && path.is_absolute())
        .map(str::to_owned)
        .ok_or(Error::Invalid(
            "workspace must be an absolute UTF-8 path (up to 8192 bytes)",
        ))
}

fn checkout_paths(checkout: &GitCheckout) -> Result<(String, String, String)> {
    Ok((
        workspace_path(&checkout.project.main)?,
        workspace_path(&checkout.project.common_dir)?,
        workspace_path(&checkout.root)?,
    ))
}

/// A lease owns native-control exclusivity for this one application conversation.
/// Retain it until the native runtime and pending application work are retired.
#[derive(Clone)]
pub struct Conversation {
    store: Store,
    id: ConversationId,
    lease: Arc<fs::File>,
}

enum Retirement {
    Failed,
    StoppedDsh,
    ControllerSend,
}

impl Conversation {
    pub fn store(&self) -> &Store {
        &self.store
    }

    fn new(store: Store, id: ConversationId, lease: fs::File) -> Self {
        Self {
            store,
            id,
            lease: Arc::new(lease),
        }
    }

    async fn request<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Database, &ConversationId) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (id, lease) = (self.id.clone(), self.lease.clone());
        self.store
            .request(move |db| {
                let _lease = lease;
                f(db, &id)
            })
            .await
    }

    pub fn id(&self) -> &ConversationId {
        &self.id
    }

    pub async fn title_state(&self) -> Result<(bool, bool)> {
        self.request(|db, id| Ok(db.sql.query_row(
            "SELECT manual_title, EXISTS(SELECT 1 FROM records WHERE conversation = ?1 AND CASE WHEN json_valid(body) THEN json_extract(body, '$.kind') END = 'user') FROM conversations WHERE id = ?1",
            [id.as_str()], |row| Ok((row.get(0)?, row.get(1)?)),
        )?)).await
    }

    pub async fn save_title(&self, title: String, manual: bool) -> Result<()> {
        label(&title, 512)?;
        self.request(move |db, id| {
            db.sql.execute(
                "UPDATE conversations SET title = ?2, manual_title = ?3 WHERE id = ?1",
                params![id.as_str(), title, manual],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn is_recoverable(&self) -> Result<bool> {
        self.request(|db, id| db.is_recoverable(id)).await
    }

    pub async fn keep_seeded_history(&self) -> Result<()> {
        self.request(|db, id| db.mark_saved(id)).await
    }

    pub async fn discard_if_empty(&self) -> Result<()> {
        self.request(|db, id| {
            if !db.is_recoverable(id)? {
                db.delete(id)?;
            }
            Ok(())
        })
        .await
    }

    pub async fn info(&self) -> Result<ConversationInfo> {
        self.request(|db, id| db.active(id)).await
    }

    pub async fn remember_project(&self, checkout: &GitCheckout) -> Result<()> {
        let (main, common, root) = checkout_paths(checkout)?;
        self.request(move |db, id| {
            let changed = db.sql.execute(
                "UPDATE conversations SET project_root = ?, git_common_dir = ?, worktree_root = ?
                 WHERE id = ? AND deleted = 0 AND project_root IS NULL AND git_common_dir IS NULL",
                params![main, common, root, id],
            )?;
            if changed != 1 {
                return Err(Error::Conflict(
                    "conversation project already set or unavailable",
                ));
            }
            Ok(())
        })
        .await
    }

    pub async fn switch_workspace(&self, previous: &Path, target: &Path) -> Result<()> {
        let previous = workspace_path(previous)?;
        let target = workspace_path(target)?;
        self.request(move |db, id| {
            let tx = db.sql.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            temporary::reject_nested(&tx,Path::new(&target))?;
            if temporary::is_temporary(&tx,id)? {return Err(Error::Conflict("temporary workspace cannot change"));}
            let changed = tx.execute(
                "UPDATE conversations SET previous_workspace = workspace, workspace = ?1, worktree_root = ?1,
                    activity_ms = CAST(unixepoch('subsec') * 1000 AS INTEGER)
                 WHERE id = ? AND deleted = 0 AND project_root IS NOT NULL AND workspace = ?",
                params![target, id, previous],
            )?;
            if changed != 1 { return Err(Error::Conflict("conversation workspace changed or is unavailable")); }
            tx.commit()?;
            Ok(())
        }).await
    }

    pub async fn add_binding(&self, binding: Binding) -> Result<()> {
        label(&binding.agent_instance, 256)?;
        label(&binding.compatibility, 512)?;
        if let Some(native) = &binding.native {
            check_native(native)?;
        }
        self.request(move |db, id| {
            let count: i64 = db.sql.query_row("SELECT count(*) FROM bindings WHERE conversation = ?", [id], |r| r.get(0))?;
            if count >= MAX_BINDINGS as i64 { return Err(Error::Limit("conversation binding limit reached")); }
            db.sql.execute("INSERT INTO bindings (conversation, id, agent_instance, compatibility, resume_ref, source_id)
                VALUES (?, ?, ?, ?, ?, ?)", params![id, binding.id, binding.agent_instance, binding.compatibility,
                binding.native.as_ref().map(|n| n.resume_ref.as_str()), binding.native.as_ref().map(|n| n.source_id.as_str())])?;
            Ok(())
        }).await
    }

    pub async fn attach_native(&self, binding: BindingId, session: NativeSession) -> Result<()> {
        check_native(&session)?;
        self.request(move |db, id| {
            let updated = db.sql.execute("UPDATE bindings SET resume_ref = ?, source_id = ?
                WHERE conversation = ? AND id = ? AND (resume_ref IS NULL OR (resume_ref = ? AND source_id = ?))",
                params![session.resume_ref, session.source_id, id, binding, session.resume_ref, session.source_id])?;
            if updated != 1 { return Err(Error::Conflict("binding is missing or already has a different native session")); }
            Ok(())
        }).await
    }

    pub async fn retire_failed_binding(&self, binding: BindingId, confirmed: bool) -> Result<()> {
        self.retire_binding(binding, confirmed, Retirement::Failed)
            .await
    }

    /// Exclude the old binding from dispatch without changing its delivery evidence.
    pub async fn retire_for_new_input(&self, binding: BindingId) -> Result<()> {
        self.retire_binding(binding, true, Retirement::ControllerSend)
            .await
    }

    /// Requires verified process cleanup and explicit user confirmation of force end.
    pub async fn retire_stopped_dsh(&self, binding: BindingId) -> Result<()> {
        self.retire_binding(binding, true, Retirement::StoppedDsh)
            .await
    }

    async fn retire_binding(
        &self,
        binding: BindingId,
        confirmed: bool,
        reason: Retirement,
    ) -> Result<()> {
        self.request(move |db, id| {
            let changed = db.sql.execute(
                "INSERT INTO retired_bindings (conversation, binding)
                 SELECT c.id, b.id FROM conversations c JOIN bindings b
                 ON b.conversation = c.id AND b.id = c.active_binding
                 WHERE c.id = ?1 AND b.id = ?2 AND (
                    (?4 AND b.agent_instance IN ('pi', 'codex', 'antigravity', 'claude', 'cursor'))
                    OR (?5 AND b.agent_instance = 'dsh')
                 )
                 AND NOT EXISTS (SELECT 1 FROM unresolved_deliveries
                    WHERE conversation = ?1 AND (binding <> ?2 OR NOT ?3))",
                params![
                    id,
                    binding,
                    confirmed,
                    !matches!(reason, Retirement::StoppedDsh),
                    !matches!(reason, Retirement::Failed)
                ],
            )?;
            if confirmed && changed != 1 {
                return Err(Error::Conflict(
                    "Recovery no longer matches the failed native binding",
                ));
            }
            Ok(())
        })
        .await
    }

    pub async fn requires_fresh_binding(&self) -> Result<bool> {
        self.request(|db, id| {
            Ok(db.sql.query_row(
                "SELECT EXISTS(SELECT 1 FROM retired_bindings r JOIN conversations c
                 ON c.id = r.conversation AND c.active_binding = r.binding WHERE c.id = ?)",
                [id],
                |row| row.get(0),
            )?)
        })
        .await
    }

    pub async fn bindings(&self) -> Result<Vec<Binding>> {
        self.request(|db, id| db.bindings(id)).await
    }

    pub async fn activate(
        &self,
        expected: Option<BindingId>,
        target: BindingId,
        marker: RecordId,
    ) -> Result<Option<String>> {
        self.activate_with_route(expected, target, marker, None)
            .await
    }

    pub async fn activate_with_route(
        &self,
        expected: Option<BindingId>,
        target: BindingId,
        marker: RecordId,
        shared_route: Option<String>,
    ) -> Result<Option<String>> {
        self.request(move |db, id| db.activate(id, expected, target, marker, shared_route))
            .await
    }

    pub async fn finish_btw(
        &self,
        position: Watermark,
        state: e_runtime::shared_session::BtwState,
    ) -> Result<()> {
        self.request(move |db, id| {
            let updated = db.sql.execute(
                "UPDATE records SET body = json_set(body, '$.exchange.state', json(?3))
                 WHERE conversation = ?1 AND seq = ?2 AND json_extract(body, '$.kind') = 'btw'
                 AND json_extract(body, '$.exchange.state') = 'pending'",
                params![id, position.0, serde_json::to_string(&state)?],
            )?;
            if updated != 1 {
                return Err(Error::Conflict("Side question is no longer pending"));
            }
            Ok(())
        })
        .await
    }

    pub async fn interrupt_orphaned_btw(&self) -> Result<()> {
        self.request(|db, id| {
            db.sql.execute(
                "UPDATE records SET body = json_set(body, '$.exchange.state', 'interrupted')
                 WHERE conversation = ? AND json_extract(body, '$.kind') = 'btw'
                 AND json_extract(body, '$.exchange.state') = 'pending'",
                [id],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn update_callback_silence(
        &self,
        remove: Option<Watermark>,
        add: Option<(BindingId, TaskId)>,
    ) -> Result<Option<Watermark>> {
        self.request(move |db, id| db.update_callback_silence(id, remove, add))
            .await
    }

    pub async fn append(&self, record: Record) -> Result<Watermark> {
        self.append_with_context(record, None).await
    }

    pub async fn append_with_context(
        &self,
        record: Record,
        context_text: Option<String>,
    ) -> Result<Watermark> {
        check_record(&record)?;
        if let Some(full) = &context_text {
            if !matches!(&record.content, RecordContent::Assistant { .. })
                || full.len() <= MAX_TEXT_BYTES
            {
                return Err(Error::Invalid("invalid private assistant text"));
            }
        }
        if matches!(record.content, RecordContent::BindingChanged { .. }) {
            return Err(Error::Invalid(
                "binding changes must be committed through activate",
            ));
        }
        self.request(move |db, id| db.append(id, record, context_text))
            .await
    }

    pub async fn branch_choices(&self) -> Result<Vec<e_runtime::shared_session::BranchChoice>> {
        self.request(|db, id| db.branch_choices(id)).await
    }

    pub async fn branch_history(
        &self,
        target: ConversationId,
        point: e_runtime::shared_session::BranchPoint,
        route: String,
    ) -> Result<Option<String>> {
        self.request(move |db, source| db.branch_history(source, &target, point, &route))
            .await
    }

    pub async fn covered(&self, binding: BindingId) -> Result<Watermark> {
        self.request(move |db, id| {
            Ok(Watermark(db.sql.query_row(
                "SELECT covered_seq FROM bindings WHERE conversation = ? AND id = ?",
                params![id, binding],
                |row| row.get(0),
            )?))
        })
        .await
    }

    pub async fn native_context_seal(&self, binding: BindingId) -> Result<Option<[u8; 32]>> {
        self.request(move |db, id| {
            Ok(db.sql.query_row(
                "SELECT context_seal FROM bindings WHERE conversation = ? AND id = ?",
                params![id, binding],
                |row| row.get(0),
            )?)
        })
        .await
    }

    pub async fn save_native_context_seal(
        &self,
        binding: BindingId,
        seal: Option<[u8; 32]>,
    ) -> Result<()> {
        self.request(move |db, id| {
            db.sql.execute(
                "UPDATE bindings SET context_seal = ? WHERE conversation = ? AND id = ?",
                params![seal, id, binding],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn cover_current(&self, binding: BindingId) -> Result<()> {
        self.request(move |db, id| {
            let mark = db.watermark(id)?;
            db.sql.execute("UPDATE bindings SET covered_seq = max(covered_seq, ?), context_seal = NULL WHERE conversation = ? AND id = ?", params![mark.0, id, binding])?;
            Ok(())
        }).await
    }

    pub async fn watermark(&self) -> Result<Watermark> {
        self.request(|db, id| db.watermark(id)).await
    }

    pub async fn records(&self, through: Watermark, after: Watermark) -> Result<RecordPage> {
        if after.0 < 0 || after > through {
            return Err(Error::Invalid("invalid record page range"));
        }
        self.request(move |db, id| {
            access::measure_read(|| {
                if through > db.watermark(id)? {
                    return Err(Error::Invalid(
                        "record watermark is ahead of the conversation",
                    ));
                }
                db.records(id, through, after, false)
            })
        })
        .await
    }

    pub async fn recent_records(&self, before: Option<Watermark>) -> Result<LocalRecordPage> {
        // Keep space for delivery and settlement even if a reader disconnects after enqueue.
        let slot = tokio::time::timeout(
            PAGE_ADMISSION_TIMEOUT,
            self.store.pages.clone().acquire_owned(),
        )
        .await
        .map_err(|_| Error::Busy)?
        .map_err(|_| Error::Closed)?;
        self.request(move |db, id| {
            let _slot = slot;
            access::measure_read(|| {
                let through = match before {
                    Some(Watermark(seq)) if seq > 0 => Watermark(seq - 1),
                    Some(_) => return Err(Error::Invalid("invalid transcript page cursor")),
                    None => db.watermark(id)?,
                };
                db.recent_records(id, through)
            })
        })
        .await
    }

    pub async fn pi_session_dir(&self) -> Result<PathBuf> {
        self.pi_branch_dir(self.id.clone()).await
    }

    pub async fn pi_branch_dir(&self, target: ConversationId) -> Result<PathBuf> {
        self.request(move |db, _| {
            let root = db.root.join("native-pi");
            root::ensure_directory(&root)?;
            let dir = root.join(target.as_str());
            root::ensure_directory(&dir)?;
            Ok(dir)
        })
        .await
    }

    pub async fn shared_route(&self) -> Result<Option<String>> {
        self.request(|db, id| {
            Ok(db.sql.query_row(
                "SELECT shared_route FROM conversations WHERE id = ? AND deleted = 0",
                [id],
                |row| row.get(0),
            )?)
        })
        .await
    }

    pub async fn save_shared_route(&self, route: String) -> Result<()> {
        self.request(move |db, id| {
            let changed = db.sql.execute(
                "UPDATE conversations SET shared_route = ? WHERE id = ? AND deleted = 0",
                params![route, id],
            )?;
            if changed != 1 {
                return Err(Error::Missing("conversation not found or pending deletion"));
            }
            Ok(())
        })
        .await
    }

    pub async fn draft(&self) -> Result<Option<String>> {
        self.request(|db, id| {
            Ok(db
                .sql
                .query_row(
                    "SELECT body FROM drafts WHERE conversation = ?",
                    [id],
                    |row| row.get(0),
                )
                .optional()?)
        })
        .await
    }

    pub async fn save_draft(&self, body: String) -> Result<()> {
        if body.len() > MAX_SAVED_COMPOSER_BYTES {
            return Err(Error::Limit("saved composer exceeds its storage limit"));
        }
        self.request(move |db, id| {
            db.sql.execute(
                "INSERT INTO drafts (conversation, body) VALUES (?, ?)
                ON CONFLICT (conversation) DO UPDATE SET body = excluded.body",
                params![id, body],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn prepare_handoff(&self, handoff: Handoff) -> Result<()> {
        if handoff.selected.len().saturating_add(handoff.omitted.len()) > MAX_HANDOFF_ITEMS {
            return Err(Error::Limit("handoff item limit exceeded"));
        }
        let mut seen = HashSet::new();
        if !handoff
            .selected
            .iter()
            .chain(&handoff.omitted)
            .all(|item| seen.insert(item))
            || handoff.instruction_version == Some(0)
        {
            return Err(Error::Invalid(
                "duplicate handoff item or invalid instruction version",
            ));
        }
        self.request(move |db, id| db.prepare_handoff(id, handoff))
            .await
    }

    pub async fn prepare_model_handoff(&self, handoff: Handoff) -> Result<()> {
        debug_assert!(handoff.history_index.is_none() && handoff.omitted.is_empty());
        self.request(move |db, id| db.prepare_handoff(id, handoff))
            .await
    }

    pub async fn handoff(&self, handoff: HandoffId) -> Result<Option<Handoff>> {
        self.request(move |db, id| {
            let body: Option<String> = db
                .sql
                .query_row(
                    "SELECT body FROM handoffs WHERE conversation = ? AND id = ?",
                    params![id, handoff],
                    |row| row.get(0),
                )
                .optional()?;
            body.map(|body| serde_json::from_str(&body).map_err(Error::from))
                .transpose()
        })
        .await
    }

    pub async fn prepare_delivery(&self, delivery: Delivery) -> Result<()> {
        self.request(move |db, id| db.prepare_delivery(id, delivery))
            .await
    }

    /// Exclude one quarantined input from scheduling without resolving its delivery.
    #[cfg(feature = "host")]
    pub async fn skip_steer(
        &self,
        operation: OperationId,
        binding: BindingId,
        run: RunId,
    ) -> Result<()> {
        self.request(move |db, id| {
            let tx = db
                .sql
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if !tx.table_exists(None, "skipped_steers")? {
                tx.execute_batch(include_str!("steering.sql"))?;
            }
            if tx.execute(
                "INSERT INTO skipped_steers (conversation, operation)
                SELECT conversation, operation FROM unresolved_deliveries
                WHERE conversation=? AND operation=? AND binding=? AND run=? AND state=?",
                params![id, operation, binding, run, DeliveryState::Uncertain as i64],
            )? != 1
            {
                return Err(Error::Conflict("Missing uncertain steering delivery"));
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Use Prepared -> Uncertain as a durable send fence *before* the external effect.
    /// Leave Uncertain on ambiguous disconnect. Only authoritative evidence may resolve it.
    pub async fn transition_delivery(
        &self,
        operation: OperationId,
        expected: DeliveryState,
        next: DeliveryState,
    ) -> Result<()> {
        if !expected.permits(next) {
            return Err(Error::Invalid("invalid delivery state transition"));
        }
        self.request(move |db, id| {
            let tx = db.sql.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if tx.execute("UPDATE deliveries SET state = ? WHERE conversation = ? AND operation = ? AND state = ?",
                params![next as i64, id, operation, expected as i64])? != 1 {
                return Err(Error::Conflict("delivery is missing or no longer in the expected state"));
            }
            if expected == DeliveryState::Uncertain && matches!(next, DeliveryState::Rejected | DeliveryState::Settled) {
                tasks::finish_input(&tx,id,&operation,ReturnEvidence::Unknown)?;
            }
            #[cfg(feature = "host")]
            if next == DeliveryState::Rejected {
                bot::results::reject(&tx, id, &operation)?;
            }
            tx.commit()?;
            Ok(())
        }).await
    }

    /// Commit authoritative input acceptance and its finalized user record together.
    pub async fn accept_input(&self, operation: OperationId, record: Record) -> Result<Watermark> {
        self.accept_input_with_model(operation, record, None, false, vec![])
            .await
    }

    /// Also record the exact model for this admission, if known.
    pub async fn accept_input_with_model(
        &self,
        operation: OperationId,
        record: Record,
        model: Option<UsedModel>,
        context_excluded: bool,
        returns: Vec<e_runtime::shared_session::TaskReturn>,
    ) -> Result<Watermark> {
        check_record(&record)?;
        if !matches!(record.content, RecordContent::User { .. }) {
            return Err(Error::Invalid("input admission requires a user record"));
        }
        if let Some(model) = &model {
            model.validate()?;
        }
        self.request(move |db, id| {
            db.accept_input(id, &operation, record, model, context_excluded, returns)
        })
        .await
    }

    pub async fn delivery(&self, operation: OperationId) -> Result<Option<Delivery>> {
        self.request(move |db, id| db.delivery(id, &operation))
            .await
    }

    pub async fn unsettled(&self, after: Option<OperationId>) -> Result<Vec<Delivery>> {
        self.request(move |db, id| db.unsettled(id, after)).await
    }

    pub async fn context_deliveries(
        &self,
        binding: BindingId,
        after: Option<OperationId>,
    ) -> Result<Vec<Delivery>> {
        self.request(move |db, id| db.context_deliveries(id, &binding, after))
            .await
    }

    pub async fn create_paste(&self, artifact: ArtifactId, text: String) -> Result<Artifact> {
        if text.is_empty() || text.len() > artifacts::MAX_PASTE_BYTES {
            return Err(Error::Limit("paste must contain 1 byte to 8 MiB of UTF-8"));
        }
        self.request(move |db, id| {
            let entry =
                artifacts::describe(&db.artifact_dir(id)?, artifact, ArtifactKind::Paste, &text)?;
            db.publish(id, vec![(entry.clone(), text)], None)?;
            Ok(entry)
        })
        .await
    }

    /// Metadata listing for recovery. Integrity is checked when a paste is opened.
    pub async fn pastes(&self) -> Result<Vec<(ArtifactId, i64)>> {
        self.request(|db, id| list_pastes(db, id)).await
    }

    /// Validate ordered paste references before native dispatch. No body bytes are returned.
    pub async fn paste_paths(&self, parts: Vec<ArtifactId>) -> Result<Vec<String>> {
        if parts.len() > MAX_RECORD_ARTIFACTS {
            return Err(Error::Limit("input has too many paste references"));
        }
        self.request(move |db, id| {
            let mut cache = HashMap::new();
            let mut paths = Vec::with_capacity(parts.len());
            for part in parts {
                let token = match cache.entry(part) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let token = verified_paste_path(db, id, entry.key())?;
                        entry.insert(token)
                    }
                };
                paths.push(token.clone());
            }
            Ok(paths)
        })
        .await
    }

    pub async fn verify_artifact(&self, artifact: ArtifactId) -> Result<Artifact> {
        self.request(move |db, id| {
            let artifact = db.artifact(id, &artifact)?;
            artifacts::verify(&artifact)?;
            Ok(artifact)
        })
        .await
    }

    pub async fn verify_index(&self, revision: ArtifactId) -> Result<Artifact> {
        self.request(move |db, id| db.verify_index(id, &revision))
            .await
    }

    pub async fn read_artifact(&self, artifact: ArtifactId) -> Result<String> {
        self.request(move |db, id| artifacts::read(&db.artifact(id, &artifact)?))
            .await
    }

    pub async fn build_index<T: Send + 'static>(
        &self,
        revision: ArtifactId,
        mark: Watermark,
        attachments: Vec<(BindingId, ArtifactId)>,
        build: impl FnOnce(
                &ConversationId,
                &Path,
                Vec<Binding>,
                Watermark,
                IndexAttachments,
            ) -> Result<(Vec<(Artifact, String)>, T)>
            + Send
            + 'static,
    ) -> Result<T> {
        self.request(move |db, id| {
            let dir = db.artifact_dir(id)?;
            let bindings = db.bindings(id)?;
            if mark.0 < 0 || mark > db.watermark(id)? {
                return Err(Error::Invalid("invalid history index watermark"));
            }
            let verified = db.index_attachments(id, mark, &attachments)?;
            let (files, output) = build(id, &dir, bindings, mark, verified)?;
            let retained = attachments
                .into_iter()
                .map(|(_, artifact)| artifact)
                .collect::<HashSet<_>>();
            db.publish(id, files, Some((&revision, &retained)))?;
            Ok(output)
        })
        .await
    }
}

fn check_native(native: &NativeSession) -> Result<()> {
    label(&native.source_id, 512)?;
    if native.resume_ref.is_empty()
        || native.resume_ref.len() > 8192
        || native.resume_ref.contains('\0')
    {
        return Err(Error::Invalid("empty or oversized native resume reference"));
    }
    Ok(())
}

fn check_record(record: &Record) -> Result<()> {
    if let Some(item) = &record.native_item {
        label(item, 512)?;
    }
    if record.attachments.len() > MAX_RECORD_ARTIFACTS {
        return Err(Error::Limit("record has too many artifact references"));
    }
    if !record.attachments.is_empty() && !matches!(record.content, RecordContent::User { .. }) {
        return Err(Error::Invalid(
            "only user records may carry paste artifact references",
        ));
    }
    if record.run.is_none()
        != matches!(
            record.content,
            RecordContent::BindingChanged { .. }
                | RecordContent::Btw { .. }
                | RecordContent::BotDispatch { .. }
                | RecordContent::CallbackBatch { .. }
                | RecordContent::CallbackSilent { .. }
        )
    {
        return Err(Error::Invalid(
            "record is missing its run or improperly associates a binding change with a run",
        ));
    }
    match &record.content {
        RecordContent::User { text }
        | RecordContent::Assistant { text, .. }
        | RecordContent::InterruptedReply { text, .. }
            if text.len() > MAX_TEXT_BYTES =>
        {
            Err(Error::Limit("conversation record exceeds 128 KiB"))
        }
        RecordContent::ToolSummary {
            tool,
            summary,
            facts,
            ..
        } => {
            if !facts.valid() {
                return Err(Error::Invalid("invalid tool metadata"));
            }
            label(tool, 256)?;
            if summary.len() > MAX_SUMMARY_BYTES {
                return Err(Error::Limit("tool summary exceeds 16 KiB"));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}
