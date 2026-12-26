mod timing;

use e_runtime::usage_stats::{Call, Cursor, Detail, Entry, Page, Query, Scope, Session, Turn};
use rusqlite::{params, Connection, OptionalExtension, Row};

use std::collections::{hash_map, HashMap};

use super::{
    access,
    db::{display_title, Database},
    ConversationId, Error, OperationId, Result, Store, DEFAULT_CONVERSATION_TITLE,
};

const SUMMARY_PAGE: usize = 48;
const DETAIL_PAGE: usize = 12;

impl Store {
    pub async fn usage_statistics(&self, query: Query) -> Result<Page> {
        let root = self.root.clone();
        access::blocking(move || {
            let (mut db, _) = Database::open_read_only(Some(root))?;
            read(&mut db.sql, query)
        })
        .await
    }
}

pub(super) fn insert(
    sql: &Connection,
    id: &ConversationId,
    operation: &OperationId,
    turn: Turn,
    calls: Vec<Call>,
) -> Result<()> {
    let summary = serde_json::to_string(&turn)?;
    let calls = serde_json::to_string(&calls)?;
    sql.execute(
        "INSERT INTO conversation_usage (conversation, binding, run, started_ms, project, summary, calls)
         SELECT d.conversation, d.binding, d.run, ?, coalesce(c.project_root, c.workspace), ?, ?
         FROM deliveries d JOIN conversations c ON c.id = d.conversation
         WHERE c.id = ? AND d.operation = ? AND c.deleted = 0 AND c.delegated_task IS NULL
         ON CONFLICT(conversation, binding, run) DO NOTHING",
        params![turn.started_ms, summary, calls, id, operation],
    )?;
    Ok(())
}

fn session(row: &Row<'_>, start: usize) -> rusqlite::Result<Session> {
    Ok(Session {
        id: row.get(start)?,
        title: row.get(start + 1)?,
        project: row.get(start + 2)?,
    })
}

fn statistics_title(sql: &Connection, session: &Session) -> Result<String> {
    let title = display_title(sql, &session.id, &session.title)?;
    let title = if title.is_empty() {
        DEFAULT_CONVERSATION_TITLE
    } else {
        &title
    };
    Ok(title.chars().take(256).collect())
}

fn read(sql: &mut Connection, query: Query) -> Result<Page> {
    let tx = sql.transaction()?;
    let newest = tx.query_row(
        "SELECT coalesce((SELECT seq FROM sqlite_sequence WHERE name = 'conversation_usage'), 0)",
        [],
        |row| row.get::<_, i64>(0),
    )?;
    let Cursor { after, through } = query.cursor.unwrap_or(Cursor {
        after: 0,
        through: newest,
    });
    if after < 0 || through < after || through > newest {
        return Err(Error::Invalid("Invalid usage statistics cursor"));
    }
    let mut page = Page {
        session: None,
        entries: Vec::new(),
        next: None,
    };
    match query.scope {
        Scope::Range { since_ms, until_ms } => {
            if since_ms < 0 || until_ms <= since_ms || until_ms - since_ms > 370 * 86_400_000 {
                return Err(Error::Invalid("Invalid usage statistics date range"));
            }
            let mut statement = tx.prepare(
                "SELECT u.seq, c.id, c.title, u.project, u.summary
                 FROM conversation_usage u JOIN recoverable_conversations c ON c.id = u.conversation
                 WHERE c.delegated_task IS NULL AND u.seq > ? AND u.seq <= ? AND u.started_ms >= ? AND u.started_ms < ?
                 ORDER BY u.seq LIMIT ?",
            )?;
            let mut rows = statement.query(params![
                after,
                through,
                since_ms,
                until_ms,
                SUMMARY_PAGE as i64 + 1
            ])?;
            let mut titles = HashMap::<String, String>::new();
            while let Some(row) = rows.next()? {
                if page.entries.len() == SUMMARY_PAGE {
                    page.next = page.entries.last().map(|row| Cursor {
                        after: row.id,
                        through,
                    });
                    break;
                }
                let mut session = session(row, 1)?;
                session.title = match titles.entry(session.id.clone()) {
                    hash_map::Entry::Occupied(title) => title.get().clone(),
                    hash_map::Entry::Vacant(slot) => {
                        slot.insert(statistics_title(&tx, &session)?).clone()
                    }
                };
                page.entries.push(Entry {
                    id: row.get(0)?,
                    session,
                    turn: serde_json::from_str(&row.get::<_, String>(4)?)?,
                    detail: None,
                });
            }
        }
        Scope::Conversation(id) => {
            let id = ConversationId::parse(&id)?;
            let mut overview = tx.query_row(
                "SELECT id, title, coalesce(project_root, workspace) FROM recoverable_conversations
                 WHERE id = ? AND delegated_task IS NULL",
                [&id], |row| session(row, 0),
            ).optional()?.ok_or(Error::Missing("Conversation not found"))?;
            overview.title = statistics_title(&tx, &overview)?;
            let mut statement = tx.prepare(
                "SELECT u.seq, u.project, u.summary, u.calls,
                    (SELECT substr(json_extract(r.body, '$.text'), 1, 100) FROM records r
                     WHERE r.conversation = u.conversation AND r.binding = u.binding AND r.run = u.run
                       AND json_extract(r.body, '$.kind') = 'user' ORDER BY r.seq LIMIT 1)
                 FROM conversation_usage u WHERE u.conversation = ? AND u.seq > ? AND u.seq <= ?
                 ORDER BY u.seq LIMIT ?",
            )?;
            let mut rows = statement.query(params![id, after, through, DETAIL_PAGE as i64 + 1])?;
            while let Some(row) = rows.next()? {
                if page.entries.len() == DETAIL_PAGE {
                    page.next = page.entries.last().map(|row| Cursor {
                        after: row.id,
                        through,
                    });
                    break;
                }
                let mut session = overview.clone();
                session.project = row.get(1)?;
                let excerpt = row.get::<_, Option<String>>(4)?.and_then(|text| {
                    let first = text.lines().next()?.trim();
                    (!first.is_empty() && first != "Attachments:").then(|| first.to_owned())
                });
                let turn = serde_json::from_str(&row.get::<_, String>(2)?)?;
                let calls = serde_json::from_str(&row.get::<_, String>(3)?)?;
                page.entries.push(Entry {
                    id: row.get(0)?,
                    session,
                    turn,
                    detail: Some(Detail { excerpt, calls }),
                });
            }
            page.session = Some(overview);
        }
    }
    Ok(page)
}
