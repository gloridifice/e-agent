mod checkpoint;
#[cfg(test)]
mod tests;

pub use checkpoint::{Checkpoint, CompactionSource, TurnCoverage, MAX_SUMMARY_BYTES};

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{
    BindingId, Conversation, ConversationId, Error, Inspection, RecordId, Result, Store, Watermark,
};

const PAGE: u32 = 32;
const READ_BYTES: usize = 8 * 1024;

pub use e_runtime::{ContextKind, ContextMessage};

#[derive(Clone, Copy, Debug)]
pub enum ContextRange {
    All,
    /// Exclusive lower bound and inclusive upper bound.
    SequenceRange {
        after: u64,
        through: u64,
    },
    RecentMessages(u32),
    RecentTurns(u32),
}

pub struct ContextQuery {
    pub kinds: Vec<ContextKind>,
    pub range: ContextRange,
    /// Unicode scalar values, spent from newest to oldest.
    pub character_budget: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Message,
    Arguments,
    Result,
    All,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Order {
    Asc,
    Desc,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    keyword: Option<String>,
    kind: Option<ContextKind>,
    tool: Option<String>,
    operation: Option<e_runtime::tool_observation::Operation>,
    shell: Option<String>,
    status: Option<String>,
    agent: Option<String>,
    before: Option<u64>,
    after: Option<u64>,
    through: Option<u64>,
    order: Option<Order>,
    limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Read {
    pub id: RecordId,
    pub field: Option<Field>,
    pub offset: Option<usize>,
    pub bytes: Option<usize>,
    pub grant: Option<String>,
}

impl Field {
    pub fn name(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Arguments => "arguments",
            Self::Result => "result",
            Self::All => "all",
        }
    }
}

pub fn history_page(
    text: &str,
    offset: usize,
    bytes: Option<usize>,
) -> Result<(Value, Option<usize>)> {
    let bytes = bytes.unwrap_or(READ_BYTES);
    if offset > text.len() || !text.is_char_boundary(offset) || !(4..=READ_BYTES).contains(&bytes) {
        return Err(Error::Invalid(
            "invalid history page size or UTF-8 byte offset",
        ));
    }
    let end = text.floor_char_boundary(offset.saturating_add(bytes).min(text.len()));
    let next = (end < text.len()).then_some(end);
    Ok((
        json!({"text": &text[offset..end], "offset": offset, "total_bytes": text.len(), "next_offset": next}),
        next,
    ))
}

pub struct SnapshotField {
    pub record: Entry,
    pub snapshot: e_runtime::tool_snapshot::ToolSnapshot,
}

#[derive(Serialize)]
pub struct Entry {
    pub id: RecordId,
    pub sequence: u64,
    agent: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    operation: Option<e_runtime::tool_observation::Operation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shell: Option<String>,
}

#[derive(Serialize)]
pub struct ContextRecord {
    #[serde(flatten)]
    pub entry: Entry,
    #[serde(rename = "text")]
    pub body: String,
}

pub(super) const SOURCE: &str = "WITH history AS NOT MATERIALIZED (
    SELECT r.seq, r.id, r.binding, b.agent_instance AS agent, json_extract(r.body, '$.kind') AS kind,
           json_extract(r.body, '$.tool') AS tool,
           CASE WHEN json_valid(r.tool_facts) THEN json_extract(r.tool_facts, '$.status')
                WHEN r.tool_facts IS NULL THEN CASE
                    WHEN json_extract(r.body, '$.summary') = 'Completed' OR json_extract(r.body, '$.summary') GLOB '* · Completed' THEN 'completed'
                    WHEN json_extract(r.body, '$.summary') = 'Failed' OR json_extract(r.body, '$.summary') GLOB '* · Failed' THEN 'failed'
                    WHEN json_extract(r.body, '$.summary') = 'Cancelled' OR json_extract(r.body, '$.summary') GLOB '* · Cancelled' THEN 'cancelled'
                    WHEN json_extract(r.body, '$.summary') = 'Started' THEN 'started' END
           END AS status,
           CASE WHEN json_valid(r.tool_facts) THEN json_extract(r.tool_facts, '$.operation') END AS operation,
           CASE WHEN json_valid(r.tool_facts) THEN json_extract(r.tool_facts, '$.shell') END AS shell,
           coalesce(r.context_text, json_extract(r.body, '$.text'), json_extract(r.body, '$.summary')) AS text,
           r.tool_preview AS preview
      FROM records AS r JOIN bindings AS b ON b.conversation = r.conversation AND b.id = r.binding
     WHERE r.conversation = ?1 AND r.context_excluded = 0 AND json_extract(r.body, '$.kind') IN ('user', 'assistant', 'tool_summary')
)";

fn entry(row: &Row<'_>) -> rusqlite::Result<Entry> {
    use e_runtime::tool_observation::{safe_shell, Operation};
    let operation = row
        .get::<_, String>("operation")
        .ok()
        .and_then(|op| serde_json::from_value(Value::String(op)).ok());
    let shell = row
        .get::<_, String>("shell")
        .ok()
        .filter(|s| operation == Some(Operation::Command) && safe_shell(s));
    Ok(Entry {
        operation,
        shell,
        sequence: row.get::<_, i64>(0)?.cast_unsigned(),
        id: row.get(1)?,
        agent: row.get(2)?,
        kind: row.get(3)?,
        tool: row.get(4)?,
        status: row.get(5)?,
    })
}

fn sequence(value: Option<u64>) -> Result<Option<i64>> {
    value
        .map(i64::try_from)
        .transpose()
        .map_err(|_| Error::Invalid("invalid history sequence"))
}

const FILTER: &str = "seq > ?2 AND seq <= ?3 AND kind IN (?4, ?5, ?6)";

struct Selection {
    after: i64,
    through: i64,
    kinds: [Option<&'static str>; 3],
    limit: i64,
    newest_first: bool,
}

impl Selection {
    fn new(range: ContextRange, kinds: &[ContextKind]) -> Result<Self> {
        let mut selection = Self {
            after: 0,
            through: i64::MAX,
            kinds: ContextKind::ALL.map(|kind| kinds.contains(&kind).then(|| kind.name())),
            limit: -1,
            newest_first: true,
        };
        match range {
            ContextRange::All => {}
            ContextRange::SequenceRange { after, through } if after <= through => {
                selection.after = sequence(Some(after))?.unwrap_or_default();
                selection.through = sequence(Some(through))?.unwrap_or_default();
            }
            ContextRange::RecentMessages(count) if count > 0 => selection.limit = i64::from(count),
            ContextRange::RecentTurns(count) if count > 0 => {}
            _ => return Err(Error::Invalid("invalid context selection range")),
        }
        Ok(selection)
    }

    fn prepare<'a>(
        &self,
        sql: &'a rusqlite::Connection,
        projection: &str,
    ) -> Result<rusqlite::Statement<'a>> {
        let order = if self.newest_first { "DESC" } else { "ASC" };
        Ok(sql.prepare(&format!(
            "{SOURCE} SELECT {projection} FROM history
            WHERE {FILTER} ORDER BY seq {order} LIMIT ?7"
        ))?)
    }

    fn parameters<'a>(&'a self, id: &'a ConversationId) -> [&'a dyn rusqlite::ToSql; 7] {
        [
            id,
            &self.after,
            &self.through,
            &self.kinds[0],
            &self.kinds[1],
            &self.kinds[2],
            &self.limit,
        ]
    }

    fn recent_turns(
        &mut self,
        sql: &rusqlite::Connection,
        id: &ConversationId,
        count: u32,
    ) -> Result<()> {
        let last_end = sql.query_row("SELECT coalesce(max(through_seq), 0) FROM conversation_turn_ends WHERE conversation = ?", [id], |r| r.get(0))?;
        self.after = last_end;
        self.limit = 1;
        let active = self.prepare(sql, "seq")?.exists(self.parameters(id))?;
        self.limit = -1;
        self.after = sql
            .query_row(
                "SELECT through_seq FROM conversation_turn_ends WHERE conversation = ?1
             ORDER BY through_seq DESC LIMIT 1 OFFSET ?2",
                params![id, count - u32::from(active)],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        Ok(())
    }
}

impl Inspection {
    /// Select original finalized context without opening a conversation lease.
    pub async fn select_context(
        &self,
        id: ConversationId,
        query: ContextQuery,
    ) -> Result<Vec<ContextMessage>> {
        let mut selection = Selection::new(query.range, &query.kinds)?;
        if query.character_budget == Some(0) {
            return Err(Error::Invalid("context character budget must be positive"));
        }
        if query.kinds.is_empty() {
            return Ok(Vec::new());
        }
        self.read(move |db, version| {
            // Older stores cannot prove these exclusions and turn boundaries without migration.
            if version < 20 {
                return Ok(Vec::new());
            }
            let tx = db.sql.unchecked_transaction()?;
            if !tx.query_row("SELECT EXISTS (SELECT 1 FROM conversations WHERE id = ? AND deleted = 0 AND saved = 1)", [&id], |r| r.get::<_, bool>(0))? {
                return Ok(Vec::new());
            }
            if let ContextRange::RecentTurns(count) = query.range {
                selection.recent_turns(&tx, &id, count)?;
            }
            let mut statement = selection.prepare(&tx, "kind, text")?;
            let mut rows = statement.query(selection.parameters(&id))?;
            let mut messages = Vec::new();
            let mut remaining = query.character_budget.unwrap_or(usize::MAX);
            while remaining > 0 {
                let Some(row) = rows.next()? else { break };
                let name: String = row.get(0)?;
                let kind = ContextKind::ALL.into_iter().find(|kind| kind.name() == name)
                    .ok_or(Error::Invalid("invalid context record kind"))?;
                let text: String = row.get(1)?;
                let text = if kind == ContextKind::User {
                    e_runtime::reply_citations::provider_text(&text).into_owned()
                } else {
                    text
                };
                let start = if query.character_budget.is_some() {
                    let mut chars = text.char_indices().rev();
                    remaining -= chars.by_ref().take(remaining).count();
                    chars.next().map_or(0, |(offset, ch)| offset + ch.len_utf8())
                } else {
                    0
                };
                messages.push(ContextMessage { kind, text: if start == 0 { text } else { text[start..].to_owned() } });
            }
            messages.reverse();
            Ok(messages)
        }).await
    }
}

impl Store {
    pub async fn select_context(
        &self,
        id: ConversationId,
        query: ContextQuery,
    ) -> Result<Vec<ContextMessage>> {
        self.inspection().select_context(id, query).await
    }
}

impl Conversation {
    pub async fn context_records(
        &self,
        after: Watermark,
        through: Watermark,
    ) -> Result<Vec<ContextRecord>> {
        self.request(move |db, id| {
            let selection = Selection {
                after: after.0,
                through: through.0,
                kinds: ContextKind::ALL.map(|kind| Some(kind.name())),
                limit: i64::from(PAGE),
                newest_first: false,
            };
            let mut query = selection.prepare(
                &db.sql,
                "seq,id,agent,kind,tool,status,text,NULL AS operation,NULL AS shell",
            )?;
            let records = query
                .query_map(selection.parameters(id), |row| {
                    let entry = entry(row)?;
                    let body: String = row.get(6)?;
                    let body = if entry.kind == "user" {
                        e_runtime::reply_citations::provider_text(&body).into_owned()
                    } else {
                        body
                    };
                    Ok(ContextRecord { entry, body })
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(records)
        })
        .await
    }

    pub async fn agent_history_search(&self, binding: BindingId, search: Search) -> Result<Value> {
        self.request(move |db, id| {
            let current = current_history(&db.sql, id, &binding)?;
            query_agent_history_search(db, id, search, current)
        })
        .await
    }

    pub async fn history_snapshot(
        &self,
        binding: BindingId,
        record: RecordId,
        field: Field,
    ) -> Result<Option<SnapshotField>> {
        self.request(move |db, id| {
            current_history(&db.sql, id, &binding)?;
            query_history_snapshot(db, id, record, field)
        })
        .await
    }

    pub async fn agent_history_read(&self, binding: BindingId, read: Read) -> Result<Value> {
        self.request(move |db, id| {
            current_history(&db.sql, id, &binding)?;
            query_agent_history_read(db, id, read)
        })
        .await
    }
}

fn snapshot(
    preview: Option<&str>,
    id: &super::ConversationId,
) -> Option<e_runtime::tool_snapshot::ToolSnapshot> {
    let (_, snapshot) =
        serde_json::from_str::<(String, e_runtime::tool_snapshot::ToolSnapshot)>(preview?).ok()?;
    (snapshot.conversation == id.as_str()).then_some(snapshot)
}

fn current_history(
    sql: &rusqlite::Connection,
    id: &super::ConversationId,
    binding: &BindingId,
) -> Result<Watermark> {
    let found = sql
        .query_row(
            "SELECT (SELECT coalesce(max(seq), 0) FROM records WHERE conversation = ?1)
        FROM conversations WHERE id = ?1 AND deleted = 0 AND active_binding = ?2",
            params![id, binding],
            |row| row.get(0),
        )
        .optional()?;
    found
        .map(Watermark)
        .ok_or(Error::Conflict("history binding is no longer active"))
}

pub(super) fn query_agent_history_search(
    db: &super::db::Database,
    id: &ConversationId,
    search: Search,
    current: Watermark,
) -> Result<Value> {
    let through = sequence(search.through)?.unwrap_or(current.0);
    let after = sequence(search.after)?.unwrap_or(0);
    let before = sequence(search.before)?;
    let limit = search.limit.unwrap_or(20);
    if through > current.0
        || !(1..=PAGE).contains(&limit)
        || search
            .shell
            .as_deref()
            .is_some_and(|s| !e_runtime::tool_observation::safe_shell(s))
        || [&search.keyword, &search.tool, &search.status, &search.agent]
            .into_iter()
            .flatten()
            .any(|text| text.is_empty() || text.len() > 512)
    {
        return Err(Error::Invalid("invalid history search bound or filter"));
    }
    let descending = !matches!(search.order, Some(Order::Asc));
    let order = if descending { "DESC" } else { "ASC" };
    let kind = search.kind.map(ContextKind::name);
    let mut query = db.sql.prepare(&format!("{SOURCE}
                SELECT seq,id,agent,kind,tool,status,operation,shell FROM history
                 WHERE seq > ?2 AND seq <= ?3 AND (?4 IS NULL OR seq < ?4)
                   AND (?5 IS NULL OR kind = ?5) AND (?6 IS NULL OR tool = ?6 COLLATE NOCASE)
                   AND (?7 IS NULL OR status = ?7 COLLATE NOCASE) AND (?8 IS NULL OR agent = ?8 COLLATE NOCASE)
                   AND (?9 IS NULL OR instr(lower(text), lower(?9)) > 0)
                   AND (?10 IS NULL OR operation = ?10) AND (?11 IS NULL OR shell = ?11)
                 ORDER BY seq {order} LIMIT ?12"))?;
    let mut results = query
        .query_map(
            params![
                id,
                after,
                through,
                before,
                kind,
                search.tool,
                search.status,
                search.agent,
                search.keyword,
                search.operation.map(|op| op.key()),
                search.shell,
                limit + 1
            ],
            entry,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let next = if results.len() > limit as usize {
        results.pop();
        let seq = results.last().expect("positive limit").sequence;
        Some(if descending {
            json!({"through": through, "before": seq, "after": search.after})
        } else {
            json!({"through": through, "after": seq, "before": search.before})
        })
    } else {
        None
    };
    Ok(json!({"through": through, "records": results, "next": next}))
}

pub(super) fn query_history_snapshot(
    db: &super::db::Database,
    id: &ConversationId,
    record: RecordId,
    field: Field,
) -> Result<Option<SnapshotField>> {
    let mut query = db.sql.prepare(&format!("{SOURCE} SELECT seq,id,agent,kind,tool,status,preview,operation,shell FROM history WHERE id = ?2 AND kind = 'tool_summary'"))?;
    let (record, preview) = query
        .query_row(params![id, record], |row| {
            Ok((entry(row)?, row.get::<_, Option<String>>(6)?))
        })
        .optional()?
        .ok_or(Error::Missing(
            "Tool history record unavailable in this conversation",
        ))?;
    let Some(mut snapshot) = snapshot(preview.as_deref(), id) else {
        return Ok(None);
    };
    match field {
        Field::Arguments if snapshot.call.is_some() || snapshot.raw_call.is_some() => {
            snapshot.result = None
        }
        Field::Result if snapshot.result.is_some() => {
            snapshot.call = None;
            snapshot.raw_call = None;
        }
        _ => return Ok(None),
    }
    Ok(Some(SnapshotField { record, snapshot }))
}

pub(super) fn query_agent_history_read(
    db: &super::db::Database,
    id: &ConversationId,
    read: Read,
) -> Result<Value> {
    let mut query = db.sql.prepare(&format!(
                "{SOURCE}
                SELECT seq,id,agent,kind,tool,status,text,preview,operation,shell FROM history WHERE id = ?2"
            ))?;
    let (entry, text, preview) = query
        .query_row(params![id, read.id], |row| {
            Ok((
                entry(row)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        })
        .optional()?
        .ok_or(Error::Missing(
            "history record unavailable in this conversation",
        ))?;
    let field = read.field.unwrap_or(Field::Message);
    let user = entry.kind == "user";
    let mut response = json!({"record": entry});
    if matches!(field, Field::Message | Field::All) {
        let text = if user {
            e_runtime::reply_citations::provider_text(&text)
        } else {
            std::borrow::Cow::Borrowed(text.as_str())
        };
        response["message"] = history_page(&text, read.offset.unwrap_or(0), read.bytes)?.0;
    }
    if !matches!(field, Field::Message) {
        let snapshot = snapshot(preview.as_deref(), id);
        let status = |linked| {
            if linked {
                "permission_required"
            } else {
                "unavailable"
            }
        };
        if matches!(field, Field::Arguments | Field::All) {
            response["arguments"] = json!({"status": status(snapshot.as_ref().is_some_and(|s| s.call.is_some() || s.raw_call.is_some()))});
        }
        if matches!(field, Field::Result | Field::All) {
            response["result"] =
                json!({"status": status(snapshot.as_ref().is_some_and(|s| s.result.is_some()))});
        }
    }
    Ok(response)
}
