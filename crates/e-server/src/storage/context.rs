mod checkpoint;
#[cfg(test)]
mod tests;

pub(crate) use checkpoint::{Checkpoint, CompactionSource, MAX_SUMMARY_BYTES};

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{BindingId, Conversation, Error, RecordId, Result, Watermark};

const PAGE: u32 = 32;
const READ_BYTES: usize = 8 * 1024;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    User,
    Assistant,
    ToolSummary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Field {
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
    kind: Option<Kind>,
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
    pub(crate) id: RecordId,
    pub(crate) field: Option<Field>,
    pub(crate) offset: Option<usize>,
    pub(crate) bytes: Option<usize>,
    pub(crate) grant: Option<String>,
}

impl Field {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Arguments => "arguments",
            Self::Result => "result",
            Self::All => "all",
        }
    }
}

pub(crate) fn history_page(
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

pub(crate) struct SnapshotField {
    pub record: Entry,
    pub snapshot: e_runtime::tool_snapshot::ToolSnapshot,
}

#[derive(Serialize)]
pub(crate) struct Entry {
    pub id: RecordId,
    pub sequence: u64,
    agent: String,
    pub(crate) kind: String,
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
pub(crate) struct ContextRecord {
    #[serde(flatten)]
    pub entry: Entry,
    #[serde(rename = "text")]
    pub(crate) body: String,
}

const SOURCE: &str = "WITH history AS NOT MATERIALIZED (
    SELECT r.seq, r.id, b.agent_instance AS agent, json_extract(r.body, '$.kind') AS kind,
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

impl Conversation {
    pub(crate) async fn context_records(
        &self,
        after: Watermark,
        through: Watermark,
    ) -> Result<Vec<ContextRecord>> {
        self.request(move |db, id| {
            let mut query = db.sql.prepare(&format!(
                "{SOURCE}
                SELECT seq,id,agent,kind,tool,status,text,NULL AS operation,NULL AS shell FROM history
                WHERE seq > ?2 AND seq <= ?3 ORDER BY seq LIMIT ?4"
            ))?;
            let records = query
                .query_map(params![id, after.0, through.0, PAGE], |row| {
                    Ok(ContextRecord {
                        entry: entry(row)?,
                        body: row.get(6)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(records)
        })
        .await
    }

    pub(crate) async fn agent_history_search(
        &self,
        binding: BindingId,
        search: Search,
    ) -> Result<Value> {
        self.request(move |db, id| {
            let current = current_history(&db.sql, id, &binding)?;
            let through = sequence(search.through)?.unwrap_or(current.0);
            let after = sequence(search.after)?.unwrap_or(0);
            let before = sequence(search.before)?;
            let limit = search.limit.unwrap_or(20);
            if through > current.0 || !(1..=PAGE).contains(&limit)
                || search.shell.as_deref().is_some_and(|s| !e_runtime::tool_observation::safe_shell(s))
                || [&search.keyword, &search.tool, &search.status, &search.agent].into_iter()
                    .flatten().any(|text| text.is_empty() || text.len() > 512)
            {
                return Err(Error::Invalid("invalid history search bound or filter"));
            }
            let descending = !matches!(search.order, Some(Order::Asc));
            let order = if descending { "DESC" } else { "ASC" };
            let kind = search.kind.map(|k| match k { Kind::User => "user", Kind::Assistant => "assistant", Kind::ToolSummary => "tool_summary" });
            let mut query = db.sql.prepare(&format!("{SOURCE}
                SELECT seq,id,agent,kind,tool,status,operation,shell FROM history
                 WHERE seq > ?2 AND seq <= ?3 AND (?4 IS NULL OR seq < ?4)
                   AND (?5 IS NULL OR kind = ?5) AND (?6 IS NULL OR tool = ?6 COLLATE NOCASE)
                   AND (?7 IS NULL OR status = ?7 COLLATE NOCASE) AND (?8 IS NULL OR agent = ?8 COLLATE NOCASE)
                   AND (?9 IS NULL OR instr(lower(text), lower(?9)) > 0)
                   AND (?10 IS NULL OR operation = ?10) AND (?11 IS NULL OR shell = ?11)
                 ORDER BY seq {order} LIMIT ?12"))?;
            let mut results = query.query_map(params![id, after, through, before, kind, search.tool, search.status, search.agent, search.keyword, search.operation.map(|op|op.key()), search.shell, limit + 1], entry)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let next = if results.len() > limit as usize {
                results.pop();
                let seq = results.last().expect("positive limit").sequence;
                Some(if descending { json!({"through": through, "before": seq, "after": search.after}) }
                    else { json!({"through": through, "after": seq, "before": search.before}) })
            } else { None };
            Ok(json!({"through": through, "records": results, "next": next}))
        }).await
    }

    pub(crate) async fn history_snapshot(
        &self,
        binding: BindingId,
        record: RecordId,
        field: Field,
    ) -> Result<Option<SnapshotField>> {
        self.request(move |db, id| {
            current_history(&db.sql, id, &binding)?;
            let mut query = db.sql.prepare(&format!("{SOURCE} SELECT seq,id,agent,kind,tool,status,preview,operation,shell FROM history WHERE id = ?2 AND kind = 'tool_summary'"))?;
            let (record, preview) = query.query_row(params![id, record], |row| Ok((entry(row)?, row.get::<_, Option<String>>(6)?)))
                .optional()?.ok_or(Error::Missing("Tool history record unavailable in this conversation"))?;
            let Some(mut snapshot) = snapshot(preview.as_deref(), id) else { return Ok(None) };
            match field {
                Field::Arguments if snapshot.call.is_some() || snapshot.raw_call.is_some() => snapshot.result = None,
                Field::Result if snapshot.result.is_some() => {
                    snapshot.call = None;
                    snapshot.raw_call = None;
                }
                _ => return Ok(None),
            }
            Ok(Some(SnapshotField { record, snapshot }))
        }).await
    }

    pub(crate) async fn agent_history_read(&self, binding: BindingId, read: Read) -> Result<Value> {
        self.request(move |db, id| {
            current_history(&db.sql, id, &binding)?;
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
            let mut response = json!({"record": entry});
            if matches!(field, Field::Message | Field::All) {
                response["message"] = history_page(&text, read.offset.unwrap_or(0), read.bytes)?.0;
            }
            if !matches!(field, Field::Message) {
                let snapshot = snapshot(preview.as_deref(), id);
                let status = |linked| if linked { "permission_required" } else { "unavailable" };
                if matches!(field, Field::Arguments | Field::All) {
                    response["arguments"] = json!({"status": status(snapshot.as_ref().is_some_and(|s| s.call.is_some() || s.raw_call.is_some()))});
                }
                if matches!(field, Field::Result | Field::All) {
                    response["result"] = json!({"status": status(snapshot.as_ref().is_some_and(|s| s.result.is_some()))});
                }
            }
            Ok(response)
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
