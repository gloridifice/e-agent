use std::path::PathBuf;

use rusqlite::{
    params,
    types::{FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef},
    OptionalExtension, Row, ToSql, TransactionBehavior,
};
use serde::Serialize;

use super::{
    access::blocking,
    db::{has_delegated_column, BLOCKING_TASK},
    label, workspace_path, BindingId, Conversation, ConversationId, Error, Inspection,
    LocalRecordPage, Record, RecordContent, RecordId, Result, RunId, Store, TaskId,
    MAX_SUMMARY_BYTES, PAGE_SIZE,
};

pub const ACTIVE_TASK_LIMIT: i64 = 16;
pub const DELEGATION_BATCH_LIMIT: usize = 8;
pub const COMMAND_LIMIT: i64 = 4;
pub const WATCH_TARGET: &str = "session_watch";
pub const WATCH_LIMIT: i64 = 16;
const COUNT_ACTIVE: &str = "SELECT count(*) FROM app_tasks WHERE target_agent NOT IN ('command', 'session_watch') AND child_state IN ('Queued', 'Running', 'Cancelling')";
const COUNT_COMMANDS: &str = "SELECT count(*) FROM app_tasks WHERE target_agent = 'command' AND child_state IN ('Queued', 'Running', 'Cancelling')";
const MAX_ERROR_BYTES: usize = 2048;
const COLUMNS: &str =
    "id, conversation, parent_binding, parent_epoch, parent_run, target_agent, depth,
    child_state, delivery_state, prompt_summary, result_summary, error_reason, created_unix_ms,
    updated_unix_ms, dismissed_unix_ms";
const CHILD: &str = "(SELECT id FROM conversations WHERE delegated_task = app_tasks.id)";

macro_rules! state {
    ($name:ident { $($variant:ident),+ }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
        pub enum $name { $($variant),+ }
        impl $name {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => stringify!($variant)),+ }
            }
        }
        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                match value.as_str()? {
                    $(stringify!($variant) => Ok(Self::$variant),)+
                    _ => Err(FromSqlError::Other(Box::new(Error::Invalid("invalid persisted task state")))),
                }
            }
        }
        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> { Ok(self.as_str().into()) }
        }
    };
}

mod returns;
pub use returns::*;

state!(TaskChildState {
    Queued,
    Running,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
    Uncertain
});
state!(TaskDeliveryState {
    Pending,
    Delivered,
    Consumed,
    Unreconciled
});

#[derive(Debug, Serialize)]
pub struct AppTask {
    pub id: TaskId,
    pub conversation: ConversationId,
    pub parent_binding: BindingId,
    pub parent_epoch: i64,
    pub parent_run: Option<RunId>,
    pub target_agent: String,
    pub depth: i64,
    pub child_state: TaskChildState,
    pub delivery_state: TaskDeliveryState,
    pub prompt_summary: String,
    pub result_summary: Option<String>,
    pub error_reason: Option<String>,
    pub created_unix_ms: i64,
    pub updated_unix_ms: i64,
    pub dismissed_unix_ms: Option<i64>,
    pub workspace: Option<String>,
    pub child_conversation: Option<ConversationId>,
}

pub struct TaskAdmission {
    pub callback: CallbackPolicy,
    pub id: TaskId,
    pub parent_binding: BindingId,
    pub parent_epoch: i64,
    pub parent_run: Option<RunId>,
    pub target_agent: String,
    pub prompt_summary: String,
    pub workspace: PathBuf,
}

type Slot = (TaskAdmission, Option<(ConversationId, BindingId)>);

pub struct TaskTranscript {
    parent: Conversation,
    id: ConversationId,
    binding: BindingId,
    run: RunId,
}

impl TaskTranscript {
    pub fn id(&self) -> &ConversationId {
        &self.id
    }

    pub async fn append(&self, content: RecordContent) -> Result<()> {
        let child = self.id.clone();
        let record = Record {
            id: RecordId::random()?,
            binding: self.binding.clone(),
            run: Some(self.run.clone()),
            native_item: None,
            content,
            attachments: Vec::new(),
        };
        super::check_record(&record)?;
        self.parent
            .request(move |db, _| db.append(&child, record, None))
            .await?;
        Ok(())
    }
}

pub struct TaskDetails {
    pub task: AppTask,
    pub history: Result<Option<LocalRecordPage>>,
}

impl Store {
    pub async fn read_task_list(root: PathBuf, id: ConversationId) -> Result<Vec<AppTask>> {
        Inspection::new(Some(root)).task_list(id).await
    }

    pub async fn read_task_details(
        root: PathBuf,
        id: ConversationId,
        task: TaskId,
    ) -> Result<Option<TaskDetails>> {
        Inspection::new(Some(root)).task_details(id, task).await
    }

    pub async fn inspect_tasks(
        root: Option<PathBuf>,
        id: ConversationId,
        after: Option<TaskId>,
    ) -> Result<Vec<AppTask>> {
        Inspection::new(root).tasks(id, after).await
    }
}

impl Inspection {
    pub async fn task_list(&self, id: ConversationId) -> Result<Vec<AppTask>> {
        let root = self.root.clone();
        blocking(move || {
            let (db, version) = super::Database::open_read_only(root)?;
            match task_columns(&db, version)? {
                Some(columns) => db.task_list(&id, &columns),
                None => Ok(Vec::new()),
            }
        })
        .await
    }

    pub async fn task_details(
        &self,
        id: ConversationId,
        task: TaskId,
    ) -> Result<Option<TaskDetails>> {
        let root = self.root.clone();
        blocking(move || {
            let (db, version) = super::Database::open_read_only(root)?;
            let Some(columns) = task_columns(&db, version)? else {
                return Ok(None);
            };
            Ok(db.task(&id, &task, &columns)?.map(|task| TaskDetails {
                history: db.task_history(task.child_conversation.as_ref()),
                task,
            }))
        })
        .await
    }

    /// One ID-ordered page, without leasing, migrating or reconciling the store.
    pub async fn tasks(&self, id: ConversationId, after: Option<TaskId>) -> Result<Vec<AppTask>> {
        let root = self.root.clone();
        blocking(move || {
            let (db, version) = super::Database::open_inspection(root, &id)?;
            let Some(columns) = task_columns(&db, version)? else {
                return Ok(Vec::new());
            };
            let mut query = db.sql.prepare(&format!(
                "SELECT {columns} FROM app_tasks WHERE conversation = ? AND id > ? ORDER BY id LIMIT ?"
            ))?;
            let rows = query.query_map(params![id, after.as_ref().map_or("", TaskId::as_str), PAGE_SIZE as i64], task_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        }).await
    }
}

impl Conversation {
    /// Call once for an interactive reopen, under the exclusive lease and before startup.
    pub async fn recover_tasks(&self) -> Result<usize> {
        self.request(|db, id| {
            let tx = db.sql.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = tx.execute(
                "UPDATE app_tasks
                 SET child_state = CASE WHEN child_state IN ('Queued', 'Running', 'Cancelling')
                        THEN 'Uncertain' ELSE child_state END,
                     error_reason = CASE WHEN child_state IN ('Queued', 'Running', 'Cancelling')
                        THEN CASE WHEN target_agent = 'session_watch' THEN 'Session watch expired' ELSE 'Application reopened before confirming child settlement' END ELSE error_reason END,
                     dismissed_unix_ms = CASE WHEN target_agent = 'session_watch' OR EXISTS(SELECT 1 FROM app_returns WHERE task=app_tasks.id AND suppressed=1) THEN CAST(unixepoch('subsec') * 1000 AS INTEGER) ELSE dismissed_unix_ms END,
                     delivery_state = 'Unreconciled', updated_unix_ms = CAST(unixepoch('subsec') * 1000 AS INTEGER)
                 WHERE conversation = ? AND delivery_state IN ('Pending', 'Delivered')
                 AND NOT (delivery_state='Pending' AND child_state IN ('Completed','Failed','Cancelled') AND EXISTS
                     (SELECT 1 FROM app_returns WHERE task=app_tasks.id AND portable=1 AND suppressed=0 AND attempt IS NULL
                        AND (batch IS NOT NULL OR ready IS NOT NULL)))", [id])?;
            let unready = tx.prepare("SELECT DISTINCT r.batch FROM app_returns r JOIN app_tasks t ON r.task=t.id
                WHERE r.conversation=? AND r.batch IS NOT NULL AND r.suppressed=0 AND r.ready IS NULL
                AND t.delivery_state='Pending' ORDER BY r.batch")?
                .query_map([id], |row|row.get::<_, TaskId>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for batch in unready {
                returns::settle_batch(&tx, &batch)?;
            }
            tx.commit()?;
            Ok(changed)
        }).await
    }

    /// One page for interactive inspection; switch blockers come first.
    pub async fn tasks(&self) -> Result<Vec<AppTask>> {
        self.request(|db, id| db.task_list(id, &format!("{COLUMNS}, workspace, {CHILD}")))
            .await
    }

    pub async fn task(&self, task: TaskId) -> Result<Option<AppTask>> {
        self.request(move |db, id| db.task(id, &task, &format!("{COLUMNS}, workspace, {CHILD}")))
            .await
    }

    pub async fn task_history(&self, task: TaskId) -> Result<Option<LocalRecordPage>> {
        self.request(move |db, id| {
            let child = db
                .sql
                .query_row(
                    "SELECT c.id FROM conversations c JOIN app_tasks t ON c.delegated_task = t.id
                 WHERE t.conversation = ? AND t.id = ?",
                    params![id, task],
                    |row| row.get::<_, ConversationId>(0),
                )
                .optional()?;
            db.task_history(child.as_ref())
        })
        .await
    }

    pub async fn has_unsettled_tasks(&self) -> Result<bool> {
        self.request(|db, id| {
            Ok(db.sql.query_row(
                &format!(
                    "SELECT EXISTS (SELECT 1 FROM app_tasks WHERE conversation = ? AND {BLOCKING_TASK})"
                ),
                [id],
                |row| row.get(0),
            )?)
        })
        .await
    }

    pub async fn active_task_count(&self) -> Result<i64> {
        self.request(|db, _| Ok(db.sql.query_row(COUNT_ACTIVE, [], |row| row.get(0))?))
            .await
    }

    pub async fn active_commands(&self) -> Result<i64> {
        self.request(|db, _| Ok(db.sql.query_row(COUNT_COMMANDS, [], |row| row.get(0))?))
            .await
    }

    pub async fn queue_command(&self, entry: TaskAdmission) -> Result<()> {
        if entry.target_agent != "command" {
            return Err(Error::Invalid("invalid command source"));
        }
        self.reserve_tasks(vec![(entry, None)], None).await
    }

    pub async fn queue_watch(&self, entry: TaskAdmission) -> Result<()> {
        if entry.target_agent != WATCH_TARGET {
            return Err(Error::Invalid("invalid watch source"));
        }
        self.reserve_tasks(vec![(entry, None)], None).await
    }

    pub async fn session_watches(&self) -> Result<Vec<AppTask>> {
        self.request(|db, id| {
            let mut query = db.sql.prepare(&format!(
                "SELECT {COLUMNS}, workspace, NULL FROM app_tasks WHERE conversation = ? AND target_agent = 'session_watch'
                 ORDER BY (delivery_state = 'Pending') DESC, created_unix_ms DESC, id LIMIT 32"
            ))?;
            let rows = query.query_map([id], task_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        }).await
    }

    pub async fn close_watch(&self, task: TaskId, cancelled: bool) -> Result<()> {
        self.request(move |db, id| {
            changed(db.sql.execute(
                "UPDATE app_tasks SET child_state = CASE WHEN child_state='Running' THEN ? ELSE child_state END, delivery_state = 'Unreconciled',
                 updated_unix_ms = CAST(unixepoch('subsec') * 1000 AS INTEGER), dismissed_unix_ms = CAST(unixepoch('subsec') * 1000 AS INTEGER)
                 WHERE conversation = ? AND id = ? AND target_agent = 'session_watch' AND delivery_state = 'Pending'",
                params![if cancelled { TaskChildState::Cancelled } else { TaskChildState::Uncertain }, id, task])?)
        }).await
    }

    /// Reserve a ledger slot before launching work. The caller still owns policy
    /// qualification, authorization and worker lifespan.
    pub async fn queue_task(&self, entry: TaskAdmission) -> Result<TaskTranscript> {
        let mut histories = self.reserve_children(vec![entry], None).await?;
        Ok(histories.pop().expect("single child reservation"))
    }

    pub async fn queue_task_batch(
        &self,
        batch: TaskId,
        entries: Vec<TaskAdmission>,
    ) -> Result<Vec<TaskTranscript>> {
        if !(2..=DELEGATION_BATCH_LIMIT).contains(&entries.len()) {
            return Err(Error::Invalid("invalid delegation batch size"));
        }
        let owner = &entries[0];
        if entries.iter().any(|entry| {
            entry.parent_binding != owner.parent_binding
                || entry.parent_epoch != owner.parent_epoch
                || entry.parent_run != owner.parent_run
                || !matches!(entry.callback, CallbackPolicy::Portable(_))
        }) {
            return Err(Error::Invalid(
                "invalid delegation batch owner or callback policy",
            ));
        }
        self.reserve_children(entries, Some(batch)).await
    }

    async fn reserve_children(
        &self,
        entries: Vec<TaskAdmission>,
        batch: Option<TaskId>,
    ) -> Result<Vec<TaskTranscript>> {
        let mut histories = Vec::with_capacity(entries.len());
        let mut slots = Vec::with_capacity(entries.len());
        for entry in entries {
            let history = TaskTranscript {
                parent: self.clone(),
                id: ConversationId::random()?,
                binding: BindingId::random()?,
                run: RunId::random()?,
            };
            slots.push((entry, Some((history.id.clone(), history.binding.clone()))));
            histories.push(history);
        }
        self.reserve_tasks(slots, batch).await?;
        Ok(histories)
    }

    async fn reserve_tasks(&self, entries: Vec<Slot>, batch: Option<TaskId>) -> Result<()> {
        let entries = entries
            .into_iter()
            .map(|(entry, child)| {
                if matches!(entry.target_agent.as_str(), "command" | WATCH_TARGET)
                    != child.is_none()
                {
                    return Err(Error::Invalid("invalid task source"));
                }
                label(&entry.target_agent, 256)?;
                let workspace = workspace_path(&entry.workspace)?;
                if entry.parent_epoch <= 0
                    || entry.prompt_summary.trim().is_empty()
                    || entry.prompt_summary.len() > MAX_SUMMARY_BYTES
                {
                    return Err(Error::Invalid("invalid task epoch or prompt summary"));
                }
                Ok((entry, child, workspace))
            })
            .collect::<Result<Vec<_>>>()?;

        self.request(move |db, id| {
            let tx = db.sql.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let owner = &entries[0].0;
            if tx.query_row("SELECT active_binding FROM conversations WHERE id = ? AND deleted = 0",
                [id], |row| row.get::<_, Option<BindingId>>(0))?.as_ref() != Some(&owner.parent_binding) {
                return Err(Error::Conflict("task parent binding is not active"));
            }
            let (active, limit): (i64, i64) = match owner.target_agent.as_str() {
                WATCH_TARGET => (tx.query_row("SELECT count(*) FROM app_tasks WHERE conversation = ? AND target_agent = 'session_watch' AND delivery_state IN ('Pending', 'Delivered')", [id], |row| row.get(0))?, WATCH_LIMIT),
                "command" => (tx.query_row(COUNT_COMMANDS, [], |row| row.get(0))?, COMMAND_LIMIT),
                _ => (tx.query_row(COUNT_ACTIVE, [], |row| row.get(0))?, ACTIVE_TASK_LIMIT),
            };
            if active + entries.len() as i64 > limit {
                return Err(Error::Limit("active application task limit reached"));
            }
            returns::check_capacity(&tx, id, entries.len())?;
            // A native continuation can delegate before its first transcript record.
            if let Some(run) = &owner.parent_run {
                tx.execute("INSERT OR IGNORE INTO runs (conversation, binding, id) VALUES (?, ?, ?)",
                    params![id, owner.parent_binding, run])?;
            }
            for (position, (entry, child, workspace)) in entries.into_iter().enumerate() {
            tx.execute(
                "INSERT INTO app_tasks (id, conversation, parent_binding, parent_epoch, parent_run,
                    target_agent, depth, child_state, delivery_state, prompt_summary, workspace, created_unix_ms, updated_unix_ms)
                 VALUES (?, ?, ?, ?, ?, ?, 1, CASE WHEN ?6 = 'session_watch' THEN 'Running' ELSE 'Queued' END, 'Pending', ?, ?,
                    CAST(unixepoch('subsec') * 1000 AS INTEGER), CAST(unixepoch('subsec') * 1000 AS INTEGER))",
                params![entry.id, id, entry.parent_binding, entry.parent_epoch, entry.parent_run,
                    entry.target_agent, entry.prompt_summary, workspace],
            )?;
            entry.callback.reserve(&tx, id, &entry.id, batch.as_ref().map(|batch| (batch, position)))?;
            if let Some((child_id,child_binding)) = child {
            tx.execute(
                "INSERT INTO conversations (id, workspace, title, delegated_task) VALUES (?, ?, ?, ?)",
                params![child_id, workspace, super::DEFAULT_CONVERSATION_TITLE, entry.id],
            )?;
            tx.execute(
                "INSERT INTO bindings (conversation, id, agent_instance, compatibility) VALUES (?, ?, ?, 'delegated')",
                params![child_id, child_binding, entry.target_agent],
            )?;
            }
            }
            tx.commit()?;
            Ok(())
        }).await
    }

    /// Persist native outcome before handing the result to the parent.
    pub async fn transition_task_child(
        &self,
        task: TaskId,
        expected: TaskChildState,
        next: TaskChildState,
        result: Option<String>,
        reason: Option<String>,
    ) -> Result<()> {
        use TaskChildState::*;
        if !matches!(
            (expected, next),
            (Queued, Running | Cancelling | Failed | Uncertain)
                | (Running, Cancelling | Completed | Failed | Uncertain)
                | (Cancelling, Completed | Failed | Cancelled | Uncertain)
        ) || (matches!(next, Running | Cancelling) && (result.is_some() || reason.is_some()))
            || result
                .as_ref()
                .is_some_and(|value| value.len() > MAX_SUMMARY_BYTES)
            || reason
                .as_ref()
                .is_some_and(|value| value.len() > MAX_ERROR_BYTES)
        {
            return Err(Error::Invalid("invalid task outcome or transition"));
        }
        self.request(move |db, id| {
            let tx = db.sql.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let terminal = matches!(next, Completed|Failed|Cancelled|Uncertain);
            let (suppressed, batch) = if terminal {
                tx.query_row("SELECT suppressed, batch FROM app_returns WHERE task=?", [&task],
                    |r| Ok((r.get::<_,bool>(0)?, r.get::<_,Option<TaskId>>(1)?))).optional()?.unwrap_or_default()
            } else {
                (false, None)
            };
            changed(tx.execute(
                "UPDATE app_tasks SET child_state = ?1, result_summary = ?2, error_reason = ?3,
                    delivery_state = CASE WHEN ?1 = 'Uncertain' OR ?4 THEN 'Unreconciled' ELSE delivery_state END,
                    dismissed_unix_ms = CASE WHEN ?4 THEN CAST(unixepoch('subsec') * 1000 AS INTEGER) END,
                    updated_unix_ms = CAST(unixepoch('subsec') * 1000 AS INTEGER)
                 WHERE conversation = ?5 AND id = ?6 AND child_state = ?7",
                params![next, result, reason, suppressed, id, task, expected])?)?;
            if terminal && !suppressed {
                if let Some(batch) = batch {
                    returns::settle_batch(&tx, &batch)?;
                } else if next != Uncertain {
                    tx.execute("UPDATE app_returns SET ready=(SELECT coalesce(max(ready),0)+1 FROM app_returns),
                        finished_ms=(SELECT updated_unix_ms FROM app_tasks WHERE id=?1) WHERE task=?1 AND ready IS NULL", [&task])?;
                }
            }
            tx.commit()?;
            Ok(())
        }).await
    }

    pub async fn retire_task_result(&self, task: TaskId) -> Result<()> {
        self.request(move |db, id| {
            db.sql.execute(
                "UPDATE app_tasks SET delivery_state = 'Unreconciled',
                     updated_unix_ms = CAST(unixepoch('subsec') * 1000 AS INTEGER)
                 WHERE conversation = ? AND id = ? AND delivery_state = 'Pending'
                   AND child_state IN ('Completed', 'Failed', 'Cancelled')",
                params![id, task],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn discard_pending_callback(&self, task: TaskId) -> Result<Vec<TaskId>> {
        self.request(move |db, id| {
            let mut statement = db.sql.prepare(
                "WITH selected AS MATERIALIZED (
                    SELECT r.task, r.batch FROM app_returns r JOIN app_tasks t ON r.task=t.id
                    WHERE r.conversation=?1 AND r.task=?2 AND r.attempt IS NULL AND r.ready IS NOT NULL
                        AND t.delivery_state='Pending' AND t.dismissed_unix_ms IS NULL)
                 UPDATE app_tasks SET delivery_state='Unreconciled',
                    dismissed_unix_ms=CAST(unixepoch('subsec') * 1000 AS INTEGER),
                    updated_unix_ms=CAST(unixepoch('subsec') * 1000 AS INTEGER)
                 WHERE conversation=?1 AND delivery_state='Pending' AND id IN
                    (SELECT task FROM selected UNION ALL SELECT r.task FROM app_returns r JOIN selected s ON r.batch=s.batch)
                 RETURNING id",
            )?;
            let rows = statement.query_map(params![id, task], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        }).await
    }

    /// Explicitly dispose of an unresolved delivery without claiming consumption.
    pub async fn dismiss_task(&self, task: TaskId) -> Result<()> {
        self.request(move |db, id| {
            changed(db.sql.execute(
                "UPDATE app_tasks SET dismissed_unix_ms = CAST(unixepoch('subsec') * 1000 AS INTEGER),
                    updated_unix_ms = CAST(unixepoch('subsec') * 1000 AS INTEGER)
                 WHERE conversation = ? AND id = ? AND delivery_state = 'Unreconciled' AND dismissed_unix_ms IS NULL",
                params![id, task])?)
        }).await
    }
}

fn task_columns(db: &super::Database, version: i64) -> Result<Option<String>> {
    let workspace = if version >= 7 { "workspace" } else { "NULL" };
    let child = if has_delegated_column(&db.sql, version)? {
        CHILD
    } else {
        "NULL"
    };
    Ok((version >= 5).then(|| format!("{COLUMNS}, {workspace}, {child}")))
}

impl super::Database {
    fn task_list(&self, id: &ConversationId, columns: &str) -> Result<Vec<AppTask>> {
        let mut query = self.sql.prepare(&format!(
            "SELECT {columns} FROM app_tasks WHERE conversation = ?
             AND EXISTS (SELECT 1 FROM conversations WHERE id = ?1 AND deleted = 0)
             ORDER BY ({BLOCKING_TASK}) DESC, created_unix_ms DESC, id LIMIT ?"
        ))?;
        let rows = query.query_map(params![id, PAGE_SIZE as i64], task_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn task(&self, id: &ConversationId, task: &TaskId, columns: &str) -> Result<Option<AppTask>> {
        Ok(self
            .sql
            .query_row(
                &format!(
                    "SELECT {columns} FROM app_tasks WHERE conversation = ? AND id = ?
             AND EXISTS (SELECT 1 FROM conversations WHERE id = ?1 AND deleted = 0)"
                ),
                params![id, task],
                task_row,
            )
            .optional()?)
    }

    fn task_history(&self, child: Option<&ConversationId>) -> Result<Option<LocalRecordPage>> {
        child
            .map(|child| self.recent_records(child, self.watermark(child)?))
            .transpose()
    }
}

fn changed(count: usize) -> Result<()> {
    if count == 1 {
        Ok(())
    } else {
        Err(Error::Conflict(
            "no matching application task in the expected state",
        ))
    }
}

fn task_row(row: &Row<'_>) -> rusqlite::Result<AppTask> {
    Ok(AppTask {
        id: row.get(0)?,
        conversation: row.get(1)?,
        parent_binding: row.get(2)?,
        parent_epoch: row.get(3)?,
        parent_run: row.get(4)?,
        target_agent: row.get(5)?,
        depth: row.get(6)?,
        child_state: row.get(7)?,
        delivery_state: row.get(8)?,
        prompt_summary: row.get(9)?,
        result_summary: row.get(10)?,
        error_reason: row.get(11)?,
        created_unix_ms: row.get(12)?,
        updated_unix_ms: row.get(13)?,
        dismissed_unix_ms: row.get(14)?,
        workspace: row.get(15)?,
        child_conversation: row.get(16)?,
    })
}
