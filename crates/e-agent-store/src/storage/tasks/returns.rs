use super::*;
use crate::storage::{Database, Delivery, DeliveryKind, DeliveryState, OperationId};
use rusqlite::{Connection, Transaction};

// Keep a bounded replacement snapshot even if completed tasks never wake a parent.
const RETURN_LIMIT: usize = 256;

pub enum CallbackPolicy {
    Endpoint,
    Portable(CallbackIdentity),
}

pub struct CallbackIdentity {
    pub label: String,
    pub backend: String,
    pub model: Option<String>,
    pub branch: Option<String>,
}

impl CallbackPolicy {
    pub(super) fn reserve(
        &self,
        tx: &Transaction<'_>,
        id: &ConversationId,
        task: &TaskId,
        batch: Option<(&TaskId, usize)>,
    ) -> Result<()> {
        let identity = match self {
            Self::Endpoint => None,
            Self::Portable(identity) => {
                label(&identity.label, 512)?;
                label(&identity.backend, 64)?;
                for value in [&identity.model, &identity.branch].into_iter().flatten() {
                    label(value, 512)?;
                }
                Some(identity)
            }
        };
        tx.execute(
            "INSERT INTO app_returns(task, conversation, portable, label, backend, model, branch, batch, position)
             VALUES (?,?,?,?,?,?,?,?,?)",
            params![
                task,
                id,
                identity.is_some(),
                identity.map(|i| &i.label),
                identity.map(|i| &i.backend),
                identity.and_then(|i| i.model.as_ref()),
                identity.and_then(|i| i.branch.as_ref()),
                batch.map(|(id, _)| id),
                batch.map(|(_, position)| position as i64)
            ],
        )?;
        Ok(())
    }
}

pub(super) fn check_capacity(
    tx: &Transaction<'_>,
    id: &ConversationId,
    additional: usize,
) -> Result<()> {
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM app_tasks WHERE conversation=? AND delivery_state IN ('Pending','Delivered')",
        [id], |r| r.get(0),
    )?;
    if count + additional as i64 > RETURN_LIMIT as i64 {
        return Err(Error::Limit(
            "Too many outstanding tasks; inspect and discard queued returns first",
        ));
    }
    Ok(())
}

pub(super) fn settle_batch(tx: &Transaction<'_>, batch: &TaskId) -> Result<()> {
    let (live, unreconciled) = tx.query_row(
        "SELECT coalesce(max(t.child_state IN ('Queued','Running','Cancelling')),0),
                coalesce(max(t.delivery_state='Unreconciled' OR r.suppressed),0)
         FROM app_returns r JOIN app_tasks t ON r.task=t.id WHERE r.batch=? AND r.ready IS NULL",
        [batch],
        |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
    )?;
    if live {
        return Ok(());
    }
    if unreconciled {
        tx.execute(
            "UPDATE app_tasks SET delivery_state='Unreconciled'
             WHERE delivery_state='Pending' AND id IN (SELECT task FROM app_returns WHERE batch=? AND ready IS NULL)",
            [batch],
        )?;
    } else {
        // Reserve consecutive ready numbers even when SQLite updates members in a different order.
        tx.execute(
            "WITH base AS MATERIALIZED (SELECT coalesce(max(ready),0) AS start FROM app_returns)
             UPDATE app_returns SET ready=(SELECT start FROM base)+position+1,
                 finished_ms=(SELECT updated_unix_ms FROM app_tasks WHERE id=task)
             WHERE batch=? AND ready IS NULL",
            [batch],
        )?;
    }
    Ok(())
}

pub struct ReadyReturn {
    pub task: AppTask,
    pub batch: Option<TaskId>,
    pub identity: Option<CallbackIdentity>,
    pub sequence: i64,
    pub finished_ms: i64,
}

pub struct ReturnPage {
    pub rows: Vec<ReadyReturn>,
    pub through: i64,
}

#[derive(Clone)]
pub struct ReturnDestination {
    pub binding: BindingId,
    pub epoch: i64,
    pub watches: bool,
}

state!(ReturnMode { Idle, Steer, Input });

#[derive(Clone)]
pub struct ReturnClaim {
    attempt: OperationId,
    destination: ReturnDestination,
    mode: ReturnMode,
    ids: Vec<TaskId>,
}

impl ReturnClaim {
    pub fn attempt(&self) -> &OperationId {
        &self.attempt
    }
}

#[derive(Clone, Copy)]
pub enum ReturnEvidence {
    Consumed,
    Unknown,
    Unwritten,
    SameEndpointOnly,
}

// A missing endpoint selects portable data only. An explicit endpoint also admits
// its private results and its own refused (but possibly submitted) steers.
fn selection(
    sql: &Connection,
    id: &ConversationId,
    endpoint: Option<&ReturnDestination>,
    watches: bool,
    after: i64,
    through: i64,
    limit: usize,
) -> Result<Vec<ReadyReturn>> {
    let mut query = sql.prepare(&format!("SELECT {COLUMNS}, workspace, {CHILD}, r.label, r.backend, r.model, r.branch, r.ready, r.finished_ms, r.batch
        FROM app_tasks JOIN (SELECT task, label, backend, model, branch, ready, finished_ms, portable, destination, epoch, batch
            FROM app_returns WHERE conversation=?1 AND suppressed=0 AND ready>?2 AND ready<=?3) r ON r.task=app_tasks.id
        WHERE conversation=?1 AND delivery_state='Pending' AND dismissed_unix_ms IS NULL
        AND child_state IN ('Completed','Failed','Cancelled') AND (?4 OR target_agent<>'session_watch')
        AND (r.portable OR (coalesce(r.destination,parent_binding)=?5 AND coalesce(r.epoch,parent_epoch)=?6))
        ORDER BY r.ready LIMIT ?7"))?;
    let rows = query.query_map(
        params![
            id,
            after,
            through,
            watches,
            endpoint.map(|d| &d.binding),
            endpoint.map(|d| d.epoch),
            limit.min(RETURN_LIMIT) as i64
        ],
        |r| {
            let identity = match r.get(17)? {
                Some(label) => Some(CallbackIdentity {
                    label,
                    backend: r.get(18)?,
                    model: r.get(19)?,
                    branch: r.get(20)?,
                }),
                None => None,
            };
            Ok(ReadyReturn {
                task: task_row(r)?,
                identity,
                sequence: r.get(21)?,
                finished_ms: r.get(22)?,
                batch: r.get(23)?,
            })
        },
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl Conversation {
    pub async fn batch_members(&self, batch: TaskId) -> Result<Vec<TaskId>> {
        self.request(move |db, id| {
            let mut query = db.sql.prepare(
                "SELECT task FROM app_returns WHERE batch=? AND conversation=? ORDER BY position",
            )?;
            let rows = query.query_map(params![batch, id], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    pub async fn unreconciled_batch_members(&self, member: TaskId) -> Result<Vec<TaskId>> {
        self.request(move |db, id| {
            let mut query = db.sql.prepare(
                "SELECT t.id FROM app_tasks t JOIN app_returns r ON t.id=r.task
                 WHERE t.conversation=? AND t.delivery_state='Unreconciled' AND r.ready IS NULL
                 AND r.batch=(SELECT batch FROM app_returns WHERE task=?)",
            )?;
            let rows = query.query_map(params![id, member], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    pub async fn ready_returns(
        &self,
        endpoint: Option<ReturnDestination>,
        watches: bool,
        after: i64,
        through: Option<i64>,
        limit: usize,
    ) -> Result<ReturnPage> {
        self.request(move |db, id| {
            let through = match through {
                Some(mark) => mark,
                None => db.sql.query_row(
                    "SELECT coalesce(max(ready),0) FROM app_returns WHERE conversation=?",
                    [id],
                    |r| r.get(0),
                )?,
            };
            let rows = selection(
                &db.sql,
                id,
                endpoint.as_ref(),
                watches,
                after,
                through,
                limit,
            )?;
            Ok(ReturnPage { rows, through })
        })
        .await
    }

    pub async fn claim_returns(
        &self,
        ids: Vec<TaskId>,
        destination: ReturnDestination,
        mode: ReturnMode,
    ) -> Result<ReturnClaim> {
        if mode == ReturnMode::Input {
            return Err(Error::Invalid("Input claims require a delivery"));
        }
        self.request(move |db, id| {
            let tx = db
                .sql
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let claim = ReturnClaim {
                attempt: OperationId::random()?,
                destination,
                mode,
                ids,
            };
            claim.reserve(&tx, id, i64::MAX)?;
            tx.commit()?;
            Ok(claim)
        })
        .await
    }

    pub async fn prepare_return_delivery(
        &self,
        input: Delivery,
        context: Option<Delivery>,
        ids: Vec<TaskId>,
        destination: ReturnDestination,
        through: i64,
    ) -> Result<()> {
        if !matches!(input.kind, DeliveryKind::Input { .. })
            || input.binding != destination.binding
            || context.as_ref().is_some_and(|d| {
                !matches!(d.kind, DeliveryKind::Context { .. }) || d.binding != destination.binding
            })
        {
            return Err(Error::Invalid("Invalid callback input destination"));
        }
        self.request(move |db, id| {
            let tx = db
                .sql
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let claim = ReturnClaim {
                attempt: input.operation.clone(),
                destination,
                mode: ReturnMode::Input,
                ids,
            };
            claim.reserve(&tx, id, through)?;
            for delivery in context.into_iter().chain([input]) {
                let operation = delivery.operation.clone();
                Database::insert_delivery(&tx, id, delivery)?;
                changed(tx.execute(
                    "UPDATE deliveries SET state=? WHERE conversation=? AND operation=?
                     AND binding=? AND state=?",
                    params![
                        DeliveryState::Uncertain as i64,
                        id,
                        operation,
                        claim.destination.binding,
                        DeliveryState::Prepared as i64
                    ],
                )?)?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Release a proven non-write and return only the members suppressed while in flight.
    pub async fn withdraw_return_input(
        &self,
        operation: OperationId,
        context: Option<OperationId>,
    ) -> Result<Vec<TaskId>> {
        self.request(move |db, id| {
            let tx = db.sql.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let members = tx.prepare(
                "SELECT CASE WHEN suppressed THEN task END FROM app_returns
                 WHERE conversation=? AND attempt=? AND mode='Input'",
            )?.query_map(params![id, operation], |row| row.get::<_, Option<TaskId>>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if members.is_empty() {
                return Err(Error::Conflict("No matching unsubmitted input claim"));
            }
            finish(&tx, id, &operation, ReturnEvidence::Unwritten, members.len())?;
            for op in context.into_iter().chain([operation]) {
                changed(tx.execute(
                    "UPDATE deliveries SET state=? WHERE conversation=? AND operation=? AND state=?",
                    params![DeliveryState::Rejected as i64, id, op, DeliveryState::Uncertain as i64],
                )?)?;
            }
            tx.commit()?;
            Ok(members.into_iter().flatten().collect())
        }).await
    }

    /// Return members suppressed while reserved, in the same transaction as release.
    pub async fn finish_returns(
        &self,
        claims: Vec<ReturnClaim>,
        evidence: ReturnEvidence,
    ) -> Result<Vec<TaskId>> {
        self.request(move |db, id| {
            let tx = db
                .sql
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut dismissed = Vec::new();
            for claim in claims {
                let d = &claim.destination;
                let mut query = tx.prepare(
                    "SELECT task, suppressed FROM app_returns WHERE conversation=? AND attempt=?
                     AND destination=? AND epoch=? AND mode=? ORDER BY ready",
                )?;
                let actual = query
                    .query_map(
                        params![id, claim.attempt, d.binding, d.epoch, claim.mode],
                        |row| {
                            let task = row.get::<_, TaskId>(0)?;
                            if row.get::<_, bool>(1)?
                                && !matches!(evidence, ReturnEvidence::Consumed)
                            {
                                dismissed.push(task.clone());
                            }
                            Ok(task)
                        },
                    )?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                if actual != claim.ids
                    || (matches!(evidence, ReturnEvidence::SameEndpointOnly)
                        && claim.mode != ReturnMode::Steer)
                {
                    return Err(Error::Conflict("Callback attempt changed"));
                }
                finish(&tx, id, &claim.attempt, evidence, actual.len())?;
            }
            tx.commit()?;
            Ok(dismissed)
        })
        .await
    }

    pub async fn suppress_returns(&self, live_only: bool) -> Result<Vec<TaskId>> {
        self.request(move |db,id| {
            let tx = db.sql.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute("UPDATE app_returns SET suppressed=1 WHERE conversation=? AND task IN
                (SELECT id FROM app_tasks WHERE conversation=?1 AND delivery_state IN ('Pending','Delivered')
                AND (NOT ?2 OR child_state IN ('Queued','Running','Cancelling')))", params![id,live_only])?;
            tx.execute("UPDATE app_returns SET suppressed=1 WHERE conversation=?1 AND batch IN
                (SELECT batch FROM app_returns WHERE conversation=?1 AND suppressed=1 AND batch IS NOT NULL)", [id])?;
            let ids = tx.prepare("UPDATE app_tasks SET delivery_state='Unreconciled', dismissed_unix_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)
                WHERE conversation=? AND delivery_state='Pending' AND child_state IN ('Completed','Failed','Cancelled')
                AND id IN (SELECT task FROM app_returns WHERE conversation=?1 AND suppressed=1) RETURNING id")?
                .query_map([id],|r|r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            tx.commit()?;
            Ok(ids)
        }).await
    }

    pub async fn retire_return_endpoint(&self, visible: Vec<String>) -> Result<Vec<TaskId>> {
        self.request(move |db, id| {
            let tx = db
                .sql
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(RETIRE_ENDPOINT, [id])?;
            // A committed switch may already have retired an endpoint-only result.
            let ids=tx.prepare(
                "SELECT id FROM app_tasks WHERE conversation=? AND delivery_state='Unreconciled'
                 AND id IN (SELECT value FROM json_each(?))",
            )?.query_map(params![id,serde_json::to_string(&visible)?],|r|r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            tx.commit()?;
            Ok(ids)
        })
        .await
    }
}

pub(crate) const RETIRE_ENDPOINT: &str = "UPDATE app_tasks SET delivery_state='Unreconciled',
    updated_unix_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)
    WHERE conversation=?1 AND child_state IN ('Completed','Failed','Cancelled') AND
    (delivery_state='Delivered' OR (delivery_state='Pending' AND NOT EXISTS
       (SELECT 1 FROM app_returns WHERE task=app_tasks.id AND portable=1 AND suppressed=0
        AND (ready IS NOT NULL OR batch IS NOT NULL))))";

impl ReturnClaim {
    fn reserve(&self, tx: &Transaction<'_>, id: &ConversationId, through: i64) -> Result<()> {
        let d = &self.destination;
        let bundled = self.mode == ReturnMode::Input;
        let rows = selection(
            tx,
            id,
            (!bundled).then_some(d),
            d.watches,
            0,
            through,
            self.ids.len() + 1,
        )?;
        let split_group = rows.get(self.ids.len()).is_some_and(|next| {
            next.batch.is_some()
                && rows
                    .last_chunk::<2>()
                    .is_some_and(|[prev, _]| prev.batch == next.batch)
        });
        if self.ids.is_empty()
            || d.epoch <= 0
            || rows
                .iter()
                .take(self.ids.len())
                .map(|r| &r.task.id)
                .ne(&self.ids)
            || (rows.len() > self.ids.len() && (bundled || split_group))
        {
            return Err(Error::Conflict(
                "Callback selection changed before dispatch",
            ));
        }
        for task in &self.ids {
            changed(tx.execute("UPDATE app_tasks SET delivery_state='Delivered', updated_unix_ms=CAST(unixepoch('subsec')*1000 AS INTEGER)
                WHERE id=? AND conversation=? AND delivery_state='Pending' AND ?=(SELECT active_binding FROM conversations WHERE id=?2 AND deleted=0)", params![task,id,d.binding])?)?;
            changed(tx.execute(
                "UPDATE app_returns SET destination=?,epoch=?,attempt=?,mode=?
                 WHERE task=? AND attempt IS NULL",
                params![d.binding, d.epoch, self.attempt, self.mode, task],
            )?)?;
        }
        Ok(())
    }
}

fn finish(
    tx: &Transaction<'_>,
    id: &ConversationId,
    attempt: &OperationId,
    evidence: ReturnEvidence,
    expected: usize,
) -> Result<()> {
    let release = matches!(
        evidence,
        ReturnEvidence::Unwritten | ReturnEvidence::SameEndpointOnly
    );
    let state = match evidence {
        ReturnEvidence::Consumed => TaskDeliveryState::Consumed,
        ReturnEvidence::Unknown => TaskDeliveryState::Unreconciled,
        _ => TaskDeliveryState::Pending,
    };
    let count = tx.execute("UPDATE app_tasks SET delivery_state=CASE WHEN r.suppressed AND ?1<>'Consumed' THEN 'Unreconciled' ELSE ?1 END,
        dismissed_unix_ms=CASE WHEN r.suppressed AND ?1<>'Consumed' THEN CAST(unixepoch('subsec')*1000 AS INTEGER) END,
        updated_unix_ms=CAST(unixepoch('subsec')*1000 AS INTEGER) FROM app_returns r
        WHERE app_tasks.id=r.task AND app_tasks.conversation=?2 AND r.attempt=?3 AND delivery_state='Delivered'
        AND r.destination=(SELECT active_binding FROM conversations WHERE id=?2 AND deleted=0)", params![state,id,attempt])?;
    if count != expected {
        return Err(Error::Conflict("Callback attempt is no longer active"));
    }
    if release {
        tx.execute(
            "UPDATE app_returns SET portable=portable AND NOT ?,attempt=NULL,mode=NULL
             WHERE conversation=? AND attempt=?",
            params![
                matches!(evidence, ReturnEvidence::SameEndpointOnly),
                id,
                attempt
            ],
        )?;
    }
    Ok(())
}

pub(crate) fn finish_input(
    tx: &Transaction<'_>,
    id: &ConversationId,
    operation: &OperationId,
    evidence: ReturnEvidence,
) -> Result<()> {
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM app_returns WHERE conversation=? AND attempt=? AND mode='Input'",
        params![id, operation],
        |r| r.get(0),
    )?;
    if count > 0 {
        finish(tx, id, operation, evidence, count as usize)?;
    }
    Ok(())
}
