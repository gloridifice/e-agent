//! Local project coordinators. Bot edits do not take over a conversation's live lease.
mod memory;
mod project;
pub use memory::MemoryScope;
mod prompts;
pub(super) mod results;
mod routes;
mod tasks;

use super::*;
use e_runtime::{
    bot::{Choice, Grant, Profile, Request, Snapshot},
    shared_session::Route,
};
use project::Project;
use routes::{choices, grants, save_choices, validate_route};
use rusqlite::{Connection, Transaction, TransactionBehavior};

const MAX_PROFILES: i64 = 96;

impl Store {
    pub async fn bot_request(&self, request: Request) -> Result<Snapshot> {
        let project = match &request {
            Request::Create { cwd } => Some(Project::registration(&self.root, cwd).await?),
            _ => None,
        };
        self.request(move |db| catalog(db, request, project))
            .await
            .map_err(redact)
    }

    pub async fn bot(&self, id: ConversationId) -> Result<Option<Profile>> {
        self.request(move |db| Ok(profiles(&db.sql, Some(&id))?.pop()))
            .await
            .map_err(redact)
    }

    pub async fn bot_same_project(&self, owner: ConversationId, cwd: PathBuf) -> Result<bool> {
        let project = Project::resolve(&self.root, &cwd).await?;
        self.request(move |db| project.matches(&db.sql, &owner))
            .await
            .map_err(redact)
    }
}

fn redact(error: Error) -> Error {
    match error {
        Error::Sqlite(_) | Error::Io(_) | Error::UnsafePath(_) | Error::Integrity(_) => {
            Error::Conflict("Bot storage unavailable")
        }
        Error::Json(_) => Error::Invalid("invalid stored Bot data"),
        other => other,
    }
}

fn catalog(db: &Database, request: Request, project: Option<Project>) -> Result<Snapshot> {
    let behavior = if request.is_edit() {
        TransactionBehavior::Immediate
    } else {
        TransactionBehavior::Deferred
    };
    let tx = Transaction::new_unchecked(&db.sql, behavior)?;
    let mut lease = None;
    let selected = match request {
        Request::List => None,
        Request::Create { cwd } => {
            let project = project.ok_or(Error::Invalid("missing Bot project"))?;
            project.check_workspace(&tx)?;
            if let Some(id) = project.owner(&tx)? {
                Some(id)
            } else {
                let count: i64 =
                    tx.query_row("SELECT count(*) FROM workspace_bots", [], |r| r.get(0))?;
                if count >= MAX_PROFILES {
                    return Err(Error::Limit("Bot catalog is full"));
                }
                let id = ConversationId::random()?;
                lease = Some(db.acquire(&id)?);
                project.insert(&tx, &id, &cwd)?;
                Some(id)
            }
        }
        Request::Routes { routes } => {
            save_choices(&tx, &routes)?;
            None
        }
        Request::Get { id } => Some(require_bot(&tx, &id)?),
        Request::Visibility { id, hidden } => {
            let id = require_bot(&tx, &id)?;
            tx.execute(
                "UPDATE workspace_bots SET hidden=? WHERE conversation=?",
                params![hidden, id],
            )?;
            Some(id)
        }
        Request::Profile {
            id,
            name,
            shape,
            tone,
        } => {
            let id = require_bot(&tx, &id)?;
            label(&name, 128)?;
            if name.trim().is_empty() {
                return Err(Error::Invalid("empty Bot name"));
            }
            tx.execute(
                "UPDATE workspace_bots SET name=?, appearance=? WHERE conversation=?",
                params![name.trim(), serde_json::to_string(&(shape, tone))?, id],
            )?;
            Some(id)
        }
    };
    let snapshot = Snapshot {
        created: lease.is_some(),
        profiles: profiles(&tx, None)?,
        routes: choices(&tx)?,
        tasks: tasks::recent(&tx, None)?,
        live: Default::default(),
        selected: selected.map(|id| id.as_str().to_owned()),
    };
    tx.commit()?;
    drop(lease);
    Ok(snapshot)
}

fn validate_text(text: &str, bytes: usize) -> Result<()> {
    if text.len() > bytes
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(Error::Invalid("invalid or oversized Bot text"));
    }
    Ok(())
}

fn require_bot(sql: &Connection, id: &str) -> Result<ConversationId> {
    let id = ConversationId::parse(id)?;
    sql.query_row(
        "SELECT conversation FROM workspace_bots WHERE conversation=?",
        [&id],
        |r| r.get(0),
    )
    .optional()?
    .ok_or(Error::Missing("Bot not found"))
}

fn profiles(sql: &Connection, id: Option<&ConversationId>) -> Result<Vec<Profile>> {
    let mut stmt = sql.prepare(
        "SELECT conversation, root, name, appearance, hidden FROM workspace_bots
         WHERE ?1 IS NULL OR conversation=?1 ORDER BY conversation LIMIT ?2",
    )?;
    let mut rows = stmt.query(params![id, MAX_PROFILES])?;
    let mut profiles = Vec::new();
    while let Some(row) = rows.next()? {
        let (shape, tone) = serde_json::from_str(&row.get::<_, String>(3)?)?;
        profiles.push(Profile {
            id: row.get::<_, ConversationId>(0)?.as_str().to_owned(),
            root: PathBuf::from(row.get::<_, String>(1)?),
            name: row.get(2)?,
            shape,
            tone,
            hidden: row.get(4)?,
        });
    }
    Ok(profiles)
}
