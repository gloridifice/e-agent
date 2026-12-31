use super::*;
use e_runtime::project_memory::{
    Fact, Operation, Request, Target, FACT_LIMIT, RECALL_LIMIT, TEXT_LIMIT,
};

fn memory_error(error: Error) -> Error {
    match error {
        Error::Sqlite(_) | Error::Io(_) | Error::UnsafePath(_) | Error::Integrity(_) => {
            Error::Conflict("Project memory storage unavailable")
        }
        other => other,
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct MemoryScope(String);

impl Store {
    pub async fn project_memory_scope(
        &self,
        cwd: &Path,
        bot: Option<ConversationId>,
    ) -> Result<MemoryScope> {
        let project = Project::resolve(&self.root, cwd).await?;
        self.request(move |db| {
            project.check_workspace(&db.sql)?;
            if let Some(bot) = bot {
                if project.owner(&db.sql)?.as_ref() != Some(&bot) {
                    return Err(Error::Conflict("Bot project changed"));
                }
            }
            Ok(MemoryScope(project.key))
        })
        .await
        .map_err(memory_error)
    }

    pub async fn project_memory(&self, request: Request) -> Result<Vec<Fact>> {
        let scope = match request.target {
            Target::Workspace(cwd) => self.project_memory_scope(&cwd, None).await?,
            Target::Bot(id) => {
                let id = ConversationId::parse(&id)?;
                self.request(move |db| {
                    Ok(MemoryScope(
                        db.sql
                            .query_row(
                                "SELECT project FROM workspace_bots WHERE conversation=?",
                                [&id],
                                |row| row.get(0),
                            )
                            .optional()?
                            .ok_or(Error::Missing("Bot not found"))?,
                    ))
                })
                .await
                .map_err(memory_error)?
            }
        };
        self.memory(scope, request.operation, FACT_LIMIT).await
    }

    pub async fn memory(
        &self,
        scope: MemoryScope,
        operation: Option<Operation>,
        limit: u16,
    ) -> Result<Vec<Fact>> {
        self.request(move |db| {
            let editing = operation.as_ref().is_some_and(Operation::is_edit);
            let tx = db.sql.transaction_with_behavior(if editing { TransactionBehavior::Immediate } else { TransactionBehavior::Deferred })?;
            let mut id_filter = None;
            let mut query = String::new();
            let mut limit = limit.min(FACT_LIMIT);
            let project = &scope.0;
            match operation {
                None => (),
                Some(Operation::Recall { query: needle }) => {
                    validate_text(&needle)?;
                    query = needle;
                    limit = limit.min(RECALL_LIMIT);
                }
                Some(Operation::Remember { text, pinned }) => {
                    validate_fact(&text)?;
                    let count: u16 = tx.query_row("SELECT count(*) FROM project_facts WHERE project=?", [project], |r| r.get(0))?;
                    if count >= FACT_LIMIT { return Err(Error::Limit("Project memory is full")); }
                    let id = RecordId::random()?;
                    tx.execute("INSERT INTO project_facts(id,project,body,pinned) VALUES(?,?,?,?)", params![id,project,text,pinned])?;
                    id_filter = Some(id);
                }
                Some(Operation::Update { fact_id, text, pinned }) => {
                    validate_fact(&text)?;
                    let id = RecordId::parse(&fact_id)?;
                    if tx.execute("UPDATE project_facts SET body=?, pinned=? WHERE project=? AND id=?", params![text,pinned,project,id])? != 1 {
                        return Err(Error::Missing("Project memory not found"));
                    }
                    id_filter = Some(id);
                }
                Some(Operation::Forget { fact_id }) => {
                    if tx.execute("DELETE FROM project_facts WHERE project=? AND id=?", params![project,RecordId::parse(&fact_id)?])? != 1 {
                        return Err(Error::Missing("Project memory not found"));
                    }
                    limit = 0;
                }
            }
            let facts = tx.prepare(
                "SELECT id,body,pinned FROM project_facts WHERE project=?1 AND (?2 IS NULL OR id=?2) AND instr(body,?3)>0
                 ORDER BY pinned DESC, seq DESC LIMIT ?4",
            )?.query_map(params![project,id_filter,query,limit], |r| {
                Ok(Fact { id: r.get::<_, RecordId>(0)?.as_str().into(), text: r.get(1)?, pinned: r.get(2)? })
            })?.collect::<rusqlite::Result<_>>()?;
            tx.commit()?;
            Ok(facts)
        }).await.map_err(memory_error)
    }
}

fn validate_fact(text: &str) -> Result<()> {
    validate_text(text)?;
    if text.trim().is_empty() {
        return Err(Error::Invalid("Empty project memory"));
    }
    Ok(())
}

fn validate_text(text: &str) -> Result<()> {
    if text.len() > TEXT_LIMIT
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(Error::Invalid("Invalid or oversized project memory text"));
    }
    Ok(())
}
