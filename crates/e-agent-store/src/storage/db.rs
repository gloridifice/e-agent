use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior::Immediate,
};

use crate::artifacts::{self, Artifact, ArtifactId, ArtifactKind};

#[cfg(feature = "host")]
use super::bot;
use super::{model::*, root, ConflictReason, Error, Result};

const APPLICATION_ID: i64 = 0x45414754;
const SCHEMA_VERSION: i64 = 34;

fn local_tool_facts(value: Option<&str>, summary: &str) -> e_runtime::shared_session::ToolFacts {
    use e_runtime::shared_session::{ToolFacts, ToolStatus};
    if let Some(json) = value {
        return serde_json::from_str::<ToolFacts>(json)
            .ok()
            .filter(ToolFacts::valid)
            .unwrap_or_default();
    }
    let status = match summary
        .rsplit_once(" · ")
        .map_or(summary, |(_, token)| token)
    {
        "Completed" => ToolStatus::Completed,
        "Failed" => ToolStatus::Failed,
        "Cancelled" => ToolStatus::Cancelled,
        "Started" if summary == "Started" => ToolStatus::Started,
        _ => ToolStatus::Unknown,
    };
    ToolFacts {
        status,
        ..Default::default()
    }
}
pub(super) const BLOCKING_TASK: &str = "dismissed_unix_ms IS NULL AND delivery_state <> 'Consumed'";

pub(super) struct Database {
    pub(super) sql: Connection,
    pub(super) root: PathBuf,
}

impl Database {
    #[cfg(test)]
    pub(super) fn open(path: Option<PathBuf>) -> Result<Self> {
        Self::open_writer(path, None)
    }

    pub(super) fn open_writer(
        path: Option<PathBuf>,
        settings: Option<&std::path::Path>,
    ) -> Result<Self> {
        let root = super::resolve_state_root(path)?;
        let mut sql = Connection::open(root.join("history.sqlite3"))?;
        sql.busy_timeout(super::WRITE_LOCK_TIMEOUT)?;
        sql.pragma_update(None, "foreign_keys", true)?;
        sql.pragma_update(None, "trusted_schema", false)?;
        sql.pragma_update(None, "synchronous", "FULL")?;
        if schema_version(&sql)? < SCHEMA_VERSION {
            let tx = sql.transaction_with_behavior(Immediate)?;
            let version = schema_version(&tx)?;
            if version == 0 {
                tx.execute_batch(include_str!("schema.sql"))?;
                tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            }
            if version < 2 {
                tx.execute_batch(include_str!("resume-index.sql"))?;
            }
            if version < 3 {
                tx.execute_batch(
                    "CREATE TABLE drafts (
                    conversation TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
                    body TEXT NOT NULL
                ) STRICT;",
                )?;
            }
            if version < 4 {
                tx.execute_batch(
                    "ALTER TABLE bindings ADD COLUMN covered_seq INTEGER NOT NULL DEFAULT 0;",
                )?;
            }
            if version < 5 {
                tx.execute_batch(include_str!("app-tasks.sql"))?;
            }
            if version < 6 {
                tx.execute_batch(
                    "CREATE TABLE last_used_model (
                    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                    backend TEXT NOT NULL,
                    provider TEXT NOT NULL,
                    model TEXT NOT NULL
                ) STRICT;",
                )?;
            }
            if version < 7 {
                tx.execute_batch(
                    "ALTER TABLE conversations ADD COLUMN project_root TEXT;
                     ALTER TABLE conversations ADD COLUMN git_common_dir TEXT;
                     ALTER TABLE conversations ADD COLUMN previous_workspace TEXT;
                     ALTER TABLE conversations ADD COLUMN worktree_root TEXT;
                     ALTER TABLE app_tasks ADD COLUMN workspace TEXT;",
                )?;
            }
            if version < 8 {
                tx.execute_batch(
                    "ALTER TABLE records ADD COLUMN centered_notice TEXT
                        CHECK (centered_notice IS NULL OR run IS NULL);
                     CREATE INDEX binding_activations ON records(conversation, binding, seq)
                        WHERE run IS NULL;",
                )?;
            }
            if version < 9 {
                tx.execute_batch(
                    "ALTER TABLE conversations ADD COLUMN saved INTEGER NOT NULL DEFAULT 1 CHECK (saved IN (0, 1));
                     CREATE VIEW recoverable_conversations AS SELECT c.* FROM conversations c
                     WHERE c.deleted = 0 AND (c.saved = 1
                         OR EXISTS (SELECT 1 FROM deliveries d WHERE d.conversation = c.id AND d.state BETWEEN 1 AND 3)
                         OR EXISTS (SELECT 1 FROM app_tasks t WHERE t.conversation = c.id));",
                )?;
            }
            if version < 10 {
                tx.execute_batch(
                    "CREATE TABLE detached_model_catalogs (
                        backend TEXT PRIMARY KEY CHECK (backend IN ('pi', 'dsh', 'codex', 'antigravity')),
                        catalog BLOB NOT NULL CHECK (length(catalog) <= 2097152)
                    ) STRICT;",
                )?;
            }
            // Both shared routes and delegated transcripts originally shipped as v11.
            if version < 12 {
                if !has_conversation_column(&tx, "shared_route")? {
                    tx.execute_batch(
                        "ALTER TABLE conversations ADD COLUMN shared_route TEXT
                            CHECK (length(shared_route) <= 8192);",
                    )?;
                }
                if !has_conversation_column(&tx, "delegated_task")? {
                    tx.execute_batch(
                        "ALTER TABLE conversations ADD COLUMN delegated_task TEXT REFERENCES app_tasks(id) ON DELETE CASCADE;
                         CREATE UNIQUE INDEX delegated_conversation_by_task ON conversations(delegated_task)
                             WHERE delegated_task IS NOT NULL;",
                    )?;
                }
            }
            if version < 13 {
                tx.execute_batch(
                    "CREATE TABLE retired_bindings (
                        conversation TEXT NOT NULL,
                        binding TEXT NOT NULL,
                        PRIMARY KEY (conversation, binding),
                        FOREIGN KEY (conversation, binding) REFERENCES bindings(conversation, id) ON DELETE CASCADE
                     ) STRICT;",
                )?;
                tx.execute_batch(include_str!("steering.sql"))?;
            }
            if version < 14 {
                tx.execute_batch("ALTER TABLE records ADD COLUMN tool_preview TEXT;")?;
            }
            if version < 15 {
                tx.execute_batch("ALTER TABLE conversations ADD COLUMN manual_title INTEGER NOT NULL DEFAULT 0 CHECK (manual_title IN (0,1));")?;
            }
            if version < 16 {
                tx.execute_batch(
                    "CREATE TABLE temporary_sessions (
                    conversation TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
                    workspace TEXT NOT NULL UNIQUE, identity TEXT NOT NULL
                ) STRICT;",
                )?;
            }
            if version < 17 {
                tx.execute_batch("ALTER TABLE records ADD COLUMN tool_facts TEXT;")?;
            }
            // Pre-release provider builds also used v18, without the model-view columns.
            if version < 18
                || (version == 18
                    && !tx.query_row(
                        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('records') WHERE name = 'context_text')",
                        [],
                        |row| row.get::<_, bool>(0),
                    )?)
            {
                tx.execute_batch(
                    "ALTER TABLE records ADD COLUMN context_text TEXT;
                    ALTER TABLE records ADD COLUMN context_excluded INTEGER NOT NULL DEFAULT 0 CHECK (context_excluded IN (0, 1));
                    ALTER TABLE bindings ADD COLUMN context_seal BLOB;",
                )?;
            }
            if version < 20 {
                tx.execute_batch(
                    "ALTER TABLE detached_model_catalogs RENAME TO detached_model_catalogs_v18;
                     CREATE TABLE detached_model_catalogs (
                         backend TEXT PRIMARY KEY CHECK (backend IN ('pi', 'dsh', 'codex', 'antigravity', 'claude', 'cursor')),
                         catalog BLOB NOT NULL CHECK (length(catalog) <= 2097152)
                     ) STRICT;
                     INSERT INTO detached_model_catalogs SELECT backend, catalog FROM detached_model_catalogs_v18;
                     DROP TABLE detached_model_catalogs_v18;",
                )?;
                tx.execute_batch(
                    "CREATE TABLE IF NOT EXISTS conversation_turn_ends (
                        conversation TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                        through_seq INTEGER NOT NULL CHECK (through_seq > 0),
                        PRIMARY KEY (conversation, through_seq)
                    ) STRICT;
                    CREATE TABLE IF NOT EXISTS conversation_checkpoints (
                        conversation TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
                        covered INTEGER NOT NULL CHECK (covered > 0),
                        observed INTEGER NOT NULL CHECK (observed > covered),
                        summary TEXT NOT NULL CHECK (length(CAST(summary AS BLOB)) BETWEEN 1 AND 16384),
                        FOREIGN KEY (conversation, covered) REFERENCES conversation_turn_ends(conversation, through_seq)
                    ) STRICT;",
                )?;
            }
            if version < 21 {
                tx.execute_batch(
                    "CREATE TABLE IF NOT EXISTS native_compaction_receipts (
                        conversation TEXT NOT NULL,
                        binding TEXT NOT NULL,
                        identity BLOB NOT NULL CHECK (length(identity) = 32),
                        reused_through INTEGER,
                        PRIMARY KEY (conversation, binding, identity),
                        FOREIGN KEY (conversation, binding) REFERENCES bindings(conversation, id) ON DELETE CASCADE
                    ) STRICT;",
                )?;
            }
            if version < 22 {
                tx.execute_batch(
                    "CREATE TABLE IF NOT EXISTS conversation_omissions (
                        conversation TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
                        through_seq INTEGER NOT NULL,
                        FOREIGN KEY (conversation, through_seq) REFERENCES conversation_turn_ends(conversation, through_seq)
                    ) STRICT;",
                )?;
            }
            if version < 23 {
                tx.execute_batch("CREATE INDEX IF NOT EXISTS pending_btw ON records(conversation)
                    WHERE json_extract(body, '$.kind') = 'btw' AND json_extract(body, '$.exchange.state') = 'pending';")?;
            }
            if version < 24 {
                tx.execute_batch(include_str!("usage-stats.sql"))?;
            }
            if !has_bot_catalog(&tx, version)? {
                tx.execute_batch(include_str!("bot.sql"))?;
            }
            if version < 27 {
                // v26 delivery replaced the outcome. Free-form summaries are not evidence of it.
                tx.execute_batch(
                    "ALTER TABLE bot_tasks ADD COLUMN delivered INTEGER NOT NULL DEFAULT 0
                        CHECK (delivered IN (0, 1) AND (delivered=0 OR state <> 'running'));
                     UPDATE bot_tasks SET delivered=1, state='uncertain' WHERE state='delivered';",
                )?;
            }
            if version < 28 {
                tx.execute_batch(
                    "ALTER TABLE bot_tasks ADD COLUMN user_cancelled INTEGER NOT NULL DEFAULT 0
                       CHECK (user_cancelled IN (0, 1) AND (user_cancelled=0 OR state='stopped'));
                     ALTER TABLE bot_tasks ADD COLUMN legacy INTEGER NOT NULL DEFAULT 0;
                     UPDATE bot_tasks SET legacy=1;
                     CREATE INDEX bot_legacy ON bot_tasks(owner, target) WHERE legacy=1;",
                )?;
            }
            if version < 29 {
                tx.execute_batch(
                    "ALTER TABLE bot_tasks ADD COLUMN work TEXT;
                     ALTER TABLE bot_tasks ADD COLUMN role TEXT;
                     CREATE INDEX bot_work ON bot_tasks(owner, work, seq DESC) WHERE work IS NOT NULL;",
                )?;
            }
            if version < 31 {
                tx.execute_batch(
                    "CREATE TABLE IF NOT EXISTS bot_prompt_overrides (
                        scope TEXT PRIMARY KEY,
                        overrides TEXT NOT NULL
                    ) STRICT;",
                )?;
            }
            if version < 32 {
                tx.execute_batch(include_str!("app-returns.sql"))?;
            }
            if version < 33 {
                let absent = |file: PathBuf| matches!(fs::symlink_metadata(file), Err(e) if e.kind() == io::ErrorKind::NotFound);
                let fresh = version == 0
                    && absent(root.join("desktop-v1.json"))
                    && settings.is_some_and(|dir| {
                        [
                            "config.toml",
                            "desktop-v1.json",
                            "key_mapping.toml",
                            "desktop-theme.toml",
                            "compaction-model.json",
                            "themes",
                        ]
                        .iter()
                        .all(|name| absent(dir.join(name)))
                    });
                super::project_memory_upgrade::migrate(&tx, &root, fresh)?;
                tx.execute_batch(
                    "ALTER TABLE app_returns ADD COLUMN batch TEXT;
                     ALTER TABLE app_returns ADD COLUMN position INTEGER
                         CHECK ((batch IS NULL AND position IS NULL) OR
                                (batch IS NOT NULL AND position IS NOT NULL AND position >= 0));
                     CREATE UNIQUE INDEX app_returns_batch ON app_returns(batch, position) WHERE batch IS NOT NULL;",
                )?;
            }
            if version < 34 {
                tx.execute_batch(
                    "ALTER TABLE detached_model_catalogs RENAME TO detached_model_catalogs_v33;
                     CREATE TABLE detached_model_catalogs (
                         backend TEXT PRIMARY KEY CHECK (backend IN ('pi', 'dsh', 'codex', 'antigravity', 'claude', 'cursor', 'omp')),
                         catalog BLOB NOT NULL CHECK (length(catalog) <= 2097152)
                     ) STRICT;
                     INSERT INTO detached_model_catalogs SELECT backend, catalog FROM detached_model_catalogs_v33;
                     DROP TABLE detached_model_catalogs_v33;",
                )?;
            }
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
            root::sync_parent(&root.join("history.sqlite3"))?;
        }
        // Journal mode persists across opens. Change it only after validation and migration.
        let mode: String =
            sql.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(Error::Invalid("history database requires SQLite WAL mode"));
        }
        #[cfg(feature = "host")]
        {
            let extensions = sql.transaction()?;
            extensions.execute_batch(include_str!("bot/results.sql"))?;
            extensions.execute_batch(include_str!("bot/routes.sql"))?;
            extensions.commit()?;
        }
        Ok(Self { sql, root })
    }

    pub(super) fn open_read_only(path: Option<PathBuf>) -> Result<(Self, i64)> {
        Self::open_existing(path)?.ok_or(Error::Missing("history store not found"))
    }

    pub(super) fn open_existing(path: Option<PathBuf>) -> Result<Option<(Self, i64)>> {
        Self::open_existing_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
    }

    pub(super) fn recover_rollback(path: Option<PathBuf>) -> Result<()> {
        // Reading the schema lets SQLite recover a hot journal under its own locks.
        Self::open_existing_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        Ok(())
    }

    fn open_existing_with_flags(
        path: Option<PathBuf>,
        flags: OpenFlags,
    ) -> Result<Option<(Self, i64)>> {
        let root = match super::environment::state_root(path, false) {
            Ok(root) => root,
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !root::check_if_exists(&root.join("history.sqlite3"), false)? {
            return Ok(None);
        }
        let sql = Connection::open_with_flags(root.join("history.sqlite3"), flags)?;
        sql.busy_timeout(Duration::from_millis(750))?;
        sql.pragma_update(None, "trusted_schema", false)?;
        let version = schema_version(&sql)?;
        Ok((version != 0).then_some((Self { sql, root }, version)))
    }

    pub(super) fn open_inspection(
        path: Option<PathBuf>,
        id: &ConversationId,
    ) -> Result<(Self, i64)> {
        let (db, version) = Self::open_read_only(path)?;
        db.require_inspectable(id, version)?;
        Ok((db, version))
    }

    pub(super) fn require_inspectable(&self, id: &ConversationId, version: i64) -> Result<()> {
        if version >= 9 {
            self.require_recoverable(id)?;
        } else {
            self.sql
                .query_row(
                    "SELECT 1 FROM conversations WHERE id = ? AND deleted = 0",
                    [id],
                    |_| Ok(()),
                )
                .optional()?
                .ok_or(Error::Missing("conversation not found or pending deletion"))?;
        }
        Ok(())
    }

    pub(super) fn acquire(&self, id: &ConversationId) -> Result<fs::File> {
        let dir = self.root.join("locks");
        root::check(&dir, true)?;
        let path = dir.join(id.as_str());
        root::check_if_exists(&path, false)?;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.try_lock().map_err(|e| match e {
            fs::TryLockError::WouldBlock => Error::Locked,
            fs::TryLockError::Error(e) => Error::Io(e),
        })?;
        Ok(file)
    }

    pub(super) fn active(&self, id: &ConversationId) -> Result<ConversationInfo> {
        self.inspect_active(id, SCHEMA_VERSION)?
            .ok_or(Error::Missing("conversation not found or pending deletion"))
    }

    pub(super) fn inspect_active(
        &self,
        id: &ConversationId,
        version: i64,
    ) -> Result<Option<ConversationInfo>> {
        let fields = workspace_columns(version);
        Ok(self
            .sql
            .query_row(
                &format!(
                    "SELECT id, workspace, title, active_binding, {fields}
              FROM conversations WHERE id = ? AND deleted = 0"
                ),
                [id],
                conversation,
            )
            .optional()?)
    }

    pub(super) fn is_recoverable(&self, id: &ConversationId) -> Result<bool> {
        Ok(self.sql.query_row(
            "SELECT EXISTS (SELECT 1 FROM recoverable_conversations WHERE id = ?)",
            [id],
            |row| row.get(0),
        )?)
    }

    pub(super) fn require_recoverable(&self, id: &ConversationId) -> Result<()> {
        if !self.is_recoverable(id)? {
            return Err(Error::Missing("conversation not found or pending deletion"));
        }
        Ok(())
    }

    pub(super) fn is_delegated(&self, id: &ConversationId) -> Result<bool> {
        Ok(self.sql.query_row(
            "SELECT EXISTS (SELECT 1 FROM conversations WHERE id = ? AND delegated_task IS NOT NULL)",
            [id],
            |row| row.get(0),
        )?)
    }

    pub(super) fn inspect_delegated(&self, id: &ConversationId, version: i64) -> Result<bool> {
        Ok(has_delegated_column(&self.sql, version)? && self.is_delegated(id)?)
    }

    pub(super) fn workspace_is_referenced(&self, workspace: &str) -> Result<bool> {
        Ok(self.sql.query_row(
            "SELECT EXISTS (SELECT 1 FROM recoverable_conversations WHERE workspace = ? OR previous_workspace = ?)",
            [workspace, workspace],
            |row| row.get(0),
        )?)
    }

    pub(super) fn private_draft_clients(root_path: &Path) -> Result<Vec<PathBuf>> {
        let drafts = root_path.join("private-drafts");
        let mut clients = Vec::new();
        if root::check_if_exists(&drafts, true)? {
            for entry in fs::read_dir(drafts)? {
                let client = entry?.path();
                root::check(&client, true)?;
                clients.push(client);
            }
        }
        Ok(clients)
    }

    pub(super) fn mark_saved(&self, id: &ConversationId) -> Result<()> {
        mark_saved(&self.sql, id)
    }

    pub(super) fn conversations(
        &self,
        version: i64,
        after: Option<ConversationId>,
    ) -> Result<Vec<ConversationInfo>> {
        let fields = workspace_columns(version);
        let layout = ResumeLayout::new(&self.sql, version)?;
        let mut query = self.sql.prepare(&format!(
            "SELECT id, workspace, title, active_binding, {fields}
            FROM {} c WHERE {} AND id > ? ORDER BY id LIMIT ?",
            layout.table, layout.predicate,
        ))?;
        let rows = query.query_map(
            params![
                after.as_ref().map_or("", ConversationId::as_str),
                PAGE_SIZE as i64
            ],
            conversation,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn last_used_model(&self) -> Result<Option<UsedModel>> {
        let row = self
            .sql
            .query_row(
                "SELECT backend, provider, model FROM last_used_model WHERE singleton = 1",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        row.map(|(backend, provider, model)| {
            let backend = e_runtime::BackendId::from_name(&backend)
                .ok_or(Error::Invalid("invalid persisted model backend"))?;
            let model = UsedModel {
                backend,
                provider,
                model,
            };
            model.validate()?;
            Ok(model)
        })
        .transpose()
    }

    pub(super) fn recent(&self, version: i64) -> Result<Vec<ResumeSummary>> {
        let ResumeLayout {
            table,
            predicate,
            activity,
            temporary,
            ..
        } = ResumeLayout::new(&self.sql, version)?;
        let mut query = self.sql.prepare(&format!(
            "SELECT c.id, c.title, c.workspace, b.agent_instance, nullif({activity}, 0), {temporary}
             FROM {table} c LEFT JOIN bindings b ON b.conversation = c.id AND b.id = c.active_binding
             WHERE {predicate} ORDER BY {activity} DESC, c.id DESC LIMIT ?",
        ))?;
        let rows = query.query_map([PAGE_SIZE as i64], |row| {
            Ok(ResumeSummary {
                id: row.get(0)?,
                title: row.get(1)?,
                workspace: row.get(2)?,
                last_bound_agent: row.get(3)?,
                activity_unix_ms: row.get(4)?,
                temporary: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn host_picker_roots(
        &self,
        version: i64,
        conversation: Option<&ConversationId>,
    ) -> Result<Vec<PathBuf>> {
        let ResumeLayout {
            table,
            predicate,
            temporary,
            ..
        } = ResumeLayout::new(&self.sql, version)?;
        let filter = if conversation.is_some() {
            "AND c.id = ?"
        } else {
            ""
        };
        let mut query = self.sql.prepare(&format!(
            "SELECT DISTINCT c.workspace FROM {table} c
             WHERE {predicate} AND NOT ({temporary}) {filter}"
        ))?;
        let rows = query.query_map(rusqlite::params_from_iter(conversation), |row| {
            Ok(PathBuf::from(row.get::<_, String>(0)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn picker_page(
        &self,
        version: i64,
        workspace: Option<&str>,
        common_dir: Option<&str>,
        before: Option<(i64, ConversationId)>,
    ) -> Result<Vec<ResumeSummary>> {
        self.filtered_picker_page(version, workspace, common_dir, before, None)
    }

    pub(super) fn filtered_picker_page(
        &self,
        version: i64,
        workspace: Option<&str>,
        common_dir: Option<&str>,
        before: Option<(i64, ConversationId)>,
        exact: Option<&str>,
    ) -> Result<Vec<ResumeSummary>> {
        self.scoped_picker_page(version, workspace, common_dir, before, exact, false)
    }

    pub(super) fn observation_page(
        &self,
        version: i64,
        workspace: Option<&str>,
        before: Option<(i64, ConversationId)>,
    ) -> Result<Vec<ResumeSummary>> {
        self.scoped_picker_page(version, None, None, before, workspace, true)
    }

    fn scoped_picker_page(
        &self,
        version: i64,
        workspace: Option<&str>,
        common_dir: Option<&str>,
        before: Option<(i64, ConversationId)>,
        exact: Option<&str>,
        include_temporary: bool,
    ) -> Result<Vec<ResumeSummary>> {
        let ResumeLayout {
            table,
            predicate,
            activity,
            temporary,
            common,
        } = ResumeLayout::new(&self.sql, version)?;
        let mut query = self.sql.prepare(&format!(
            "SELECT c.id, c.title, c.workspace, nullif({activity}, 0), b.agent_instance, {temporary}
             FROM {table} c LEFT JOIN bindings b ON b.conversation = c.id AND b.id = c.active_binding
             WHERE {predicate}
               AND (?2 IS NULL OR {common} = ?1 OR ({common} IS NULL AND c.workspace = ?2))
               AND (?3 IS NULL OR ({activity}, c.id) < (?3, ?4))
               AND (?6 IS NULL OR (c.workspace = ?6 AND (?7 OR NOT ({temporary}))))
             ORDER BY {activity} DESC, c.id DESC LIMIT ?5",
        ))?;
        let (activity, id) = before.unzip();
        let recent = query.query_map(
            params![
                common_dir,
                workspace,
                activity,
                id,
                PAGE_SIZE as i64,
                exact,
                include_temporary
            ],
            |row| {
                Ok(ResumeSummary {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    workspace: row.get(2)?,
                    activity_unix_ms: row.get(3)?,
                    last_bound_agent: row.get(4)?,
                    temporary: row.get(5)?,
                })
            },
        )?;
        recent
            .map(|row| {
                let mut row = row?;
                row.title = display_title(&self.sql, row.id.as_str(), &row.title)?;
                Ok(row)
            })
            .collect()
    }

    pub(super) fn bindings(&self, id: &ConversationId) -> Result<Vec<Binding>> {
        let mut query = self.sql.prepare(
            "SELECT b.id, b.agent_instance, b.compatibility,
                    CASE WHEN r.binding IS NULL THEN b.resume_ref END, b.source_id
            FROM bindings b LEFT JOIN retired_bindings r ON r.conversation = b.conversation AND r.binding = b.id
            WHERE b.conversation = ? ORDER BY b.rowid DESC LIMIT ?",
        )?;
        let rows = query.query_map(params![id, MAX_BINDINGS as i64 + 1], |row| {
            Ok(Binding {
                id: row.get(0)?,
                agent_instance: row.get(1)?,
                compatibility: row.get(2)?,
                native: row
                    .get::<_, Option<String>>(3)?
                    .map(|resume_ref| {
                        Ok::<_, rusqlite::Error>(NativeSession {
                            resume_ref,
                            source_id: row.get(4)?,
                        })
                    })
                    .transpose()?,
            })
        })?;
        let bindings: Vec<_> = rows.collect::<rusqlite::Result<_>>()?;
        if bindings.len() > MAX_BINDINGS {
            return Err(Error::Limit("conversation binding limit reached"));
        }
        Ok(bindings)
    }

    pub(super) fn branch_choices(
        &self,
        id: &ConversationId,
    ) -> Result<Vec<e_runtime::shared_session::BranchChoice>> {
        let mut query = self.sql.prepare(
            "SELECT seq, substr(json_extract(body, '$.text'), 1, 160) FROM records
             WHERE conversation = ? AND context_excluded = 0 AND json_extract(body, '$.kind') = 'user'
             ORDER BY seq DESC LIMIT 128",
        )?;
        let rows = query.query_map([id], |row| {
            let sequence = Watermark(row.get(0)?).sequence();
            let text: String = row.get(1)?;
            let label = text.split_whitespace().collect::<Vec<_>>().join(" ");
            Ok(e_runtime::shared_session::BranchChoice { sequence, label })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn branch_history(
        &mut self,
        source: &ConversationId,
        target: &ConversationId,
        point: e_runtime::shared_session::BranchPoint,
        route: &str,
    ) -> Result<Option<String>> {
        use e_runtime::shared_session::BranchPoint;
        let tx = self.sql.transaction_with_behavior(Immediate)?;
        if super::temporary::is_temporary(&tx, source)? {
            return Err(Error::Conflict(
                "cannot share a temporary workspace with a branch",
            ));
        }
        let (before, editor) = match point {
            BranchPoint::SettledHead => {
                let before: Option<i64> = tx.query_row(
                    "SELECT min(r.seq) FROM records r JOIN unresolved_deliveries d
                     ON d.conversation = r.conversation AND d.binding = r.binding AND d.run = r.run
                     WHERE r.conversation = ?",
                    [source],
                    |row| row.get(0),
                )?;
                (before, None)
            }
            BranchPoint::BeforeLatestUser | BranchPoint::BeforeUser { .. } => {
                let sequence = match point {
                    BranchPoint::BeforeUser { sequence } => Some(
                        Watermark::from_sequence(sequence)
                            .ok_or(Error::Invalid("invalid branch record sequence"))?
                            .0,
                    ),
                    _ => None,
                };
                let (before, editor) = tx
                    .query_row(
                        "SELECT seq, json_extract(body, '$.text') FROM records
                     WHERE conversation = ?1 AND (?2 IS NULL OR seq = ?2)
                     AND context_excluded = 0 AND json_extract(body, '$.kind') = 'user' ORDER BY seq DESC LIMIT 1",
                        params![source, sequence],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?
                    .ok_or(Error::Missing("no matching saved user message to fork"))?;
                (Some(before), Some(editor))
            }
        };
        let inserted = tx.execute(
            "INSERT INTO conversations (id, workspace, title, project_root, git_common_dir, worktree_root, saved, shared_route)
             SELECT ?2, workspace, title, project_root, git_common_dir, worktree_root, 1, ?3
             FROM conversations WHERE id = ?1 AND deleted = 0",
            params![source, target, route],
        )?;
        if inserted != 1 {
            return Err(Error::Missing("branch source is no longer available"));
        }
        let through = before.map_or(i64::MAX, |seq| seq - 1);
        // Bindings and runs are transcript grouping only; the target has no live or native ownership.
        tx.execute(
            "INSERT INTO bindings (conversation, id, agent_instance, compatibility)
             SELECT ?2, b.id, b.agent_instance, 'branch-history' FROM bindings b
             WHERE b.conversation = ?1 AND EXISTS (SELECT 1 FROM records r
                 WHERE r.conversation = b.conversation AND r.binding = b.id AND r.seq <= ?3)",
            params![source, target, through],
        )?;
        tx.execute(
            "INSERT INTO runs (conversation, binding, id)
             SELECT DISTINCT ?2, binding, run FROM records
             WHERE conversation = ?1 AND seq <= ?3 AND run IS NOT NULL",
            params![source, target, through],
        )?;
        tx.execute(
            "INSERT INTO records (conversation, id, binding, run, body, centered_notice, tool_facts, context_text, context_excluded)
             SELECT ?2, id, binding, run, body, centered_notice, tool_facts, context_text, context_excluded FROM records
             WHERE conversation = ?1 AND seq <= ?3 AND json_extract(body, '$.kind') NOT IN ('btw', 'interrupted_reply') ORDER BY seq",
            params![source, target, through],
        )?;
        tx.commit()?;
        Ok(editor)
    }

    pub(super) fn append(
        &mut self,
        id: &ConversationId,
        record: Record,
        context_text: Option<String>,
    ) -> Result<Watermark> {
        let dir = self.artifact_dir(id)?;
        let tx = self.sql.transaction_with_behavior(Immediate)?;
        let mark = append_record(&tx, &dir, id, record)?;
        if let Some(text) = context_text {
            tx.execute(
                "UPDATE records SET context_text = ? WHERE seq = ?",
                params![text, mark.0],
            )?;
        }
        tx.commit()?;
        Ok(mark)
    }

    pub(super) fn accept_input(
        &mut self,
        id: &ConversationId,
        operation: &OperationId,
        record: Record,
        model: Option<UsedModel>,
        context_excluded: bool,
        returns: Vec<e_runtime::shared_session::TaskReturn>,
    ) -> Result<Watermark> {
        let dir = self.artifact_dir(id)?;
        let tx = self.sql.transaction_with_behavior(Immediate)?;
        let updated = tx.execute(
            "UPDATE deliveries SET state = ? WHERE conversation = ? AND operation = ?
            AND state = ? AND binding = ? AND run = ?",
            params![
                DeliveryState::Accepted as i64,
                id,
                operation,
                DeliveryState::Uncertain as i64,
                record.binding,
                record.run
            ],
        )?;
        if updated != 1 {
            return Err(Error::Conflict(
                "input admission does not match the uncertain delivery",
            ));
        }
        let binding = record.binding.clone();
        let mark = append_record(&tx, &dir, id, record)?;
        let claimed = tx.prepare("SELECT task FROM app_returns WHERE conversation=? AND attempt=? AND mode='Input' AND destination=? ORDER BY ready")?
            .query_map(params![id, operation, binding], |r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        if claimed.iter().ne(returns.iter().map(|r| &r.task))
            || (context_excluded && !claimed.is_empty())
        {
            return Err(Error::Conflict(
                "Callback admission does not match input claim",
            ));
        }
        for group in returns.chunk_by(|a, b| a.batch == b.batch) {
            append_record(
                &tx,
                &dir,
                id,
                Record {
                    id: RecordId::random()?,
                    binding: binding.clone(),
                    run: None,
                    native_item: None,
                    content: RecordContent::CallbackBatch {
                        rows: group.to_vec(),
                    },
                    attachments: Vec::new(),
                },
            )?;
        }
        if context_excluded {
            #[cfg(feature = "host")]
            bot::results::admit(&tx, id, operation)?;
            tx.execute(
                "UPDATE records SET context_excluded = 1 WHERE seq = ?",
                [mark.0],
            )?;
        }
        if let Some(model) = model {
            tx.execute(
                "INSERT INTO last_used_model (singleton, backend, provider, model) VALUES (1, ?, ?, ?)
                ON CONFLICT (singleton) DO UPDATE SET backend = excluded.backend,
                    provider = excluded.provider, model = excluded.model",
                params![model.backend.name(), model.provider, model.model],
            )?;
        }
        tx.commit()?;
        Ok(mark)
    }

    pub(super) fn activate(
        &mut self,
        id: &ConversationId,
        expected: Option<BindingId>,
        target: BindingId,
        marker: RecordId,
        shared_route: Option<String>,
    ) -> Result<Option<String>> {
        let dir = self.artifact_dir(id)?;
        let tx = self.sql.transaction_with_behavior(Immediate)?;
        let notice =
            activation_notice(&tx, id, expected.as_ref(), &target, shared_route.as_deref())?;
        if tx.execute(
            "UPDATE conversations SET active_binding = ?1, shared_route = coalesce(?2, shared_route)
            WHERE id = ?3 AND deleted = 0 AND active_binding IS ?4",
            params![target, shared_route, id, expected],
        )? != 1
        {
            return Err(Error::Conflict(
                "active binding changed or already selected",
            ));
        }
        if expected.is_some() {
            tx.execute(super::tasks::RETIRE_ENDPOINT, [id])?;
        }
        let mark = append_record(
            &tx,
            &dir,
            id,
            Record {
                id: marker,
                binding: target,
                run: None,
                native_item: None,
                content: RecordContent::BindingChanged { previous: expected },
                attachments: Vec::new(),
            },
        )?;
        if let Some(text) = &notice {
            tx.execute(
                "UPDATE records SET centered_notice = ? WHERE seq = ?",
                params![text, mark.0],
            )?;
        }
        tx.commit()?;
        Ok(notice)
    }

    pub(super) fn update_callback_silence(
        &mut self,
        id: &ConversationId,
        remove: Option<Watermark>,
        add: Option<(BindingId, TaskId)>,
    ) -> Result<Option<Watermark>> {
        let dir = self.artifact_dir(id)?;
        let tx = self.sql.transaction_with_behavior(Immediate)?;
        if let Some(remove) = remove {
            tx.execute(
                "UPDATE records SET context_excluded = 1 WHERE conversation = ? AND seq = ?
                 AND json_extract(body, '$.kind') = 'callback_silent'",
                params![id, remove.0],
            )?;
        }
        let mark = if let Some((binding, batch)) = add {
            Some(append_record(
                &tx,
                &dir,
                id,
                Record {
                    id: RecordId::random()?,
                    binding,
                    run: None,
                    native_item: None,
                    content: RecordContent::CallbackSilent { batch },
                    attachments: Vec::new(),
                },
            )?)
        } else {
            None
        };
        tx.commit()?;
        Ok(mark)
    }

    pub(super) fn watermark(&self, id: &ConversationId) -> Result<Watermark> {
        Ok(Watermark(self.sql.query_row(
            "SELECT coalesce(max(seq), 0) FROM records WHERE conversation = ?",
            [id],
            |r| r.get(0),
        )?))
    }

    pub(super) fn records(
        &self,
        id: &ConversationId,
        through: Watermark,
        after: Watermark,
        reverse: bool,
    ) -> Result<RecordPage> {
        let display_only = reverse && self.sql.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('records') WHERE name = 'context_excluded')",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        let mut query = self.sql.prepare(if display_only {
            "SELECT seq, id, binding, run, native_item, body FROM records
             WHERE conversation = ? AND seq > ? AND seq <= ? AND context_excluded = 0
             ORDER BY seq DESC LIMIT ?"
        } else if reverse {
            "SELECT seq, id, binding, run, native_item, body FROM records
             WHERE conversation = ? AND seq > ? AND seq <= ? ORDER BY seq DESC LIMIT ?"
        } else {
            "SELECT seq, id, binding, run, native_item, body FROM records
             WHERE conversation = ? AND seq > ? AND seq <= ?
             AND json_extract(body, '$.kind') NOT IN ('btw', 'callback_batch', 'callback_silent', 'interrupted_reply', 'bot_dispatch') ORDER BY seq LIMIT ?"
        })?;
        let mut rows = query.query(params![id, after.0, through.0, PAGE_SIZE as i64 + 1])?;
        let mut records = Vec::new();
        let mut next_after = None;
        let mut attachments = self.sql.prepare(
            "SELECT artifact FROM record_artifacts
            WHERE conversation = ? AND item = ? ORDER BY position LIMIT ?",
        )?;
        while let Some(row) = rows.next()? {
            if records.len() == PAGE_SIZE {
                next_after = records.last().map(|(mark, _)| *mark);
                break;
            }
            let item: RecordId = row.get(1)?;
            let refs = attachments
                .query_map(params![id, item, MAX_RECORD_ARTIFACTS as i64 + 1], |row| {
                    row.get(0)
                })?
                .collect::<rusqlite::Result<_>>()?;
            let record = Record {
                id: item,
                binding: row.get(2)?,
                run: row.get(3)?,
                native_item: row.get(4)?,
                content: serde_json::from_str(
                    row.get_ref(5)?.as_str().map_err(rusqlite::Error::from)?,
                )?,
                attachments: refs,
            };
            super::check_record(&record)?;
            records.push((Watermark(row.get(0)?), record));
        }
        if reverse {
            records.reverse();
        }
        Ok(RecordPage {
            records,
            next_after,
        })
    }

    pub(super) fn recent_records(
        &self,
        id: &ConversationId,
        through: Watermark,
    ) -> Result<LocalRecordPage> {
        let page = self.records(id, through, Watermark::default(), true)?;
        let version = schema_version(&self.sql)?;
        let mut notice = self.sql.prepare(if version >= 8 {
            "SELECT centered_notice FROM records WHERE seq = ?"
        } else {
            "SELECT NULL FROM records WHERE seq = ?"
        })?;
        let mut entries = Vec::with_capacity(page.records.len());
        let mut metadata = self.sql.prepare(match version {
            0..=13 => "SELECT NULL, NULL FROM records WHERE seq = ?",
            14..=16 => "SELECT tool_preview, NULL FROM records WHERE seq = ?",
            _ => "SELECT tool_preview, tool_facts FROM records WHERE seq = ?",
        })?;
        for (sequence, mut record) in page.records {
            if let RecordContent::ToolSummary {
                preview,
                facts,
                summary,
                ..
            } = &mut record.content
            {
                metadata.query_row([sequence.0], |row| {
                    *preview = row
                        .get::<_, Option<String>>(0)?
                        .and_then(|v| serde_json::from_str(&v).ok());
                    *facts = match row.get_ref(1)? {
                        rusqlite::types::ValueRef::Null => local_tool_facts(None, summary),
                        value => value
                            .as_str()
                            .ok()
                            .map(|s| local_tool_facts(Some(s), summary))
                            .unwrap_or_default(),
                    };
                    Ok(())
                })?;
            }
            let entry = if matches!(record.content, RecordContent::BindingChanged { .. }) {
                let text = notice.query_row([sequence.0], |row| row.get(0))?;
                let Some(text) = text else { continue };
                LocalRecord::CenteredNotice(text)
            } else {
                LocalRecord::Captured(record)
            };
            entries.push((sequence, entry));
        }
        Ok(LocalRecordPage {
            entries,
            next_after: page.next_after,
        })
    }

    pub(super) fn prepare_handoff(&mut self, id: &ConversationId, handoff: Handoff) -> Result<()> {
        let dir = self.artifact_dir(id)?;
        if handoff.watermark.0 < 0 || handoff.watermark > self.watermark(id)? {
            return Err(Error::Invalid("invalid handoff watermark"));
        }
        let tx = self.sql.transaction_with_behavior(Immediate)?;
        for item in handoff.selected.iter().chain(&handoff.omitted) {
            if !tx.query_row("SELECT EXISTS (SELECT 1 FROM records WHERE conversation = ? AND id = ? AND seq <= ?)",
                params![id, item, handoff.watermark.0], |row| row.get::<_, bool>(0))? {
                return Err(Error::Missing("handoff item is outside the source watermark"));
            }
        }
        if let Some(index) = &handoff.history_index {
            verify_index(&tx, &dir, id, index, Some(handoff.watermark))?;
        }
        tx.execute("INSERT INTO handoffs (conversation, id, target, history_index, body) VALUES (?, ?, ?, ?, ?)",
            params![id, handoff.id, handoff.target, handoff.history_index, serde_json::to_string(&handoff)?])?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn prepare_delivery(
        &mut self,
        id: &ConversationId,
        delivery: Delivery,
    ) -> Result<()> {
        let tx = self.sql.transaction_with_behavior(Immediate)?;
        Self::insert_delivery(&tx, id, delivery)?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn insert_delivery(
        tx: &Transaction<'_>,
        id: &ConversationId,
        delivery: Delivery,
    ) -> Result<()> {
        if delivery.state != DeliveryState::Prepared {
            return Err(Error::Invalid(
                "a new delivery must be prepared, not accepted",
            ));
        }
        let (run, handoff) = match delivery.kind {
            DeliveryKind::Input { run } => {
                tx.execute(
                    "INSERT OR IGNORE INTO runs (conversation, binding, id) VALUES (?, ?, ?)",
                    params![id, delivery.binding, run],
                )?;
                (Some(run), None)
            }
            DeliveryKind::Context { handoff } => (None, Some(handoff)),
        };
        tx.execute("INSERT INTO deliveries (conversation, operation, binding, run, handoff, state) VALUES (?, ?, ?, ?, ?, ?)",
            params![id, delivery.operation, delivery.binding, run, handoff, DeliveryState::Prepared as i64])?;
        Ok(())
    }

    pub(super) fn delivery(
        &self,
        id: &ConversationId,
        op: &OperationId,
    ) -> Result<Option<Delivery>> {
        let mut query = self.sql.prepare("SELECT operation, binding, run, handoff, state FROM deliveries WHERE conversation = ? AND operation = ?")?;
        Ok(query.query_row(params![id, op], delivery).optional()?)
    }

    pub(super) fn unsettled(
        &self,
        id: &ConversationId,
        after: Option<OperationId>,
    ) -> Result<Vec<Delivery>> {
        let mut query = self.sql.prepare(if schema_version(&self.sql)? >= 13 {
            "SELECT operation, binding, run, handoff, state FROM unresolved_deliveries
             WHERE conversation = ? AND operation > ? ORDER BY operation LIMIT ?"
        } else {
            "SELECT operation, binding, run, handoff, state FROM deliveries
             WHERE conversation = ? AND operation > ? AND state < 4 ORDER BY operation LIMIT ?"
        })?;
        let rows = query.query_map(
            params![
                id,
                after.as_ref().map_or("", OperationId::as_str),
                PAGE_SIZE as i64
            ],
            delivery,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn context_deliveries(
        &self,
        id: &ConversationId,
        binding: &BindingId,
        after: Option<OperationId>,
    ) -> Result<Vec<Delivery>> {
        let mut query = self.sql.prepare("SELECT operation, binding, run, handoff, state FROM deliveries
            WHERE conversation = ? AND binding = ? AND handoff IS NOT NULL AND operation > ? ORDER BY operation LIMIT ?")?;
        let rows = query.query_map(
            params![
                id,
                binding,
                after.as_ref().map_or("", OperationId::as_str),
                PAGE_SIZE as i64
            ],
            delivery,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn artifact_dir(&self, id: &ConversationId) -> Result<PathBuf> {
        let parent = self.root.join("artifacts");
        root::check(&parent, true)?;
        Ok(parent.join(id.as_str()))
    }

    pub(super) fn artifact(&self, id: &ConversationId, artifact: &ArtifactId) -> Result<Artifact> {
        load_artifact(&self.sql, &self.artifact_dir(id)?, id, artifact)?
            .ok_or(Error::Missing("artifact not found"))
    }

    pub(super) fn verify_index(&self, id: &ConversationId, index: &ArtifactId) -> Result<Artifact> {
        verify_index(&self.sql, &self.artifact_dir(id)?, id, index, None)
    }

    pub(super) fn reconcile(&self, id: &ConversationId) -> Result<()> {
        let mut query = self
            .sql
            .prepare("SELECT id, kind FROM artifacts WHERE conversation = ? LIMIT ?")?;
        let files = query
            .query_map(params![id, artifacts::MAX_FILES as i64 + 1], |row| {
                Ok((row.get::<_, ArtifactId>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        if files.len() > artifacts::MAX_FILES {
            return Err(Error::Limit("conversation artifact count exceeded"));
        }
        artifacts::reconcile(&self.artifact_dir(id)?, |file, ext| {
            files
                .get(file)
                .is_some_and(|&kind| (kind == ArtifactKind::HistoryIndex as i64) == (ext == "json"))
        })
    }

    pub(super) fn delete_group(
        &mut self,
        workspace: &str,
        temporary: Option<&ConversationId>,
    ) -> Result<()> {
        self.delete_selection(workspace, None, temporary)
    }

    pub(super) fn delete_session(&mut self, workspace: &str, id: &ConversationId) -> Result<()> {
        self.delete_selection(workspace, Some(id), None)
    }

    fn delete_selection(
        &mut self,
        workspace: &str,
        session: Option<&ConversationId>,
        temporary: Option<&ConversationId>,
    ) -> Result<()> {
        // Freeze membership through admission. Include tombstones so interrupted cleanup retries.
        let tx = Transaction::new_unchecked(&self.sql, Immediate)?;
        let ids = tx
            .prepare(
                "WITH RECURSIVE owned(id, workspace) AS (
                    SELECT id, workspace FROM conversations
                    WHERE workspace = ?1 AND delegated_task IS NULL AND (?2 IS NULL OR id = ?2)
                    UNION ALL
                    SELECT c.id, c.workspace FROM owned p
                    JOIN app_tasks t ON t.conversation = p.id
                    JOIN conversations c ON c.delegated_task = t.id
                 ) SELECT id, workspace FROM owned ORDER BY id",
            )?
            .query_map(params![workspace, session], |r| {
                Ok((r.get::<_, ConversationId>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if session.is_some() && ids.is_empty() {
            return Err(Error::Missing("conversation not found in this workspace"));
        }
        if ids.iter().any(|(_, cwd)| cwd != workspace) {
            return Err(Error::Maintenance(
                ConflictReason::CrossWorkspaceDelegation,
                "cannot remove a delegated conversation in another workspace",
            ));
        }
        if let Some(id) = temporary {
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM conversations WHERE workspace=? AND delegated_task IS NULL AND id<>?)",
                params![workspace,id], |r| r.get::<_,bool>(0),
            )? {
                return Err(Error::Maintenance(ConflictReason::WorkspaceOwnership, "another conversation uses this workspace"));
            }
        } else if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM temporary_sessions WHERE workspace=?)",
            [workspace],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(Error::Maintenance(
                ConflictReason::WorkspaceOwnership,
                "delete temporary conversations individually",
            ));
        }
        let mut checkpoints = Vec::new();
        let mut leases = Vec::with_capacity(ids.len());
        let clients = Self::private_draft_clients(&self.root)?;
        let mut blocked = tx.prepare(&format!(
            "SELECT EXISTS (SELECT 1 FROM app_tasks WHERE conversation = ?1 AND {BLOCKING_TASK})
             OR EXISTS (SELECT 1 FROM unresolved_deliveries WHERE conversation = ?1)
             OR (?2 AND EXISTS (SELECT 1 FROM drafts WHERE conversation = ?1 AND body <> ''))"
        ))?;
        for (id, _) in &ids {
            check_bot_deletion(&tx, id)?;
            if blocked.query_row(params![id, temporary.is_none()], |r| r.get::<_, bool>(0))? {
                return Err(Error::Maintenance(
                    ConflictReason::OutstandingWork,
                    if temporary.is_some() {
                        "resolve pending tasks or deliveries first"
                    } else {
                        "resolve pending tasks, deliveries or drafts first"
                    },
                ));
            }
            leases.push(self.acquire(id)?);
            for client in &clients {
                let checkpoint = client.join(format!("{}.json", id.as_str()));
                if root::check_if_exists(&checkpoint, false)? {
                    if temporary.is_none() {
                        return Err(Error::Maintenance(
                            ConflictReason::PrivateCheckpoint,
                            "a client has a protected composer checkpoint",
                        ));
                    }
                    checkpoints.push(checkpoint);
                }
            }
            for name in ["artifacts", "snapshots", "command-logs", "remote-resources"] {
                let parent = self.root.join(name);
                let dir = parent.join(id.as_str());
                if root::check_if_exists(&parent, true)? && root::check_if_exists(&dir, true)? {
                    for entry in fs::read_dir(dir)? {
                        root::check(&entry?.path(), false)?;
                    }
                }
            }
        }
        drop(blocked);
        if let Some(id) = temporary {
            super::temporary::remove_workspace(&tx, id, workspace, &ids)?;
            for path in checkpoints {
                fs::remove_file(path)?;
            }
            for (key, _) in &ids {
                self.remove_files(key)?;
            }
            tx.execute("DELETE FROM conversations WHERE id=?", [id])?;
            tx.commit()?;
            return Ok(());
        }
        for (id, _) in &ids {
            tx.execute("UPDATE conversations SET deleted = 1 WHERE id = ?", [id])?;
        }
        tx.commit()?;
        for (id, _) in &ids {
            self.remove_files(id)?;
        }
        let tx = self.sql.transaction_with_behavior(Immediate)?;
        for (id, _) in &ids {
            tx.execute(
                "DELETE FROM conversations WHERE id = ? AND deleted = 1",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(super) fn delete(&mut self, id: &ConversationId) -> Result<()> {
        let tx = self.sql.transaction_with_behavior(Immediate)?;
        if super::temporary::is_temporary(&tx, id)? {
            return Err(Error::Conflict(
                "delete temporary conversation with workspace",
            ));
        }
        check_bot_deletion(&tx, id)?;
        // Commit the tombstone first: after an interruption, never resume with only some files.
        if tx.execute("UPDATE conversations SET deleted = 1 WHERE id = ?", [id])? != 1 {
            return Err(Error::Missing("conversation not found"));
        }
        tx.commit()?;
        self.remove_files(id)?;
        self.sql.execute(
            "DELETE FROM conversations WHERE id = ? AND deleted = 1",
            [id],
        )?;
        Ok(())
    }

    fn remove_files(&self, id: &ConversationId) -> Result<()> {
        for name in ["command-logs", "remote-resources", "native-cursor"] {
            let parent = self.root.join(name);
            let dir = parent.join(id.as_str());
            if root::check_if_exists(&parent, true)? && root::check_if_exists(&dir, true)? {
                for entry in fs::read_dir(&dir)? {
                    let path = entry?.path();
                    root::check(&path, false)?;
                    fs::remove_file(path)?;
                }
                fs::remove_dir(&dir)?;
                root::sync_parent(&dir)?;
            }
        }
        e_runtime::tool_snapshot::remove_conversation(&self.root, id.as_str())?;
        let dir = self.artifact_dir(id)?;
        artifacts::reconcile(&dir, |_, _| false)?;
        match fs::remove_dir(&dir) {
            Ok(()) => root::sync_parent(&dir)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    pub(super) fn index_attachments(
        &self,
        id: &ConversationId,
        mark: Watermark,
        items: &[(BindingId, ArtifactId)],
    ) -> Result<super::IndexAttachments> {
        let mut files = HashMap::new();
        for (binding, file) in items {
            let scoped: bool = self.sql.query_row(
                "SELECT EXISTS (SELECT 1 FROM record_artifacts a JOIN records r
                ON a.conversation = r.conversation AND a.item = r.id
                WHERE a.conversation = ? AND a.artifact = ? AND r.binding = ? AND r.seq <= ?)",
                params![id, file, binding, mark.0],
                |r| r.get(0),
            )?;
            if !scoped {
                return Err(Error::Missing(
                    "history attachment is not referenced by this binding at this watermark",
                ));
            }
            let artifact = self.artifact(id, file)?;
            if artifact.kind != ArtifactKind::Paste {
                return Err(Error::Invalid(
                    "history attachment must be a paste artifact",
                ));
            }
            artifacts::verify(&artifact)?;
            files.insert((binding.clone(), file.clone()), artifact);
        }
        Ok(files)
    }

    pub(super) fn publish(
        &mut self,
        id: &ConversationId,
        entries: Vec<(Artifact, String)>,
        index: Option<IndexLinks<'_>>,
    ) -> Result<()> {
        let dir = self.artifact_dir(id)?;
        let result = publish(&mut self.sql, &dir, id, entries, index);
        if result.is_err() {
            self.reconcile(id)?;
        }
        result
    }
}

type IndexLinks<'a> = (&'a ArtifactId, &'a HashSet<ArtifactId>);

fn check_bot_deletion(sql: &Connection, id: &ConversationId) -> Result<()> {
    let (bot, running): (bool, bool) = sql.query_row(
        "SELECT EXISTS(SELECT 1 FROM workspace_bots WHERE conversation=?1),
                EXISTS(SELECT 1 FROM bot_tasks WHERE target=?1 AND state='running')",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if bot {
        return Err(Error::Maintenance(
            ConflictReason::WorkspaceOwnership,
            "cannot delete a workspace Bot",
        ));
    }
    if running {
        return Err(Error::Maintenance(
            ConflictReason::OutstandingWork,
            "resolve running Bot work first",
        ));
    }
    Ok(())
}

fn activation_notice(
    tx: &Transaction<'_>,
    id: &ConversationId,
    previous: Option<&BindingId>,
    target: &BindingId,
    target_route: Option<&str>,
) -> Result<Option<String>> {
    use e_runtime::{shared_session::Route, BackendId};

    let Some(previous) = previous.filter(|previous| *previous != target) else {
        return Ok(None);
    };
    let backend = |binding| -> Result<Option<BackendId>> {
        let name: String = tx.query_row(
            "SELECT agent_instance FROM bindings WHERE conversation = ? AND id = ?",
            params![id, binding],
            |row| row.get(0),
        )?;
        Ok(BackendId::from_name(&name))
    };
    let Some(target) = backend(target)? else {
        return Ok(None);
    };
    let Some(previous) = backend(previous)?.filter(|previous| *previous != target) else {
        return Ok(None);
    };
    let previous_route: Option<String> = tx.query_row(
        "SELECT shared_route FROM conversations WHERE id = ?",
        [id],
        |row| row.get(0),
    )?;
    let label = |backend: BackendId, route: Option<&str>| {
        route
            .and_then(|route| serde_json::from_str::<Route>(route).ok())
            .filter(|route| route.backend == backend)
            .and_then(|route| route.model)
            .filter(|model| {
                !model.model.trim().is_empty()
                    && model.model.len() <= 256
                    && !model.model.chars().any(char::is_control)
            })
            .map_or_else(
                || backend.name().to_owned(),
                |model| format!("{} ({})", backend.name(), model.model),
            )
    };
    Ok(Some(format!(
        "{} -> {}",
        label(previous, previous_route.as_deref()),
        label(target, target_route)
    )))
}

pub(super) fn has_conversation_column(sql: &Connection, column: &str) -> Result<bool> {
    Ok(sql.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('conversations') WHERE name = ?)",
        [column],
        |row| row.get(0),
    )?)
}

pub(super) fn has_delegated_column(sql: &Connection, version: i64) -> Result<bool> {
    Ok(version >= 12 || (version == 11 && has_conversation_column(sql, "delegated_task")?))
}

pub(super) fn has_bot_catalog(sql: &Connection, version: i64) -> Result<bool> {
    // Reply timestamps and the first Bot catalog independently shipped as v26.
    Ok(version > 26
        || (version == 26
            && sql.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='workspace_bots')",
                [],
                |row| row.get::<_, bool>(0),
            )?))
}

fn workspace_columns(version: i64) -> &'static str {
    if version >= 7 {
        "project_root, git_common_dir, previous_workspace, worktree_root"
    } else {
        "NULL, NULL, NULL, NULL"
    }
}

struct ResumeLayout {
    table: &'static str,
    predicate: &'static str,
    activity: &'static str,
    temporary: &'static str,
    common: &'static str,
}

impl ResumeLayout {
    fn new(sql: &Connection, version: i64) -> Result<Self> {
        Ok(Self {
            table: if version >= 9 {
                "recoverable_conversations"
            } else {
                "conversations"
            },
            // Coordinators have their own local catalog. Filter before paging, including
            // the host's exact-ID membership check and cross-session discovery.
            predicate: if has_bot_catalog(sql, version)? {
                "c.delegated_task IS NULL AND NOT EXISTS (SELECT 1 FROM workspace_bots WHERE conversation=c.id)"
            } else if has_delegated_column(sql, version)? {
                "c.delegated_task IS NULL"
            } else {
                "c.deleted = 0"
            },
            activity: if version >= 2 {
                "c.activity_ms"
            } else {
                "CAST(0 AS INTEGER)"
            },
            temporary: if version >= 16 {
                "EXISTS(SELECT 1 FROM temporary_sessions WHERE conversation=c.id)"
            } else {
                "0"
            },
            common: if version >= 7 {
                "c.git_common_dir"
            } else {
                "NULL"
            },
        })
    }
}

pub(super) fn display_title(sql: &Connection, id: &str, saved: &str) -> Result<String> {
    let saved = saved.trim();
    if !saved.is_empty() && saved != DEFAULT_CONVERSATION_TITLE {
        return Ok(saved.to_owned());
    }
    let mut first_user = sql.prepare_cached(
        "SELECT body FROM (
            SELECT seq, body FROM records WHERE conversation = ? ORDER BY seq LIMIT 128
         ) WHERE CASE WHEN json_valid(body) THEN json_extract(body, '$.kind') END = 'user'
         ORDER BY seq LIMIT 1",
    )?;
    let body: Option<String> = first_user
        .query_row([id], |record| record.get(0))
        .optional()?;
    let Some(RecordContent::User { text }) = body.and_then(|body| serde_json::from_str(&body).ok())
    else {
        return Ok(String::new());
    };
    Ok(text
        .split(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
        .map(|line| line.trim_matches(|ch: char| ch.is_whitespace() || ch.is_control()))
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned())
}

fn schema_version(sql: &Connection) -> Result<i64> {
    let app: i64 = sql.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let version: i64 = sql.pragma_query_value(None, "user_version", |row| row.get(0))?;
    match (app, version) {
        (APPLICATION_ID, 1..=SCHEMA_VERSION) => Ok(version),
        (APPLICATION_ID, other) => Err(Error::SchemaVersion(other)),
        (0, 0)
            if sql.query_row(
                "SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema)",
                [],
                |row| row.get::<_, bool>(0),
            )? =>
        {
            Ok(0)
        }
        _ => Err(Error::ForeignDatabase),
    }
}

fn conversation(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConversationInfo> {
    let checkout = row
        .get::<_, Option<String>>(4)?
        .zip(row.get::<_, Option<String>>(5)?)
        .zip(row.get::<_, Option<String>>(7)?)
        .map(|((main, common_dir), root)| GitCheckout {
            project: GitProject {
                main: main.into(),
                common_dir: common_dir.into(),
            },
            root: root.into(),
        });
    Ok(ConversationInfo {
        id: row.get(0)?,
        workspace: PathBuf::from(row.get::<_, String>(1)?),
        title: row.get(2)?,
        active_binding: row.get(3)?,
        checkout,
        previous_workspace: row.get::<_, Option<String>>(6)?.map(PathBuf::from),
    })
}

fn delivery(row: &rusqlite::Row<'_>) -> rusqlite::Result<Delivery> {
    let (run, handoff) = (
        row.get::<_, Option<RunId>>(2)?,
        row.get::<_, Option<HandoffId>>(3)?,
    );
    let kind = match (run, handoff) {
        (Some(run), None) => DeliveryKind::Input { run },
        (None, Some(handoff)) => DeliveryKind::Context { handoff },
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    let state = DeliveryState::decode(row.get(4)?).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Integer, Box::new(e))
    })?;
    Ok(Delivery {
        operation: row.get(0)?,
        binding: row.get(1)?,
        kind,
        state,
    })
}

fn mark_saved(sql: &Connection, id: &ConversationId) -> Result<()> {
    sql.execute(
        "UPDATE conversations SET saved = 1 WHERE id = ? AND saved = 0",
        [id],
    )?;
    Ok(())
}

fn append_record(
    tx: &Transaction<'_>,
    dir: &Path,
    id: &ConversationId,
    record: Record,
) -> Result<Watermark> {
    if let Some(run) = &record.run {
        // Native-origin input can be observed without an application delivery record.
        tx.execute(
            "INSERT OR IGNORE INTO runs (conversation, binding, id) VALUES (?, ?, ?)",
            params![id, record.binding, run],
        )?;
    }
    let (preview, facts) = match &record.content {
        RecordContent::ToolSummary { preview, facts, .. } => (
            preview.as_ref().map(serde_json::to_string).transpose()?,
            Some(serde_json::to_string(facts)?),
        ),
        _ => (None, None),
    };
    let mark = tx.query_row(
        "INSERT INTO records (conversation, id, binding, run, native_item, body, tool_preview, tool_facts)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING seq",
        params![
            id,
            record.id,
            record.binding,
            record.run,
            record.native_item,
            serde_json::to_string(&record.content)?,
            preview,
            facts
        ],
        |r| r.get(0),
    )?;
    for (position, file) in record.attachments.iter().enumerate() {
        let artifact =
            load_artifact(tx, dir, id, file)?.ok_or(Error::Missing("paste artifact not found"))?;
        if artifact.kind != ArtifactKind::Paste {
            return Err(Error::Invalid("record attachment must be a paste artifact"));
        }
        artifacts::verify(&artifact)?;
        tx.execute("INSERT INTO record_artifacts (conversation, item, position, artifact) VALUES (?, ?, ?, ?)",
            params![id, record.id, position as i64, file])?;
    }
    if matches!(
        record.content,
        RecordContent::User { .. }
            | RecordContent::Btw { .. }
            | RecordContent::Assistant { .. }
            | RecordContent::ToolSummary { .. }
    ) {
        mark_saved(tx, id)?;
    }
    Ok(Watermark(mark))
}

fn load_artifact(
    sql: &Connection,
    dir: &Path,
    id: &ConversationId,
    artifact: &ArtifactId,
) -> Result<Option<Artifact>> {
    sql.query_row(
        "SELECT kind, bytes, sha256 FROM artifacts WHERE conversation = ? AND id = ?",
        params![id, artifact],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, [u8; 32]>(2)?,
            ))
        },
    )
    .optional()?
    .map(|(kind, bytes, hash)| {
        Artifact::new(
            dir,
            artifact.clone(),
            ArtifactKind::decode(kind)?,
            artifact_len(bytes)?,
            hash,
        )
    })
    .transpose()
}

fn artifact_len(bytes: i64) -> Result<usize> {
    usize::try_from(bytes).map_err(|_| Error::Invalid("invalid persisted artifact size"))
}

fn verify_index(
    sql: &Connection,
    dir: &Path,
    id: &ConversationId,
    index: &ArtifactId,
    expected: Option<Watermark>,
) -> Result<Artifact> {
    #[derive(serde::Deserialize)]
    struct Header {
        version: u32,
        revision: ArtifactId,
        conversation: ConversationId,
        application_watermark: Watermark,
    }
    let index =
        load_artifact(sql, dir, id, index)?.ok_or(Error::Missing("history index not found"))?;
    if index.kind != ArtifactKind::HistoryIndex {
        return Err(Error::Invalid("expected a history index"));
    }
    let header: Header = serde_json::from_str(&artifacts::read(&index)?)?;
    if header.version != 1 || header.revision != index.id || header.conversation != *id {
        return Err(Error::Invalid(
            "inconsistent persisted history index provenance",
        ));
    }
    if expected.is_some_and(|mark| mark != header.application_watermark) {
        return Err(Error::Conflict(
            "history index and handoff watermarks differ",
        ));
    }
    let mut query = sql.prepare("SELECT p.id, p.kind, p.bytes, p.sha256 FROM history_files h JOIN artifacts p
        ON p.conversation = h.conversation AND p.id = h.file WHERE h.conversation = ? AND h.revision = ? LIMIT ?")?;
    let limit = super::MAX_INDEX_PARTS + super::MAX_INDEX_ATTACHMENTS;
    let mut rows = query.query(params![id, index.id, limit as i64 + 1])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        count += 1;
        let kind = ArtifactKind::decode(row.get(1)?)?;
        if count > limit || kind == ArtifactKind::HistoryIndex {
            return Err(Error::Invalid(
                "inconsistent persisted history file references",
            ));
        }
        artifacts::verify(&Artifact::new(
            dir,
            row.get(0)?,
            kind,
            artifact_len(row.get(2)?)?,
            row.get(3)?,
        )?)?;
    }
    Ok(index)
}

fn publish(
    sql: &mut Connection,
    dir: &Path,
    id: &ConversationId,
    entries: Vec<(Artifact, String)>,
    index: Option<IndexLinks<'_>>,
) -> Result<()> {
    let tx = sql.transaction_with_behavior(Immediate)?;
    let mut new = Vec::new();
    for (file, text) in entries {
        if let Some(existing) = load_artifact(&tx, dir, id, &file.id)? {
            if (existing.kind, existing.bytes, existing.sha256)
                != (file.kind, file.bytes, file.sha256)
            {
                return Err(Error::Conflict(
                    "artifact identity already contains different data",
                ));
            }
            if index.is_some() {
                return Err(Error::Conflict("history revision or part already exists"));
            }
            artifacts::verify(&existing)?;
        } else {
            new.push((file, text));
        }
    }
    let (count, bytes): (i64, i64) = tx.query_row(
        "SELECT count(*), coalesce(sum(bytes), 0) FROM artifacts WHERE conversation = ?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let total_count: i64 = tx.query_row("SELECT count(*) FROM artifacts", [], |r| r.get(0))?;
    let total: i64 = tx.query_row("SELECT coalesce(sum(bytes), 0) FROM artifacts", [], |r| {
        r.get(0)
    })?;
    let added: i64 = new.iter().map(|(file, _)| file.bytes as i64).sum();
    if count + new.len() as i64 > artifacts::MAX_FILES as i64
        || total_count + new.len() as i64 > artifacts::MAX_TOTAL_FILES as i64
        || bytes + added > artifacts::MAX_CONVERSATION_BYTES
        || total + added > artifacts::MAX_TOTAL_BYTES
    {
        return Err(Error::Limit(
            "artifact quota reached; delete an unneeded conversation to free space",
        ));
    }
    // Entries are ordered by the caller: immutable parts first, then the index.
    for (file, text) in &new {
        artifacts::publish(file, text)?;
        tx.execute(
            "INSERT INTO artifacts (conversation, id, kind, bytes, sha256) VALUES (?, ?, ?, ?, ?)",
            params![
                id,
                file.id,
                file.kind as i64,
                file.bytes as i64,
                file.sha256
            ],
        )?;
    }
    if let Some((index, attachments)) = index {
        for file in attachments {
            tx.execute(
                "INSERT INTO history_files (conversation, revision, file) VALUES (?, ?, ?)",
                params![id, index, file],
            )?;
        }
        for (file, _) in &new {
            if file.kind == ArtifactKind::HistoryPart {
                tx.execute(
                    "INSERT INTO history_files (conversation, revision, file) VALUES (?, ?, ?)",
                    params![id, index, file.id],
                )?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}
