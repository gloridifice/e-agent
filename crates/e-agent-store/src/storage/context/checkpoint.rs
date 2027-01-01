use rusqlite::{params, OptionalExtension, TransactionBehavior::Immediate};

use super::{current_history, BindingId, Conversation, Error, Result, Watermark};
use crate::storage::{ConversationId, DeliveryState, OperationId};

pub const MAX_SUMMARY_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TurnCoverage {
    Incomplete,
    Complete,
    CompleteBoundary,
}

#[derive(Clone)]
pub struct Checkpoint {
    pub covered: Watermark,
    pub summary: String,
}

pub struct CompactionSource {
    pub observed: Watermark,
    pub covered: Watermark,
    pub previous: Option<Checkpoint>,
    retained: Option<String>,
}

fn latest(sql: &rusqlite::Connection, id: &ConversationId) -> Result<Option<Checkpoint>> {
    Ok(sql
        .query_row(
            "SELECT covered, summary FROM conversation_checkpoints WHERE conversation = ?",
            [id],
            |row| {
                Ok(Checkpoint {
                    covered: Watermark(row.get(0)?),
                    summary: row.get(1)?,
                })
            },
        )
        .optional()?)
}

fn source(
    sql: &rusqlite::Connection,
    id: &ConversationId,
    binding: &BindingId,
    retained: Option<&str>,
) -> Result<CompactionSource> {
    let observed = current_history(sql, id, binding)?;
    let unsettled: bool = sql.query_row(
        "SELECT EXISTS (SELECT 1 FROM unresolved_deliveries WHERE conversation = ?)",
        [id],
        |r| r.get(0),
    )?;
    if unsettled {
        return Err(Error::Conflict("Conversation has unsettled deliveries"));
    }
    let previous = latest(sql, id)?;
    let before = if let Some(anchor) = retained {
        let (count, first): (i64, Option<i64>) = sql.query_row(
            "SELECT count(*), min(seq) FROM records WHERE conversation = ?1 AND binding = ?2
             AND native_item = ?3 AND context_excluded = 0 AND json_extract(body, '$.kind') = 'user'",
            params![id, binding, anchor], |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count != 1 {
            return Err(Error::Missing(
                "The first retained native turn has no unique application anchor",
            ));
        }
        first.expect("one retained user")
    } else {
        observed.0
    };
    // Retain the newest entire enclosing run. A steering delivery is not a boundary.
    let covered = sql.query_row(
        "SELECT through_seq FROM conversation_turn_ends WHERE conversation = ?1 AND through_seq < ?2
         AND through_seq < (SELECT max(through_seq) FROM conversation_turn_ends WHERE conversation = ?1)
         ORDER BY through_seq DESC LIMIT 1",
        params![id, before], |r| r.get(0),
    ).optional()?.map(Watermark).filter(|cut| {
        *cut > previous.as_ref().map_or(Watermark::default(), |cp| cp.covered)
    }).ok_or(Error::Missing("No new verified prefix with a complete recent turn to retain"))?;
    if retained.is_some() && sql.query_row(
        "SELECT EXISTS (SELECT 1 FROM records WHERE conversation = ?1 AND seq > ?2 AND seq < ?3
         AND context_excluded = 0 AND json_extract(body, '$.kind') IN ('user', 'assistant', 'tool_summary'))",
        params![id, covered.0, before], |r| r.get::<_, bool>(0),
    )? {
        return Err(Error::Conflict("Native retention is not aligned to complete application turns"));
    }
    Ok(CompactionSource {
        observed,
        covered,
        previous,
        retained: retained.map(str::to_owned),
    })
}

impl Conversation {
    pub async fn context_checkpoint(&self) -> Result<Option<Checkpoint>> {
        self.request(|db, id| latest(&db.sql, id)).await
    }

    pub async fn compaction_source(
        &self,
        binding: BindingId,
        retained: Option<String>,
    ) -> Result<CompactionSource> {
        self.request(move |db, id| source(&db.sql, id, &binding, retained.as_deref()))
            .await
    }

    pub async fn omission(&self) -> Result<Watermark> {
        self.request(|db, id| {
            Ok(db
                .sql
                .query_row(
                    "SELECT through_seq FROM conversation_omissions WHERE conversation = ?",
                    [id],
                    |row| row.get(0).map(Watermark),
                )
                .optional()?
                .unwrap_or_default())
        })
        .await
    }

    pub async fn complete_turns(&self, after: Watermark, through: Watermark) -> Result<u32> {
        self.request(move |db, id| {
            Ok(db.sql.query_row(
                "SELECT count(*) FROM conversation_turn_ends
                 WHERE conversation = ? AND through_seq > ? AND through_seq <= ?",
                params![id, after.0, through.0],
                |row| row.get(0),
            )?)
        })
        .await
    }

    pub async fn tail_boundaries(
        &self,
        after: Watermark,
        through: Watermark,
        turns: u32,
    ) -> Result<Vec<Watermark>> {
        self.request(move |db, id| {
            let mut query = db.sql.prepare(
                "SELECT through_seq FROM conversation_turn_ends WHERE conversation = ? AND through_seq > ? AND through_seq <= ?
                 ORDER BY through_seq DESC LIMIT ? OFFSET 1",
            )?;
            let rows = query.query_map(params![id, after.0, through.0, turns], |r| r.get(0).map(Watermark))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        }).await
    }

    pub async fn commit_manual_omission(
        &self,
        binding: BindingId,
        observed: Watermark,
        covered: Watermark,
        omitted: Watermark,
        cut: Watermark,
    ) -> Result<Watermark> {
        self.request(move |db, id| {
            let tx = db.sql.transaction_with_behavior(Immediate)?;
            if current_history(&tx, id, &binding)? != observed
                || latest(&tx, id)?.map_or(Watermark::default(), |cp| cp.covered) != covered
                || cut <= covered.max(omitted) || cut >= observed
            {
                return Err(Error::Conflict("Compaction source changed or cut is invalid"));
            }
            let changed = tx.execute(
                "INSERT INTO conversation_omissions (conversation, through_seq)
                 SELECT conversation, through_seq FROM conversation_turn_ends
                 WHERE conversation = ?1 AND through_seq = ?2
                   AND EXISTS (SELECT 1 FROM conversation_turn_ends WHERE conversation = ?1 AND through_seq > ?2 AND through_seq <= ?3)
                   AND NOT EXISTS (SELECT 1 FROM unresolved_deliveries WHERE conversation = ?1)
                   AND coalesce((SELECT through_seq FROM conversation_omissions WHERE conversation = ?1), 0) = ?4
                 ON CONFLICT(conversation) DO UPDATE SET through_seq = excluded.through_seq",
                params![id, cut.0, observed.0, omitted.0],
            )?;
            if changed != 1 {
                return Err(Error::Conflict("Compaction requires unchanged, settled, complete turns"));
            }
            // A local cut excludes every pre-cut native context, including inactive agents.
            // Reset coverage too so a delayed publication cannot put an old head back.
            tx.execute(
                "UPDATE bindings SET covered_seq = 0, context_seal = NULL WHERE conversation = ?",
                [id],
            )?;
            tx.commit()?;
            Ok(cut)
        }).await
    }

    pub async fn commit_omission(
        &self,
        binding: BindingId,
        identity: [u8; 32],
        turns: u32,
    ) -> Result<bool> {
        self.request(move |db, id| {
            let tx = db.sql.transaction_with_behavior(Immediate)?;
            current_history(&tx, id, &binding)?;
            if tx.query_row("SELECT EXISTS (SELECT 1 FROM unresolved_deliveries WHERE conversation = ?)", [id], |r| r.get::<_, bool>(0))? {
                return Err(Error::Conflict("Conversation has unsettled deliveries"));
            }
            let inserted = tx.execute(
                "INSERT OR IGNORE INTO native_compaction_receipts (conversation, binding, identity) VALUES (?, ?, ?)",
                params![id, binding, identity],
            )?;
            if inserted == 1 {
                tx.execute(
                    "INSERT INTO conversation_omissions(conversation, through_seq)
                     SELECT conversation, through_seq FROM conversation_turn_ends WHERE conversation = ?1
                     AND through_seq > coalesce((SELECT covered FROM conversation_checkpoints WHERE conversation = ?1), 0)
                     ORDER BY through_seq DESC LIMIT 1 OFFSET ?2
                     ON CONFLICT(conversation) DO UPDATE SET through_seq = max(through_seq, excluded.through_seq)",
                    params![id, turns],
                )?;
            }
            tx.commit()?;
            Ok(inserted == 1)
        }).await
    }

    pub async fn matches_native_checkpoint(
        &self,
        binding: BindingId,
        identity: [u8; 32],
        covered: Option<Watermark>,
    ) -> Result<bool> {
        self.request(move |db, id| Ok(db.sql.query_row(
            "SELECT EXISTS (SELECT 1 FROM native_compaction_receipts
                            WHERE conversation = ?1 AND binding = ?2 AND identity = ?3 AND (?4 IS NULL OR reused_through = ?4))",
            params![id, binding, identity, covered.map(|mark| mark.0)], |row| row.get(0),
        )?)).await
    }

    pub async fn commit_checkpoint(
        &self,
        binding: BindingId,
        expected: CompactionSource,
        summary: String,
        reused: Option<[u8; 32]>,
    ) -> Result<()> {
        if summary.trim().is_empty() || summary.len() > MAX_SUMMARY_BYTES {
            return Err(Error::Invalid("Invalid generated conversation summary"));
        }
        self.request(move |db, id| {
            let tx = db.sql.transaction_with_behavior(Immediate)?;
            let current = source(&tx, id, &binding, expected.retained.as_deref())?;
            if current.observed != expected.observed || current.covered != expected.covered
                || current.previous.as_ref().map(|cp| cp.covered) != expected.previous.as_ref().map(|cp| cp.covered) {
                return Err(Error::Conflict("Conversation changed during compaction"));
            }
            tx.execute(
                "INSERT INTO conversation_checkpoints (conversation, covered, observed, summary) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (conversation) DO UPDATE SET covered = excluded.covered, observed = excluded.observed, summary = excluded.summary",
                params![id, current.covered.0, current.observed.0, summary],
            )?;
            tx.execute("DELETE FROM conversation_omissions WHERE conversation = ? AND through_seq <= ?", params![id, current.covered.0])?;
            if let Some(identity) = reused {
                if tx.execute(
                    "INSERT OR IGNORE INTO native_compaction_receipts (reused_through, conversation, binding, identity) VALUES (?, ?, ?, ?)",
                    params![current.covered.0, id, binding, identity],
                )? != 1 {
                    return Err(Error::Conflict("Native compaction receipt changed"));
                }
            }
            tx.commit()?;
            Ok(())
        }).await
    }

    pub async fn settle_context_turn(
        &self,
        binding: BindingId,
        operation: OperationId,
        coverage: TurnCoverage,
        successful: bool,
        usage: Option<(
            e_runtime::usage_stats::Turn,
            Vec<e_runtime::usage_stats::Call>,
        )>,
    ) -> Result<()> {
        self.request(move |db, id| {
            let tx = db.sql.transaction_with_behavior(Immediate)?;
            let mark = current_history(&tx, id, &binding)?;
            if tx.execute(
                "UPDATE deliveries SET state = ?1 WHERE conversation = ?2 AND operation = ?3 AND binding = ?4 AND state = ?5 AND run IS NOT NULL",
                params![DeliveryState::Settled as i64, id, operation, binding, DeliveryState::Accepted as i64],
            )? != 1 {
                return Err(Error::Conflict("Turn settlement delivery changed"));
            }
            tx.execute(
                "UPDATE bindings SET covered_seq = max(covered_seq, ?1), context_seal = NULL WHERE conversation = ?2 AND id = ?3",
                params![if coverage == TurnCoverage::Incomplete { 0 } else { mark.0 }, id, binding],
            )?;
            use crate::storage::ReturnEvidence;
            super::super::tasks::finish_input(&tx, id, &operation, if successful { ReturnEvidence::Consumed } else { ReturnEvidence::Unknown })?;
            if coverage == TurnCoverage::CompleteBoundary {
                tx.execute("INSERT INTO conversation_turn_ends (conversation, through_seq) VALUES (?1, ?2)", params![id, mark.0])?;
            }
            if let Some((turn, calls)) = usage {
                super::super::usage_stats::insert(&tx, id, &operation, turn, calls)?;
            }
            tx.commit()?;
            Ok(())
        }).await
    }
}
