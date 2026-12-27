use super::{ConversationId, Inspection, Result};
use e_runtime::{shared_session::ToolStatus, tool_snapshot::ToolSnapshot};
use rusqlite::params;
use std::collections::BTreeMap;

type ToolTail = Vec<(ToolStatus, Option<ToolSnapshot>)>;

impl Inspection {
    /// Paged history omits successful run boundaries. Recover the unanswered tool
    /// suffix of a settled Bot run, never pairing across runs or page boundaries
    /// by proximity. The last failure owns the single diagnostic for that run.
    pub async fn bot_tool_tails(
        &self,
        conversation: &str,
        failed: Vec<u64>,
    ) -> Result<BTreeMap<u64, ToolTail>> {
        let id = ConversationId::parse(conversation)?;
        self.read(move |db, version| {
            let mut tails = BTreeMap::new();
            if version < 24 {
                return Ok(tails);
            }
            let mut query = db.sql.prepare(
                "WITH anchor AS (SELECT binding,run FROM records WHERE conversation=?1 AND seq=?2),
                 older AS (SELECT seq,binding,run FROM records
                    WHERE conversation=?1 AND seq<=?2 ORDER BY seq DESC LIMIT 256),
                 newer AS (SELECT seq,binding,run FROM records
                    WHERE conversation=?1 AND seq>?2 ORDER BY seq LIMIT 256)
                 SELECT seq,json_extract(body,'$.kind'),json_extract(body,'$.outcome'),
                        json_extract(tool_facts,'$.status'),tool_preview
                 FROM (SELECT * FROM older UNION ALL SELECT * FROM newer)
                 JOIN anchor USING(binding,run) JOIN records USING(seq,binding,run) ORDER BY seq",
            )?;
            for seq in failed {
                let Ok(anchor) = i64::try_from(seq) else {
                    continue;
                };
                let mut rows = query.query(params![id, anchor])?;
                let mut last_failed = None;
                let mut tools = Vec::new();
                while let Some(row) = rows.next()? {
                    match row.get::<_, String>(1)?.as_str() {
                        "assistant" | "user" | "interrupted_reply" => {
                            tools.clear();
                            last_failed = None;
                        }
                        "tool_summary" => {
                            let status = match row.get::<_, Option<String>>(3)?.as_deref() {
                                Some("failed") => {
                                    last_failed = Some(row.get::<_, i64>(0)?);
                                    ToolStatus::Failed
                                }
                                Some("completed") => ToolStatus::Completed,
                                _ => {
                                    tools.clear();
                                    last_failed = None;
                                    continue;
                                }
                            };
                            if last_failed.is_some() {
                                let snapshot = row
                                    .get::<_, Option<String>>(4)?
                                    .and_then(|s| {
                                        serde_json::from_str::<(String, ToolSnapshot)>(&s).ok()
                                    })
                                    .map(|(_, snapshot)| snapshot);
                                tools.push((status, snapshot));
                            }
                        }
                        "run_outcome" => {
                            if last_failed == Some(anchor)
                                && row.get::<_, String>(2)? == "completed"
                            {
                                tails.insert(seq, tools);
                            }
                            break;
                        }
                        _ => (),
                    }
                }
            }
            Ok(tails)
        })
        .await
    }
}
