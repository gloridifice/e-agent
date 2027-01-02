use rusqlite::{params, OptionalExtension};

use super::{check_native, BindingId, Conversation, Error, NativeSession, Result, Watermark};

#[derive(Clone, PartialEq, Eq)]
pub struct NativeCandidate {
    pub binding: BindingId,
    pub native: NativeSession,
    pub covered: Watermark,
    pub seal: [u8; 32],
}

impl Conversation {
    /// Only the last admitted user input can nominate a binding. Activation notices
    /// can precede dispatch, and a different agent's older thread is never a fallback.
    pub async fn native_candidate(
        &self,
        agent_instance: String,
        compatibility: String,
        through: Watermark,
    ) -> Result<Option<NativeCandidate>> {
        self.request(move |db, id| {
            // A quarantined steer is absent from scheduling holds, but its delivery is
            // still uncertain. Do not reuse that specific native binding.
            let candidate = db
                .sql
                .query_row(
                    &format!("{} SELECT b.id, b.resume_ref, b.source_id, b.covered_seq, b.context_seal
                     FROM bindings b JOIN conversations c ON c.id = b.conversation
                     WHERE c.id = ?1 AND c.deleted = 0 AND c.delegated_task IS NULL
                       AND b.id = (SELECT binding FROM history WHERE kind = 'user'
                                   ORDER BY seq DESC LIMIT 1)
                       AND b.agent_instance = ?2 AND b.compatibility = ?3
                       AND b.resume_ref IS NOT NULL AND length(b.context_seal) = 32
                       AND b.covered_seq > 0 AND b.covered_seq <= ?4
                       AND ?4 = (SELECT max(seq) FROM records WHERE conversation = ?1)
                       AND NOT EXISTS (SELECT 1 FROM temporary_sessions WHERE conversation = ?1)
                       AND NOT EXISTS (SELECT 1 FROM retired_bindings WHERE conversation = ?1
                                       AND binding IN (b.id, c.active_binding))
                       AND NOT EXISTS (SELECT 1 FROM unresolved_deliveries WHERE conversation = ?1)
                       AND NOT EXISTS (SELECT 1 FROM deliveries WHERE conversation = ?1
                                       AND binding = b.id AND state < 4)
                       AND NOT EXISTS (SELECT 1 FROM conversation_checkpoints WHERE conversation = ?1
                                       AND covered > b.covered_seq)
                       AND NOT EXISTS (SELECT 1 FROM history WHERE seq > b.covered_seq)",
                        super::context::SOURCE),
                    params![id, agent_instance, compatibility, through.0],
                    |row| {
                        Ok(NativeCandidate {
                            binding: row.get(0)?,
                            native: NativeSession {
                                resume_ref: row.get(1)?,
                                source_id: row.get(2)?,
                            },
                            covered: Watermark(row.get(3)?),
                            seal: row.get(4)?,
                        })
                    },
                )
                .optional()?;
            Ok(candidate.filter(|entry| check_native(&entry.native).is_ok()))
        })
        .await
    }

    /// Identity and proof must refer to the same settled application prefix.
    pub async fn publish_native_head(
        &self,
        binding: BindingId,
        covered: Watermark,
        native: NativeSession,
        seal: Option<[u8; 32]>,
    ) -> Result<()> {
        check_native(&native)?;
        self.request(move |db, id| {
            let changed = db.sql.execute(
                "UPDATE bindings SET resume_ref = ?4, source_id = ?5, context_seal = ?6
                 WHERE conversation = ?1 AND id = ?2 AND covered_seq = ?3
                   AND (?3 > 0 OR ?6 IS NULL)
                   AND (resume_ref IS NULL OR (resume_ref = ?4 AND source_id = ?5))
                   AND EXISTS (SELECT 1 FROM conversations WHERE id = ?1 AND deleted = 0
                               AND active_binding = ?2 AND delegated_task IS NULL)
                   AND NOT EXISTS (SELECT 1 FROM retired_bindings WHERE conversation = ?1 AND binding = ?2)
                   AND NOT EXISTS (SELECT 1 FROM unresolved_deliveries WHERE conversation = ?1)",
                params![id, binding, covered.0, native.resume_ref, native.source_id, seal],
            )?;
            if changed != 1 {
                return Err(Error::Conflict("Native head no longer matches the settled binding"));
            }
            Ok(())
        }).await
    }

    pub async fn invalidate_native_head(&self, binding: BindingId) -> Result<()> {
        self.request(move |db, id| {
            let changed = db.sql.execute(
                "UPDATE bindings SET context_seal = NULL WHERE conversation = ?1 AND id = ?2
                 AND EXISTS (SELECT 1 FROM conversations WHERE id = ?1 AND active_binding = ?2)",
                params![id, binding],
            )?;
            if changed != 1 {
                return Err(Error::Conflict("Cannot invalidate an inactive native head"));
            }
            Ok(())
        })
        .await
    }
}
