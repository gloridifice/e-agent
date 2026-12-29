use super::*;
use e_runtime::bot::{Task, TaskState};
use rusqlite::Row;

const MAX_RUNNING: i64 = 32;
const HISTORY: i64 = 64;
const INDEPENDENT: &str = "EXISTS (SELECT 1 FROM conversations c WHERE c.id=t.target AND c.workspace=t.cwd
    AND c.saved=1 AND c.deleted=0 AND c.delegated_task IS NULL AND NOT EXISTS (SELECT 1 FROM workspace_bots WHERE conversation=c.id))";
const FIELDS: &str =
    "id, owner, target, title, cwd, route, json_quote(state), delivered, user_cancelled, work, role";

enum Reservation {
    New,
    Continue(TaskId),
    Managed(Conversation, Option<TaskId>),
}

impl Conversation {
    pub async fn save_bot_prior_success(&self, task: TaskId, prior: BotPriorSuccess) -> Result<()> {
        validate_text(&prior.summary, 4096)?;
        self.request(move |db, target| {
            let saved = db.sql.execute(
                "INSERT INTO bot_prior_success(task,dispatch,run,summary)
                 SELECT id,?1,?2,?3 FROM bot_tasks WHERE id=?4 AND target=?5 AND state='running'
                 AND EXISTS(SELECT 1 FROM runs WHERE conversation=?5 AND id=?2)
                 ON CONFLICT(task) DO UPDATE SET dispatch=excluded.dispatch,run=excluded.run,summary=excluded.summary",
                params![prior.dispatch_id, prior.run, prior.summary, task, target],
            )?;
            if saved != 1 {
                return Err(Error::Conflict("Bot assignment changed before promotion"));
            }
            Ok(())
        }).await.map_err(redact)
    }

    /// A first brief after explicit takeover, never an implicit launch or a retry.
    pub async fn assign_managed_target(
        &self,
        task: Task,
        previous: Option<TaskId>,
        scope: BotScope,
    ) -> Result<bool> {
        self.store
            .reserve_assignment(task, Reservation::Managed(self.clone(), previous), scope)
            .await
    }

    pub async fn has_private_checkpoint(&self) -> Result<bool> {
        self.request(|db, id| {
            let file = format!("{}.json", id.as_str());
            for client in Database::private_draft_clients(&db.root)? {
                if root::check_if_exists(&client.join(&file), false)? {
                    return Ok(true);
                }
            }
            Ok(false)
        })
        .await
        .map_err(redact)
    }

    /// A dispatch card needs a reopenable target even when the first startup fails.
    pub async fn save_assignment_target(&self, task: TaskId) -> Result<()> {
        self.request(move |db, id| {
            let tx = db.sql.transaction()?;
            let changed = tx.execute(
                "UPDATE conversations AS c SET saved=1, shared_route=t.route
                 FROM bot_tasks AS t WHERE c.id=?1 AND t.target=c.id AND t.id=?2
                 AND t.state='running' AND t.cwd=c.workspace AND c.saved=0 AND c.deleted=0
                 AND c.active_binding IS NULL AND c.delegated_task IS NULL",
                params![id, task],
            )?;
            if changed != 1 {
                return Err(Error::Conflict("missing new assignment target"));
            }
            // Optional extension: older stores have no creation markers, even on follow-up.
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS bot_target_origins (
                    target TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
                    created_ms INTEGER NOT NULL
                ) STRICT;",
            )?;
            tx.execute(
                "INSERT INTO bot_target_origins VALUES (?, CAST(unixepoch('subsec') * 1000 AS INTEGER))",
                [id],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
        .map_err(redact)
    }
}

fn ordinary_target(sql: &Connection, id: &ConversationId) -> Result<Option<PathBuf>> {
    Ok(sql.query_row(
        "SELECT workspace FROM conversations c WHERE c.id=? AND c.saved=1 AND c.deleted=0
         AND c.delegated_task IS NULL AND NOT EXISTS (SELECT 1 FROM workspace_bots WHERE conversation=c.id)
         AND NOT EXISTS (SELECT 1 FROM temporary_sessions WHERE conversation=c.id)",
        [id], |row| row.get::<_, String>(0).map(PathBuf::from),
    ).optional()?)
}

impl Store {
    /// Validate membership before even acquiring the target lease or reconciling its tasks.
    pub async fn bot_management_target(
        &self,
        owner: ConversationId,
        target: ConversationId,
    ) -> Result<PathBuf> {
        let unavailable = || Error::Conflict("Not an ordinary project session");
        let cwd = self
            .request(move |db| ordinary_target(&db.sql, &target))
            .await
            .map_err(redact)?
            .ok_or_else(unavailable)?;
        if !self.bot_same_project(owner, cwd.clone()).await? {
            return Err(unavailable());
        }
        Ok(cwd)
    }

    pub async fn bot_routes(&self) -> Result<Vec<Grant>> {
        self.request(|db| {
            let tx = db.sql.unchecked_transaction()?;
            let routes = grants(&tx)?;
            tx.commit()?;
            Ok(routes)
        })
        .await
        .map_err(redact)
    }

    pub async fn bot_tasks(&self, owner: ConversationId) -> Result<Vec<Task>> {
        self.request(move |db| recent(&db.sql, Some(&owner)))
            .await
            .map_err(redact)
    }

    pub async fn owned_bot_task(&self, owner: ConversationId, id: TaskId) -> Result<Option<Task>> {
        self.request(move |db| {
            let mut stmt = db.sql.prepare(&format!(
                "SELECT {FIELDS}, summary FROM bot_tasks WHERE owner=? AND id=?"
            ))?;
            let mut rows = stmt.query(params![owner, id])?;
            rows.next()?.map(read).transpose()
        })
        .await
        .map_err(redact)
    }

    pub async fn bot_prior_success(
        &self,
        owner: ConversationId,
        task: TaskId,
    ) -> Result<Option<BotPriorSuccess>> {
        self.request(move |db| {
            Ok(db.sql.query_row(
                "SELECT p.dispatch,p.run,p.summary FROM bot_prior_success p JOIN bot_tasks t ON t.id=p.task
                 WHERE t.owner=? AND p.task=?",
                params![owner, task], |r| Ok(BotPriorSuccess {
                    dispatch_id: r.get(0)?, run: r.get(1)?, summary: r.get(2)?,
                }),
            ).optional()?)
        }).await.map_err(redact)
    }

    pub async fn pending_bot_result(
        &self,
        owner: ConversationId,
        scope: BotScope,
    ) -> Result<Option<Task>> {
        self.request(move |db| {
            let mut stmt = db.sql.prepare(&format!(
                "SELECT {FIELDS}, summary FROM bot_result_outbox o JOIN bot_tasks t ON t.id=o.task
                 WHERE o.scope=? AND o.phase='pending' AND t.owner=? AND t.delivered=0
                 AND t.state IN ('completed','failed','stopped','uncertain') ORDER BY t.seq LIMIT 1"
            ))?;
            let mut rows = stmt.query(params![scope, owner])?;
            rows.next()?.map(read).transpose()
        })
        .await
        .map_err(redact)
    }

    pub async fn bot_task_for(&self, target: ConversationId) -> Result<Option<Task>> {
        self.request(move |db| latest(&db.sql, &target))
            .await
            .map_err(redact)
    }

    pub async fn managed_bot_target(
        &self,
        owner: ConversationId,
        target: ConversationId,
    ) -> Result<Option<Task>> {
        self.request(move |db| {
            let mut stmt = db.sql.prepare(&format!(
                "SELECT {FIELDS}, summary FROM bot_tasks t WHERE owner=?1 AND target=?2
                 AND seq=(SELECT max(seq) FROM bot_tasks WHERE target=?2) AND {INDEPENDENT}"
            ))?;
            let mut rows = stmt.query(params![owner, target])?;
            rows.next()?.map(read).transpose()
        })
        .await
        .map_err(redact)
    }

    pub async fn bot_work(
        &self,
        owner: ConversationId,
        work: String,
        role: Option<String>,
    ) -> Result<Vec<Task>> {
        validate_work(Some(&work), role.as_deref())?;
        self.request(move |db| {
            let mut stmt = db.sql.prepare(&format!(
                "SELECT {FIELDS}, '' FROM bot_tasks t WHERE owner=?1 AND work=?2
                 AND (?3 IS NULL OR role=?3)
                 AND seq=(SELECT max(seq) FROM bot_tasks WHERE target=t.target)
                 AND (state='running' OR {INDEPENDENT})
                 ORDER BY seq DESC LIMIT 32"
            ))?;
            let mut rows = stmt.query(params![owner, work, role])?;
            let mut tasks = Vec::new();
            while let Some(row) = rows.next()? {
                tasks.push(read(row)?);
            }
            Ok(tasks)
        })
        .await
        .map_err(redact)
    }

    pub async fn reserve_bot_task(&self, task: Task, scope: BotScope) -> Result<bool> {
        self.reserve_assignment(task, Reservation::New, scope).await
    }

    pub async fn continue_bot_task(
        &self,
        task: Task,
        previous: TaskId,
        scope: BotScope,
    ) -> Result<bool> {
        self.reserve_assignment(task, Reservation::Continue(previous), scope)
            .await
    }

    async fn reserve_assignment(
        &self,
        task: Task,
        reservation: Reservation,
        scope: BotScope,
    ) -> Result<bool> {
        let id = TaskId::parse(&task.id)?;
        let owner = ConversationId::parse(&task.owner)?;
        let target = ConversationId::parse(&task.target)?;
        if owner == target
            || task.state != TaskState::Running
            || task.delivered
            || task.user_cancelled
            || !task.summary.is_empty()
        {
            return Err(Error::Invalid("invalid new Bot task"));
        }
        validate_work(task.work.as_deref(), task.role.as_deref())?;
        label(&task.title, 256)?;
        if task.title.trim().is_empty() {
            return Err(Error::Invalid("missing Bot task title"));
        }
        validate_route(&task.route)?;
        let project = Project::resolve(&self.root, &task.cwd).await?;
        self.request(move |db| {
            let tx = db.sql.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM bot_tasks WHERE id=?)",
                [&id], |r| r.get::<_, bool>(0),
            )? {
                return Ok(false);
            }
            if !project.matches(&tx, &owner)? {
                return Err(Error::Conflict("Bot does not own this project"));
            }
            if !grants(&tx)?.iter().any(|grant| grant.permits(&task.route)) {
                return Err(Error::Conflict("Bot route not enabled"));
            }
            check_target(&tx, &target, &task, &reservation)?;
            let running: i64 = tx.query_row(
                "SELECT count(*) FROM bot_tasks WHERE state='running'", [], |r| r.get(0),
            )?;
            if running >= MAX_RUNNING {
                return Err(Error::Limit("too many running Bot tasks"));
            }
            tx.execute(
                "INSERT INTO bot_tasks(id,owner,target,title,cwd,route,work,role,state,summary) VALUES(?,?,?,?,?,?,?,?,'running','')",
                params![id, owner, target, task.title, workspace_path(&task.cwd)?, serde_json::to_string(&task.route)?,task.work,task.role],
            )?;
            tx.execute("INSERT INTO bot_result_outbox(task,scope,phase) VALUES(?,?,'armed')", params![id, scope])?;
            tx.commit()?;
            Ok(true)
        }).await.map_err(redact)
    }

    pub async fn transition_bot_task(
        &self,
        id: String,
        from: TaskState,
        to: TaskState,
        summary: String,
        user_cancelled: bool,
    ) -> Result<bool> {
        use TaskState::*;
        let id = TaskId::parse(&id)?;
        validate_text(&summary, 4096)?;
        if (user_cancelled && to != Stopped)
            || !matches!(
                (from, to),
                (Running, Completed | Failed | Stopped | Uncertain)
            )
        {
            return Err(Error::Invalid("invalid Bot task transition"));
        }
        self.request(move |db| {
            let tx = db.sql.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if tx.execute(
                "UPDATE bot_tasks SET state=json_extract(?, '$'), summary=?, user_cancelled=? WHERE id=? AND state=json_extract(?, '$')",
                params![serde_json::to_string(&to)?, summary, user_cancelled, id, serde_json::to_string(&from)?],
            )? != 1 { return Ok(false); }
            tx.execute("UPDATE bot_result_outbox SET phase='pending' WHERE task=? AND phase='armed'", [id])?;
            tx.commit()?;
            Ok(true)
        }).await.map_err(redact)
    }

    /// Only the service holding the exclusive startup guard may reconcile abandoned work.
    pub async fn recover_bot_tasks(&self) -> Result<()> {
        self.request(|db| {
            let tx = db
                .sql
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "UPDATE bot_tasks SET state='uncertain' WHERE state='running'",
                [],
            )?;
            results::retire(&tx, None, "restart")?;
            tx.commit()?;
            Ok(())
        })
        .await
        .map_err(redact)
    }
}

fn validate_work(work: Option<&str>, role: Option<&str>) -> Result<()> {
    if role.is_some() && work.is_none() {
        return Err(Error::Invalid("Bot role requires work"));
    }
    for value in work.into_iter().chain(role) {
        label(value, 128)?;
        if value.trim() != value {
            return Err(Error::Invalid("untrimmed Bot responsibility"));
        }
    }
    Ok(())
}

fn check_target(
    sql: &Connection,
    target: &ConversationId,
    task: &Task,
    reservation: &Reservation,
) -> Result<()> {
    let previous = latest(sql, target)?;
    let expected = match reservation {
        Reservation::New => None,
        Reservation::Continue(id) => Some(id),
        Reservation::Managed(lease, expected) => {
            if lease.id() != target
                || ordinary_target(sql, target)?.as_ref() != Some(&task.cwd)
                || previous
                    .as_ref()
                    .is_some_and(|t| t.state != TaskState::Uncertain)
                || sql.query_row(
                    &format!(
                        "SELECT EXISTS(SELECT 1 FROM unresolved_deliveries WHERE conversation=?1)
                        OR EXISTS(SELECT 1 FROM app_tasks WHERE conversation=?1 AND {})",
                        crate::storage::db::BLOCKING_TASK
                    ),
                    [target],
                    |row| row.get::<_, bool>(0),
                )?
            {
                return Err(Error::Conflict(
                    "Management target changed or requires recovery",
                ));
            }
            expected.as_ref()
        }
    };
    if previous.as_ref().map(|t| t.id.as_str()) != expected.map(|id| id.as_str())
        || previous.as_ref().is_some_and(|prior| {
            prior.owner != task.owner
                || prior.cwd != task.cwd
                || prior.work != task.work
                || prior.role != task.role
                || prior.state == TaskState::Running
                || (prior.state == TaskState::Uncertain
                    && !matches!(reservation, Reservation::Managed(..)))
        })
    {
        return Err(Error::Conflict(
            "Bot target is busy, uncertain or owned by another Bot",
        ));
    }
    let eligible = match reservation {
        Reservation::New => !sql.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversations WHERE id=?)",
            [target],
            |row| row.get::<_, bool>(0),
        )?,
        Reservation::Continue(_) => ordinary_target(sql, target)?.as_ref() == Some(&task.cwd),
        Reservation::Managed(..) => true,
    };
    if !eligible {
        return Err(Error::Conflict("missing or unrelated Bot target"));
    }
    Ok(())
}

pub(super) fn recent(sql: &Connection, owner: Option<&ConversationId>) -> Result<Vec<Task>> {
    let (scope, summary) = if owner.is_some() {
        ("WHERE owner=?2", "summary")
    } else {
        ("", "''")
    };
    let mut stmt = sql.prepare(&format!(
        "SELECT {FIELDS}, {summary} FROM bot_tasks {scope} ORDER BY (state='running') DESC, seq DESC LIMIT ?1"
    ))?;
    let mut rows = match owner {
        Some(owner) => stmt.query(params![HISTORY, owner])?,
        None => stmt.query([HISTORY])?,
    };
    let mut tasks = Vec::new();
    while let Some(row) = rows.next()? {
        tasks.push(read(row)?);
    }
    Ok(tasks)
}

fn latest(sql: &Connection, target: &ConversationId) -> Result<Option<Task>> {
    let mut stmt = sql.prepare(&format!(
        "SELECT {FIELDS}, summary FROM bot_tasks WHERE target=? ORDER BY seq DESC LIMIT 1"
    ))?;
    let mut rows = stmt.query([target])?;
    rows.next()?.map(read).transpose()
}

fn read(row: &Row<'_>) -> Result<Task> {
    Ok(Task {
        id: row.get::<_, TaskId>(0)?.as_str().to_owned(),
        owner: row.get::<_, ConversationId>(1)?.as_str().to_owned(),
        target: row.get::<_, ConversationId>(2)?.as_str().to_owned(),
        title: row.get(3)?,
        cwd: PathBuf::from(row.get::<_, String>(4)?),
        route: serde_json::from_str(&row.get::<_, String>(5)?)?,
        state: serde_json::from_str(&row.get::<_, String>(6)?)?,
        delivered: row.get(7)?,
        user_cancelled: row.get(8)?,
        work: row.get(9)?,
        role: row.get(10)?,
        summary: row.get(11)?,
    })
}
