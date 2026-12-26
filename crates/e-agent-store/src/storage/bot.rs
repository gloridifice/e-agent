//! Local project coordinators. Bot edits do not take over a conversation's live lease.
mod project;
mod prompts;
pub(super) mod results;
mod tasks;

use super::*;
use e_runtime::{
    bot::{Choice, Fact, Profile, Request, Snapshot},
    shared_session::Route,
};
use project::Project;
use rusqlite::{Connection, Transaction, TransactionBehavior};

// Leave room in one local frame for escaped paths, routes, recent tasks and one full memory.
const MAX_PROFILES: i64 = 96;
const MAX_FACTS: u16 = 200;
const MAX_CHOICES: usize = 64;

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
    let mut query = String::new();
    let mut limit = MAX_FACTS;
    let mut lease = None;
    let selected = match request {
        Request::List => None,
        Request::Create { .. } => {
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
                project.insert(&tx, &id)?;
                Some(id)
            }
        }
        Request::Routes { routes } => {
            validate_choices(&routes)?;
            tx.execute(
                "INSERT INTO bot_routes VALUES(1, ?) ON CONFLICT(singleton) DO UPDATE SET choices=excluded.choices",
                [serde_json::to_string(&routes)?],
            )?;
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
        Request::Remember { id, text, pinned } => {
            let id = require_bot(&tx, &id)?;
            validate_fact(&text)?;
            let count: i64 =
                tx.query_row("SELECT count(*) FROM bot_facts WHERE owner=?", [&id], |r| {
                    r.get(0)
                })?;
            if count >= i64::from(MAX_FACTS) {
                return Err(Error::Limit("Bot memory is full"));
            }
            tx.execute(
                "INSERT INTO bot_facts(id,owner,body,pinned) VALUES(?,?,?,?)",
                params![RecordId::random()?, id, text, pinned],
            )?;
            Some(id)
        }
        Request::Update { id, fact } => {
            let id = require_bot(&tx, &id)?;
            validate_fact(&fact.text)?;
            if tx.execute(
                "UPDATE bot_facts SET body=?, pinned=? WHERE owner=? AND id=?",
                params![fact.text, fact.pinned, id, RecordId::parse(&fact.id)?],
            )? != 1
            {
                return Err(Error::Missing("Bot memory not found"));
            }
            Some(id)
        }
        Request::Forget { id, fact_id } => {
            let id = require_bot(&tx, &id)?;
            if tx.execute(
                "DELETE FROM bot_facts WHERE owner=? AND id=?",
                params![id, RecordId::parse(&fact_id)?],
            )? != 1
            {
                return Err(Error::Missing("Bot memory not found"));
            }
            Some(id)
        }
        Request::Recall {
            id,
            query: search,
            limit: requested,
        } => {
            validate_text(&search, 1024)?;
            query = search;
            limit = requested.min(MAX_FACTS);
            Some(require_bot(&tx, &id)?)
        }
    };
    let facts = if let Some(id) = &selected {
        tx.prepare(
            "SELECT id,body,pinned FROM bot_facts WHERE owner=? AND instr(body,?)>0
             ORDER BY pinned DESC, seq DESC LIMIT ?",
        )?
        .query_map(params![id, query, limit], |r| {
            Ok(Fact {
                id: r.get::<_, RecordId>(0)?.as_str().into(),
                text: r.get(1)?,
                pinned: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?
    } else {
        vec![]
    };
    let snapshot = Snapshot {
        profiles: profiles(&tx, None)?,
        routes: choices(&tx)?,
        tasks: tasks::recent(&tx, None)?,
        live: Default::default(),
        selected: selected.map(|id| id.as_str().to_owned()),
        facts,
    };
    tx.commit()?;
    drop(lease);
    Ok(snapshot)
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

fn choices(sql: &Connection) -> Result<Vec<Choice>> {
    let raw: Option<String> = sql
        .query_row(
            "SELECT choices FROM bot_routes WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let Some(raw) = raw else { return Ok(vec![]) };
    let choices: Vec<Choice> = serde_json::from_str(&raw)?;
    validate_choices(&choices)?;
    Ok(choices)
}

fn validate_choices(choices: &[Choice]) -> Result<()> {
    if choices.len() > MAX_CHOICES {
        return Err(Error::Limit("too many Bot routes"));
    }
    for (i, choice) in choices.iter().enumerate() {
        validate_route(&choice.route)?;
        validate_text(&choice.note, 1024)?;
        if choices[..i].iter().any(|other| other.route == choice.route) {
            return Err(Error::Invalid("duplicate Bot route"));
        }
    }
    Ok(())
}

fn validate_route(route: &Route) -> Result<()> {
    let valid = |part: &str| {
        !part.is_empty()
            && part.len() <= 256
            && !part.starts_with('-')
            && !part.chars().any(|c| c.is_whitespace() || c.is_control())
    };
    if !matches!(route.backend, BackendId::Pi | BackendId::Codex)
        || !route.model.as_ref().is_some_and(|model| {
            valid(&model.provider)
                && valid(&model.model)
                && model.reasoning_effort.as_deref().is_none_or(valid)
        })
    {
        return Err(Error::Invalid("invalid Bot assignment route"));
    }
    Ok(())
}

fn validate_fact(text: &str) -> Result<()> {
    validate_text(text, 1024)?;
    if text.trim().is_empty() {
        return Err(Error::Invalid("empty Bot memory"));
    }
    Ok(())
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
