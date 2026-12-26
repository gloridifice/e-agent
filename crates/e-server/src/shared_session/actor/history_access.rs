use super::*;
use crate::{
    delegation::{Parent, Response},
    storage::{
        context::{self, Field, Read, SnapshotField},
        RecordId, RunId,
    },
};
use e_runtime::{
    agent::TimelineFact, tool_data::ToolPreviewPrimary, ApprovalAction, ApprovalDecision,
    ApprovalField, ApprovalReview, ApprovalScope,
};
use serde_json::{json, Value};
use tokio::sync::oneshot;

const ACCESS_TIME: Duration = Duration::from_secs(45);

#[derive(Default)]
pub(super) struct Access {
    pending: Option<Pending>,
    pager: Option<Pager>,
    reviewed: Option<(RunId, Vec<ReviewedField>)>,
}

struct ReviewedField {
    conversation: ConversationId,
    record: RecordId,
    field: Field,
}

struct Scope {
    owner: (u64, u64),
    binding: Binding,
    stored: crate::storage::BindingId,
    run: RunId,
    record: RecordId,
    conversation: ConversationId,
    field: Field,
    expires: Instant,
}

struct Pending {
    key: ApprovalKey,
    request: Box<FieldRequest>,
    reply: oneshot::Sender<Response>,
}

struct Pager {
    scope: Scope,
    entry: Value,
    text: String,
    truncated: bool,
    encoding: &'static str,
    token: RecordId,
    next: usize,
}

impl Access {
    pub(super) fn reviewing(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.pending
            .as_ref()
            .map(|p| p.request.scope.expires)
            .or_else(|| self.pager.as_ref().map(|p| p.scope.expires))
    }
}

impl Actor {
    fn valid_history_scope(&self, scope: &Scope) -> bool {
        scope.expires > Instant::now()
            && self.subscriptions.live_owner() == Some(scope.owner)
            && self.binding() == Some(scope.binding)
            && self.log.as_ref().is_some_and(|log| {
                let (binding, run) = log.task_parent();
                (log.admitted() || self.tasks.coordinator.watch_callback())
                    && binding == scope.stored
                    && run.as_ref() == Some(&scope.run)
            })
    }

    pub(super) fn expire_history_access(&mut self) {
        if self
            .history_access
            .pending
            .as_ref()
            .is_some_and(|p| p.reply.is_closed() || !self.valid_history_scope(&p.request.scope))
        {
            self.withdraw_history_access("expired");
        } else if self
            .history_access
            .pager
            .as_ref()
            .is_some_and(|p| !self.valid_history_scope(&p.scope))
        {
            self.history_access.pager = None;
        }
    }

    pub(super) fn withdraw_history_access(&mut self, status: &'static str) {
        self.history_access.pager = None;
        self.withdraw_history_review(status);
    }

    pub(super) fn withdraw_history_review(&mut self, status: &'static str) {
        if let Some(pending) = self.history_access.pending.take() {
            let _ = self.broadcast(Update::Agent(AgentEvent::Interaction(
                InteractionEvent::ApprovalWithdrawn { key: pending.key },
            )));
            let _ = pending.reply.send(Response::ok(field_status(
                pending.request.scope.field,
                status,
            )));
        }
    }

    pub(super) async fn history_snapshot_request(
        &mut self,
        parent: &Parent,
        target: Option<ConversationId>,
        read: Read,
        reply: oneshot::Sender<Response>,
    ) {
        self.expire_history_access();
        match self.prepare_history_read(parent, target, read).await {
            Ok(ReadAction::Reply(value)) => {
                let _ = reply.send(Response::ok(value));
            }
            Err(error) => {
                let _ = reply.send(Response::error(409, error));
            }
            Ok(ReadAction::Grant(request)) => self.release_history_field(*request, reply).await,
            Ok(ReadAction::Ask(request, review)) => {
                self.history_access.pending = Some(Pending {
                    key: review.key.clone(),
                    request,
                    reply,
                });
                if self.broadcast(Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                    id: review.key.request_id.clone(),
                    capability: e_runtime::agent::ToolCapability::Generic,
                    label: "Historical tool data (application permission)".into(),
                    reason: "Release only this saved field to the current agent run. This does not grant any native permission.".into(),
                    review: Some(review),
                }))).is_err() {
                    self.withdraw_history_access("unavailable");
                }
                self.expire_history_access();
            }
        }
    }

    async fn prepare_history_read(
        &mut self,
        parent: &Parent,
        target: Option<ConversationId>,
        read: Read,
    ) -> anyhow::Result<ReadAction> {
        let conversation = target.clone().unwrap_or_else(|| self.id.clone());
        let field = read
            .field
            .filter(|f| matches!(f, Field::Arguments | Field::Result))
            .context("Choose one raw snapshot field")?;
        let offset = read.offset.unwrap_or(0);
        if let Some(grant) = read.grant {
            let page = self
                .history_access
                .pager
                .as_mut()
                .filter(|p| {
                    p.scope.stored == parent.binding
                        && parent.run.as_ref() == Some(&p.scope.run)
                        && p.scope.conversation == conversation
                        && p.scope.record == read.id
                        && p.scope.field == field
                        && p.next == offset
                        && p.token.as_str() == grant
                })
                .context("Snapshot grant or cursor is invalid or expired")?;
            let (value, next) = page.page(offset, read.bytes)?;
            if let Some(next) = next {
                page.next = next;
            } else {
                self.history_access.pager = None;
            }
            return Ok(ReadAction::Reply(value));
        }
        ensure!(offset == 0, "Begin a snapshot review at byte offset zero");
        context::history_page("", 0, read.bytes)?;
        if self.history_access.pending.is_some()
            || self.history_access.pager.is_some()
            || self.approval.is_some()
            || self.question.is_some()
        {
            return Ok(ReadAction::Reply(field_status(field, "permission_busy")));
        }
        let lease = self.lease.as_ref().context("Missing conversation lease")?;
        let source = if let Some(target) = target {
            crate::storage::Inspection::new(Some(self.store.root.clone()))
                .session_snapshot(target, read.id.clone(), field)
                .await?
        } else {
            lease
                .history_snapshot(parent.binding.clone(), read.id.clone(), field)
                .await?
        };
        let Some(source) = source else {
            return Ok(ReadAction::Reply(field_status(field, "unavailable")));
        };
        let Some(owner) = self
            .subscriptions
            .live_owner()
            .filter(|&(client, _)| !self.subscriptions.remote(client))
        else {
            return Ok(ReadAction::Reply(field_status(
                field,
                "permission_required",
            )));
        };
        let binding = self.binding().context("Binding retired")?;
        let run = parent.run.clone().context("No admitted parent run")?;
        let reviewed = &mut self.history_access.reviewed;
        if reviewed
            .as_ref()
            .is_none_or(|(previous, _)| previous != &run)
        {
            *reviewed = Some((run.clone(), Vec::new()));
        }
        let (_, fields) = reviewed.as_mut().expect("current run");
        if fields.len() >= 32
            || fields.iter().any(|reviewed| {
                reviewed.conversation == conversation
                    && reviewed.record == read.id
                    && reviewed.field == field
            })
        {
            return Ok(ReadAction::Reply(field_status(field, "permission_spent")));
        }
        fields.push(ReviewedField {
            conversation: conversation.clone(),
            record: read.id.clone(),
            field,
        });
        let scope = Scope {
            owner,
            binding,
            stored: parent.binding.clone(),
            run,
            record: read.id,
            conversation,
            field,
            expires: Instant::now() + ACCESS_TIME,
        };
        let request = Box::new(FieldRequest {
            scope,
            source,
            bytes: read.bytes,
        });
        if self.allows_history_field() {
            return Ok(ReadAction::Grant(request));
        }
        let review = ApprovalReview {
            automation: None,
            key: ApprovalKey {
                binding,
                request_id: format!("{HISTORY_REVIEW_PREFIX}{}", RecordId::random()?.as_str()),
            },
            action: ApprovalAction::Permission,
            scope: ApprovalScope::Once,
            fields: vec![
                ApprovalField {
                    label: "Source conversation".into(),
                    value: request.scope.conversation.as_str().into(),
                },
                ApprovalField {
                    label: "Conversation record".into(),
                    value: request.scope.record.as_str().into(),
                },
                ApprovalField {
                    label: "Field".into(),
                    value: field.name().into(),
                },
                ApprovalField {
                    label: "Recipient".into(),
                    value: self.backend.name().into(),
                },
            ],
            reason: None,
            policy_reason: None,
            child_task: None,
        };
        Ok(ReadAction::Ask(request, review))
    }

    fn allows_history_field(&self) -> bool {
        crate::permissions::Broker::for_session(self.id.as_str()).allows_history_field()
    }

    pub(super) async fn refresh_history_access(&mut self) -> anyhow::Result<()> {
        if self.history_access.reviewing() && self.allows_history_field() {
            self.expire_history_access();
            if let Some(pending) = self.history_access.pending.take() {
                self.approve_history_review(pending).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn decide_history_access(
        &mut self,
        key: ApprovalKey,
        decision: ApprovalDecision,
    ) -> anyhow::Result<()> {
        self.expire_history_access();
        ensure!(
            self.history_access
                .pending
                .as_ref()
                .is_some_and(|p| p.key == key),
            "Historical snapshot review is no longer pending"
        );
        if decision == ApprovalDecision::Deny {
            self.withdraw_history_access("denied");
            return Ok(());
        }
        let pending = self.history_access.pending.take().expect("owned review");
        self.approve_history_review(pending).await
    }

    async fn approve_history_review(&mut self, pending: Pending) -> anyhow::Result<()> {
        self.broadcast(Update::Agent(AgentEvent::Interaction(
            InteractionEvent::ApprovalWithdrawn { key: pending.key },
        )))?;
        self.release_history_field(*pending.request, pending.reply)
            .await;
        Ok(())
    }

    async fn release_history_field(
        &mut self,
        request: FieldRequest,
        reply: oneshot::Sender<Response>,
    ) {
        let response = match self.open_history_field(request, &reply).await {
            Ok(value) => Response::ok(value),
            Err(error) => Response::error(409, error),
        };
        if reply.send(response).is_err() {
            self.history_access.pager = None;
        }
    }

    async fn open_history_field(
        &mut self,
        request: FieldRequest,
        reply: &oneshot::Sender<Response>,
    ) -> anyhow::Result<Value> {
        let FieldRequest {
            scope,
            source,
            bytes,
        } = request;
        let root = self.store.root.clone();
        let conversation = scope.conversation.as_str().to_owned();
        let field = scope.field;
        let snapshot = source.snapshot;
        let payload = tokio::task::spawn_blocking(move || {
            let (fact, raw) = snapshot
                .load_field(&root, &conversation, field == Field::Result)
                .ok()?;
            if let Some(raw) = raw {
                return Some(match raw {
                    Value::String(text) => (text, false, "text"),
                    value => (serde_json::to_string(&value).ok()?, false, "json"),
                });
            }
            match (field, fact) {
                (Field::Arguments, TimelineFact::ToolCall(tool)) => match tool.preview?.primary {
                    ToolPreviewPrimary::Json {
                        source,
                        truncated: false,
                    } => Some((source, false, "json")),
                    _ => None,
                },
                (
                    Field::Result,
                    TimelineFact::ToolResult {
                        output,
                        output_truncated,
                        execution_metrics,
                        ..
                    },
                ) if !output.is_empty()
                    || execution_metrics.is_some_and(|m| m.output_lines.is_some()) =>
                {
                    Some((output, output_truncated, "text"))
                }
                _ => None,
            }
        })
        .await
        .ok()
        .flatten();
        let response = if reply.is_closed() || !self.valid_history_scope(&scope) {
            field_status(field, "expired")
        } else if let Some((text, truncated, encoding)) = payload {
            let mut pager = Pager {
                scope,
                entry: serde_json::to_value(source.record)?,
                text,
                truncated,
                encoding,
                token: RecordId::random()?,
                next: 0,
            };
            let (value, next) = pager.page(0, bytes)?;
            if let Some(next) = next {
                pager.next = next;
                self.history_access.pager = Some(pager);
            }
            value
        } else {
            field_status(field, "unavailable")
        };
        Ok(response)
    }
}

struct FieldRequest {
    scope: Scope,
    source: SnapshotField,
    bytes: Option<usize>,
}

enum ReadAction {
    Grant(Box<FieldRequest>),
    Ask(Box<FieldRequest>, ApprovalReview),
    Reply(Value),
}

impl Pager {
    fn page(
        &self,
        offset: usize,
        bytes: Option<usize>,
    ) -> crate::storage::Result<(Value, Option<usize>)> {
        let (mut page, next) = context::history_page(&self.text, offset, bytes)?;
        page["status"] = json!("available");
        page["truncated"] = json!(self.truncated);
        page["encoding"] = json!(self.encoding);
        if next.is_some() {
            page["grant"] = json!(self.token);
        }
        let mut value = json!({"record": self.entry});
        value[self.scope.field.name()] = page;
        Ok((value, next))
    }
}

fn field_status(field: Field, status: &'static str) -> Value {
    let mut value = json!({});
    value[field.name()] = json!({"status":status});
    value
}
