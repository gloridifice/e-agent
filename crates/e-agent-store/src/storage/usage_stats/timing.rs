//! Read existing measurements without opening tool payloads or persisting display state.
use super::super::{ConversationId, Inspection, Result};
use e_runtime::{
    shared_session::{ToolFacts, ToolStatus},
    tool_observation::Operation,
    usage_stats::{Call, CallKind},
};
use rusqlite::{params, Connection, OptionalExtension};
use std::{collections::BTreeMap, time::Duration};

impl Inspection {
    /// Return the tool records for the turn containing this history sequence.
    /// An unknown measurement is distinct from a zero-length observation.
    pub async fn tool_durations(
        &self,
        conversation: &str,
        sequence: u64,
    ) -> Result<BTreeMap<u64, Option<Duration>>> {
        let id = ConversationId::parse(conversation)?;
        self.read(move |db, version| {
            if version < 24 {
                return Ok(BTreeMap::new());
            }
            read(&db.sql, &id, sequence)
        })
        .await
    }
}

fn read(
    sql: &Connection,
    id: &ConversationId,
    sequence: u64,
) -> Result<BTreeMap<u64, Option<Duration>>> {
    let Ok(sequence) = i64::try_from(sequence) else {
        return Ok(BTreeMap::new());
    };
    let run = sql
        .query_row(
            "SELECT r.binding, r.run, u.calls FROM records r
         LEFT JOIN conversation_usage u USING(conversation,binding,run)
         WHERE r.conversation = ? AND r.seq = ? AND r.run IS NOT NULL AND r.tool_facts IS NOT NULL",
            params![id, sequence],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((binding, run, calls)) = run else {
        return Ok(BTreeMap::new());
    };
    // Seek around the requested row using the chronological index. Leave a turn
    // crossing either edge unassigned rather than pairing a partial list.
    let mut query = sql.prepare(
        "WITH older AS (SELECT seq,binding,run,tool_facts FROM records
           WHERE conversation=?1 AND seq<=?2 ORDER BY seq DESC LIMIT 256),
         newer AS (SELECT seq,binding,run,tool_facts FROM records
           WHERE conversation=?1 AND seq>?2 ORDER BY seq LIMIT 256)
         SELECT seq,tool_facts FROM (SELECT * FROM older UNION ALL SELECT * FROM newer)
         WHERE binding=?3 AND run=?4 AND tool_facts IS NOT NULL ORDER BY seq",
    )?;
    let records = query
        .query_map(params![id, sequence, binding, run], |r| {
            let facts = serde_json::from_str::<ToolFacts>(&r.get::<_, String>(1)?)
                .ok()
                .filter(ToolFacts::valid);
            Ok((r.get::<_, i64>(0)? as u64, facts))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let durations = calls
        .and_then(|json| serde_json::from_str(&json).ok())
        .and_then(|calls| align(&records, calls));
    Ok(records
        .into_iter()
        .enumerate()
        .map(|(i, (seq, _))| (seq, durations.as_ref().map(|d| d[i])))
        .collect())
}

// Records settle in completion order. Usage observations are in start order,
// and have no persistent call ID. Refuse ambiguous or incomplete pairings.
fn align(records: &[(u64, Option<ToolFacts>)], calls: Vec<Call>) -> Option<Vec<Duration>> {
    let mut tools = Vec::new();
    for call in calls {
        if let CallKind::Tool { name } = call.kind {
            let [start, end] = call.interval?;
            tools.push((
                end,
                Duration::from_millis(end.checked_sub(start)?),
                name,
                call.outcome,
            ));
        }
    }
    if tools.len() != records.len() {
        return None;
    }
    tools.sort_unstable_by_key(|t| t.0);
    if tools.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return None;
    }
    records
        .iter()
        .zip(tools)
        .map(|((_, facts), (_, duration, name, outcome))| {
            let facts = facts.as_ref()?;
            let compatible = match facts.operation? {
                Operation::Command => name == "Command",
                Operation::Read => matches!(name.as_str(), "Read" | "View" | "Skill"),
                Operation::Write => name == "Write",
                Operation::Edit => name == "Edit",
                Operation::Search | Operation::List => name == "Search",
                Operation::Custom => true,
            };
            (compatible
                && facts.status == outcome
                && matches!(
                    outcome,
                    ToolStatus::Completed | ToolStatus::Failed | ToolStatus::Cancelled
                ))
            .then_some(duration)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(start: u64, end: u64) -> Call {
        Call {
            kind: CallKind::Tool {
                name: "Command".into(),
            },
            interval: Some([start, end]),
            outcome: ToolStatus::Completed,
        }
    }

    #[test]
    fn restores_by_completion_across_pages_and_rejects_ambiguous_runs() -> Result<()> {
        let sql = Connection::open_in_memory()?;
        sql.execute_batch("CREATE TABLE records(seq INTEGER PRIMARY KEY, conversation TEXT, binding TEXT, run TEXT, tool_facts TEXT);
        CREATE TABLE conversation_usage(conversation TEXT, binding TEXT, run TEXT, calls TEXT);")?;
        let id = ConversationId::random()?;
        let facts = ToolFacts {
            operation: Some(Operation::Command),
            kind: e_runtime::shared_session::ToolKind::Command,
            status: ToolStatus::Completed,
            ..Default::default()
        };
        for (seq, run) in [(10, "a"), (13, "b"), (15, "a")] {
            sql.execute(
                "INSERT INTO records VALUES (?,?, 'bind', ?, ?)",
                params![seq, id, run, serde_json::to_string(&facts)?],
            )?;
        }
        let calls = [command(0, 5000), command(100, 3100)];
        sql.execute(
            "INSERT INTO conversation_usage VALUES (?, 'bind', 'a', ?)",
            params![id, serde_json::to_string(&calls)?],
        )?;
        let expected = BTreeMap::from([
            (10, Some(Duration::from_secs(3))),
            (15, Some(Duration::from_secs(5))),
        ]);
        assert_eq!(read(&sql, &id, 15)?, expected);
        assert_eq!(read(&sql, &id, 10)?, expected);
        assert_eq!(read(&sql, &id, 13)?[&13], None);
        assert!(read(&sql, &ConversationId::random()?, 10)?.is_empty());
        let rows = [(10, Some(facts.clone())), (15, Some(facts))];
        assert_eq!(align(&rows, vec![command(0, 2), command(1, 2)]), None);
        assert_eq!(align(&rows, vec![command(0, 1)]), None);
        assert_eq!(align(&rows, vec![command(3, 1), command(4, 5)]), None);
        Ok(())
    }
}
