use super::*;

fn claim(
    tx: &Transaction<'_>,
    owner: &ConversationId,
    delivery: &Delivery,
    offer: &BotOffer,
) -> Result<()> {
    if !matches!(delivery.kind, DeliveryKind::Input { .. })
        || tx.execute(
            "UPDATE bot_result_outbox SET phase='dispatching', operation=?1
         WHERE task=?2 AND scope=?3 AND phase='pending' AND EXISTS (
           SELECT 1 FROM bot_tasks t JOIN conversations c ON c.id=t.owner
           WHERE t.id=?2 AND t.owner=?4 AND t.delivered=0 AND c.active_binding=?5
             AND t.state IN ('completed','failed','stopped','uncertain'))",
            params![
                delivery.operation,
                offer.task,
                offer.scope,
                owner,
                delivery.binding
            ],
        )? != 1
    {
        return Err(Error::Conflict(
            "Bot offer is no longer pending on this binding",
        ));
    }
    Ok(())
}

pub(in crate::storage) fn admit(
    tx: &Transaction<'_>,
    owner: &ConversationId,
    op: &OperationId,
) -> Result<()> {
    let task = tx
        .query_row(
            "UPDATE bot_result_outbox SET phase='accepted'
         WHERE operation=? AND phase IN ('dispatching','uncertain')
         AND EXISTS (SELECT 1 FROM bot_tasks WHERE id=task AND owner=?) RETURNING task",
            params![op, owner],
            |r| r.get::<_, TaskId>(0),
        )
        .optional()?;
    if let Some(task) = task {
        if tx.execute(
            "UPDATE bot_tasks SET delivered=1 WHERE id=? AND owner=? AND delivered=0
             AND state IN ('completed','failed','stopped','uncertain')",
            params![task, owner],
        )? != 1
        {
            return Err(Error::Conflict("Bot receipt does not match its assignment"));
        }
    }
    Ok(())
}

pub(in crate::storage) fn reject(
    tx: &Transaction<'_>,
    owner: &ConversationId,
    op: &OperationId,
) -> Result<()> {
    tx.execute("UPDATE bot_result_outbox SET phase='rejected' WHERE operation=? AND phase IN ('dispatching','uncertain')
        AND EXISTS (SELECT 1 FROM bot_tasks WHERE id=task AND owner=?)", params![op,owner])?;
    Ok(())
}

pub(super) fn retire(sql: &Connection, scope: Option<BotScope>, reason: &str) -> Result<()> {
    sql.execute(
        "UPDATE bot_result_outbox SET retirement=?2,
         phase=CASE WHEN phase='dispatching' THEN 'uncertain' ELSE 'retired' END
         WHERE (?1 IS NULL OR scope=?1) AND phase IN ('armed','pending','dispatching')",
        params![scope, reason],
    )?;
    Ok(())
}

impl Store {
    pub async fn awaiting_bot_assignment(
        &self,
        owner: ConversationId,
        target: ConversationId,
        scope: Option<BotScope>,
    ) -> Result<bool> {
        self.request(move |db| {
            Ok(db.sql.query_row(
                "SELECT EXISTS(SELECT 1 FROM bot_tasks t LEFT JOIN bot_result_outbox o ON o.task=t.id
                 WHERE t.owner=? AND t.target=? AND (t.state='running' OR (o.scope=? AND o.phase='pending')))",
                params![owner, target, scope], |row| row.get(0),
            )?)
        }).await.map_err(redact)
    }

    pub async fn bot_scope_has_work(&self, scope: BotScope) -> Result<bool> {
        self.request(move |db| Ok(db.sql.query_row(
            "SELECT EXISTS(SELECT 1 FROM bot_result_outbox WHERE scope=? AND phase IN ('armed','pending'))",
            [scope], |row| row.get(0))?)).await.map_err(redact)
    }

    pub async fn retire_bot_scope(&self, scope: BotScope, reason: BotRetirement) -> Result<()> {
        let reason = match reason {
            BotRetirement::StopAll => "stop_all",
            BotRetirement::BindingEnded => "binding_ended",
            BotRetirement::ProjectChanged => "project_changed",
        };
        self.request(move |db| retire(&db.sql, Some(scope), reason))
            .await
            .map_err(redact)
    }
}

impl Conversation {
    pub async fn prepare_bot_delivery(
        &self,
        delivery: Delivery,
        offer: BotOffer,
    ) -> Result<BotClaim> {
        self.request(move |db, owner| {
            let tx = db
                .sql
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            claim(&tx, owner, &delivery, &offer)?;
            let operation = delivery.operation.clone();
            Database::insert_delivery(&tx, owner, delivery)?;
            tx.commit()?;
            Ok(BotClaim { offer, operation })
        })
        .await
        .map_err(redact)
    }

    /// Only the actor that dropped an unsubmitted permit may withdraw the corresponding claim.
    pub async fn withdraw_bot_offer(
        &self,
        claim: BotClaim,
        context: Option<OperationId>,
    ) -> Result<()> {
        self.request(move |db, owner| {
            let BotClaim { offer, operation } = claim;
            let tx = db.sql.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if tx.execute(
                "UPDATE bot_result_outbox SET phase='pending', operation=NULL
                 WHERE task=? AND scope=? AND operation=? AND phase='dispatching'",
                params![offer.task, offer.scope, operation],
            )? != 1 { return Err(Error::Conflict("Bot offer withdrawal lost its fence")); }
            for op in std::iter::once(&operation).chain(context.as_ref()) {
                if tx.execute(
                    "UPDATE deliveries SET state=? WHERE conversation=? AND operation=? AND state=?
                     AND (handoff IS NOT NULL)=? AND binding=(SELECT binding FROM deliveries WHERE conversation=? AND operation=?)",
                    params![DeliveryState::Rejected as i64, owner, op, DeliveryState::Uncertain as i64, op != &operation, owner, operation],
                )? != 1 { return Err(Error::Conflict("Bot input no longer withdrawable")); }
            }
            tx.commit()?;
            Ok(())
        }).await.map_err(redact)
    }
}
