use super::*;
use e_runtime::{
    operation::{DecisionKey, DecisionKind},
    ApprovalDecision, PermissionLevel,
};
use std::collections::HashSet;

const MAX_CALLS: usize = 4096;
const MAX_REVIEWS: usize = 32;
const MAX_REVIEW_PAYLOAD: usize = 256 * 1024;
const MAX_PATCH_REVIEWS: usize = 8;

#[derive(Default)]
pub(super) struct Reviews {
    seen: HashSet<Id>,
    serial: u64,
    pending: VecDeque<Review>,
    negatives: HashMap<u64, Negative>,
    patches: HashMap<String, Vec<ApprovalField>>,
    mcp: interaction::mcp::Calls,
    approval_ids: HashSet<String>,
}

struct Review {
    token: u64,
    wire_id: Id,
    decision: DecisionKey,
    item: String,
    kind: Kind,
    event: InteractionEvent,
    visible: bool,
    full_only: bool,
    reply: Option<Prepared>,
    stop_refused: bool,
}

struct Prepared {
    attempt: Attempt,
    approve: bool,
    level: Option<PermissionLevel>,
}

struct Negative {
    id: Id,
    thread: Option<String>,
    bytes: Vec<u8>,
}

impl Reviews {
    pub(super) fn validate(&self, target: Target, scope: Option<&Scope>) -> bool {
        self.pending.front().is_some_and(|r| {
            r.visible
                && !r.stop_refused
                && r.decision.owner.run.map(Target::Run) == Some(target)
                && matches!(scope, Some(Scope::Decision(decision)) if decision == &r.decision)
        })
    }

    pub(super) fn permitted(&self, session: &Session, attempt: Attempt) -> bool {
        self.pending.front().is_some_and(|r| {
            r.visible
                && !r.stop_refused
                && r.decision.owner.run == attempt.run
                && r.reply.as_ref().is_some_and(|reply| {
                    reply.attempt == attempt
                        && (!reply.approve
                            || reply.level == session.level()
                                && (!r.full_only || reply.level == Some(PermissionLevel::Full)))
                })
        })
    }

    fn reserve_call(&mut self, id: &Id) -> Result<u64> {
        if matches!(id, Id::Text(s) if !protocol::valid_id(s))
            || self.seen.len() >= MAX_CALLS
            || !self.seen.insert(id.clone())
        {
            return Err(fault(
                "Invalid, repeated or excessive Codex reverse request identity",
            ));
        }
        self.serial += 1; // bounded by MAX_CALLS; tokens are never reused
        Ok(self.serial)
    }

    fn claim_item(&mut self, method: &str, params: &Value) -> Option<String> {
        let item = params["itemId"]
            .as_str()
            .filter(|s| protocol::valid_id(s))?;
        if method == "item/commandExecution/requestApproval" && !params["approvalId"].is_null() {
            // Subcommands and stdin can share an item but not an approval ID.
            let id = params["approvalId"]
                .as_str()
                .filter(|s| protocol::valid_id(s))?;
            if !self.approval_ids.insert(id.into()) {
                return None;
            }
        }
        Some(item.into())
    }

    fn decline(&mut self, token: u64, id: &Id, method: &str, params: &Value) -> Result<Effect> {
        if self.negatives.len() >= e_runtime::CONTROL_CAPACITY {
            return Err(uncertain("Codex reverse refusal queue is full"));
        }
        let bytes = refusal_bytes(id, method)?;
        let thread = params["threadId"]
            .as_str()
            .filter(|s| protocol::valid_id(s))
            .map(str::to_owned);
        self.negatives.insert(
            token,
            Negative {
                id: id.clone(),
                thread,
                bytes,
            },
        );
        Ok(Effect::RefuseReverse {
            token,
            deadline: Instant::now() + RPC_TIMEOUT,
        })
    }

    pub(super) fn take_refusal(&mut self, token: u64) -> Result<Option<Vec<u8>>> {
        if let Some(negative) = self.negatives.remove(&token) {
            return Ok(Some(negative.bytes));
        }
        let Some(review) = self
            .pending
            .iter_mut()
            .find(|r| r.token == token && !r.stop_refused)
        else {
            return Ok(None);
        };
        // An earlier committed reply has already passed reply_written at this
        // writer boundary; do not send a second response for it.
        review.stop_refused = true;
        let response = match &review.kind {
            Kind::Approval(grant) => interaction::approval_response(grant, ApprovalDecision::Deny),
            Kind::Questions(_) => json!({"answers":{}}),
        };
        reply_bytes(&review.wire_id, response).map(Some)
    }

    pub(super) fn stop_tokens(&self, stop: Attempt) -> Vec<u64> {
        self.pending
            .iter()
            .filter(|r| r.decision.owner.run == stop.run && !r.stop_refused)
            .map(|r| r.token)
            .collect()
    }

    pub(super) fn resolved(
        &mut self,
        session: &Session,
        msg: &Value,
        stopping: bool,
    ) -> Result<sdk::Effects> {
        let resolved: Resolved = decode_value(msg.clone())?;
        self.negatives.retain(|_, n| {
            n.id != resolved.request_id || n.thread.as_ref() != Some(&resolved.thread_id)
        });
        if resolved.thread_id != &*session.thread {
            return Ok(vec![]);
        }
        Ok(self.withdraw("resolved", !stopping, |r| r.wire_id == resolved.request_id))
    }

    pub(super) fn item(
        &mut self,
        owner: Attempt,
        id: &str,
        item: &Value,
        completed: bool,
        stopping: bool,
    ) -> sdk::Effects {
        if completed || value_size(&item["arguments"]) <= MAX_REVIEW_PAYLOAD {
            self.mcp.observe(id, item, completed);
        }
        if completed {
            self.patches.remove(id);
            self.withdraw("item ended", !stopping, |r| {
                r.decision.owner == owner && r.item == id
            })
        } else {
            if self.patches.len() < MAX_PATCH_REVIEWS {
                if let Some(fields) = interaction::file_fields(item) {
                    self.patches.insert(id.into(), fields);
                }
            }
            vec![]
        }
    }

    pub(super) fn turn_ended(&mut self, owner: Attempt, stopped: bool) -> sdk::Effects {
        self.patches.clear();
        self.mcp = Default::default();
        self.approval_ids.clear();
        self.withdraw(
            if stopped { "interrupted" } else { "turn ended" },
            false,
            |r| r.decision.owner == owner,
        )
    }

    fn withdraw(
        &mut self,
        outcome: &str,
        promote: bool,
        mut matches: impl FnMut(&Review) -> bool,
    ) -> sdk::Effects {
        let mut effects = vec![];
        let mut head_removed = false;
        self.pending.retain(|r| {
            if !matches(r) {
                return true;
            }
            effects.push(Effect::Close(r.decision.clone()));
            if r.visible {
                head_removed = true;
                effects.push(Effect::Project(
                    r.decision.owner,
                    super::interaction(r.closed(outcome)),
                ));
            }
            false
        });
        if head_removed && promote {
            if let Some(next) = self.show_head() {
                effects.push(Effect::Project(
                    next.decision.owner,
                    super::interaction(next.event.clone()),
                ));
            }
        }
        effects
    }

    pub(super) fn reply_written(
        &mut self,
        decision: &DecisionKey,
        stopping: bool,
    ) -> Vec<InteractionEvent> {
        // A native resolution or tool terminal can reach the reader before the
        // writer's flush receipt. It already withdrew this exact review.
        let Some(index) = self.pending.iter().position(|r| r.decision == *decision) else {
            return vec![];
        };
        let review = self.pending.remove(index).expect("known review index");
        if !review.visible {
            return vec![];
        }
        let mut events = vec![review.closed("answered")];
        if !stopping {
            if let Some(next) = self.show_head() {
                events.push(next.event.clone());
            }
        }
        events
    }

    fn show_head(&mut self) -> Option<&Review> {
        let review = self.pending.front_mut()?;
        if review.stop_refused || std::mem::replace(&mut review.visible, true) {
            return None;
        }
        Some(review)
    }
}

impl Review {
    fn closed(&self, outcome: &str) -> InteractionEvent {
        match self.kind {
            Kind::Approval(_) => InteractionEvent::ApprovalWithdrawn {
                key: ApprovalKey {
                    binding: self.decision.owner.binding,
                    request_id: self.decision.request.clone(),
                },
            },
            Kind::Questions(_) => InteractionEvent::QuestionResolved {
                request_id: self.decision.request.clone(),
                outcome: outcome.into(),
            },
        }
    }
}

pub(super) fn receive(
    domain: Domain<'_>,
    view: &View<'_>,
    msg: Option<&Message>,
) -> Result<sdk::Effects> {
    let (Domain::Run(session, runs), Some(Message::Reverse { id, method, params })) = (domain, msg)
    else {
        unreachable!()
    };
    let token = runs.reviews.reserve_call(id)?;
    let active = runs.reverse_owner(session, view, params);
    let mut refusal = "incomplete, unsafe or unsupported Codex action or grant scope";
    if let Some((owner, native_auto)) = active.filter(|_| {
        !view.stopping()
            && session.sandbox.is_none()
            && (method == "item/tool/requestUserInput" || session.command_approvals)
            && runs.reviews.pending.len() < MAX_REVIEWS
            && value_size(params) <= MAX_REVIEW_PAYLOAD
    }) {
        let full = session.level() == Some(PermissionLevel::Full);
        let item = if !params["startedAtMs"].is_null() && !params["startedAtMs"].is_u64() {
            None
        } else if method != interaction::mcp::METHOD {
            runs.reviews.claim_item(method, params)
        } else if !full {
            refusal = "Codex MCP approval requires Full access";
            None
        } else {
            match runs.reviews.mcp.claim(params) {
                Ok(id) => {
                    refusal = "Codex MCP approval has an unsupported environment or request scope";
                    Some(id)
                }
                Err(reason) => {
                    refusal = reason;
                    None
                }
            }
        };
        if let Some(item) = item.filter(|id| !runs.completed_item(id)) {
            let request = format!("codex-{token}");
            let key = ApprovalKey {
                binding: owner.binding,
                request_id: request.clone(),
            };
            let fields = runs.reviews.patches.get(&item).map(Vec::as_slice);
            if let Some((kind, mut event)) = interaction::present(
                method,
                params,
                &request,
                &session.thread,
                key.clone(),
                fields,
                session.local_environment,
            )
            .or_else(|| {
                full.then(|| {
                    interaction::one_time_callback(
                        method,
                        params,
                        &request,
                        key,
                        session.local_environment,
                    )
                })
                .flatten()
            }) {
                let mut full_only = false;
                if let InteractionEvent::Approval {
                    review: Some(review),
                    ..
                } = &mut event
                {
                    full_only =
                        review.automation == Some(e_runtime::ToolOperation::CurrentRequestOnly);
                    if native_auto {
                        if let Some(e_runtime::ToolOperation::Command { exact, .. }) =
                            &mut review.automation
                        {
                            *exact = false;
                        }
                    }
                }
                let decision = DecisionKey {
                    owner,
                    request,
                    kind: match kind {
                        Kind::Approval(_) => DecisionKind::Tool,
                        Kind::Questions(_) => DecisionKind::Questions,
                    },
                };
                let mut effects = vec![Effect::Open(decision.clone())];
                let visible = runs.reviews.pending.is_empty();
                if visible {
                    effects.push(Effect::Project(owner, super::interaction(event.clone())));
                }
                runs.reviews.pending.push_back(Review {
                    token,
                    wire_id: id.clone(),
                    decision,
                    item,
                    kind,
                    event,
                    visible,
                    full_only,
                    reply: None,
                    stop_refused: false,
                });
                return Ok(effects);
            }
        }
    }
    let mut effects = vec![runs.reviews.decline(token, id, method, params)?];
    if let Some((key, _)) = active {
        let reason = if view.stopping() {
            "the Codex turn is being interrupted"
        } else if session.sandbox.is_some() || !session.command_approvals {
            "this Codex binding does not permit escalation"
        } else if runs.reviews.pending.len() >= MAX_REVIEWS {
            "the Codex review queue is full"
        } else if value_size(params) > MAX_REVIEW_PAYLOAD {
            "the Codex reverse request exceeds the protocol budget"
        } else {
            refusal
        };
        effects.push(Effect::Project(
            key,
            super::interaction(e_agent_adapter::permission::review_declined(reason)),
        ));
    }
    Ok(effects)
}

fn reply_bytes(id: &Id, response: Value) -> Result<Vec<u8>> {
    super::super::super::wire::encode(&json!({"id":id,"result":response}))
}

fn refusal_bytes(id: &Id, method: &str) -> Result<Vec<u8>> {
    match interaction::refusal_result(method) {
        Some(result) => reply_bytes(id, result),
        None => super::super::super::wire::encode(
            &json!({"id":id,"error":{"code":-32601,"message":"Unsupported Codex server request"}}),
        ),
    }
}

pub(super) fn decide(
    _: Context,
    lease: Lease<sdk::ToolDecision>,
    sdk::ToolDecision(key, decision): sdk::ToolDecision,
) -> sdk::Workflow {
    let approve = decision == ApprovalDecision::Approve;
    respond(
        lease,
        key.request_id,
        Some(key.binding),
        approve,
        move |kind| match kind {
            Kind::Approval(grant) => Ok(interaction::approval_response(grant, decision)),
            _ => Err(blocked("Codex decision is not a tool review")),
        },
    )
}

pub(super) fn answer(
    _: Context,
    lease: Lease<sdk::Answers>,
    sdk::Answers(id, answers): sdk::Answers,
) -> sdk::Workflow {
    respond(lease, id, None, false, move |kind| match kind {
        Kind::Questions(questions) => interaction::answers(questions, answers),
        _ => Err(blocked("Codex decision is not a question")),
    })
}

pub(super) fn cancel(
    _: Context,
    lease: Lease<sdk::CancelQuestions>,
    sdk::CancelQuestions(id): sdk::CancelQuestions,
) -> sdk::Workflow {
    respond(lease, id, None, false, |kind| match kind {
        Kind::Questions(_) => Ok(json!({"answers":{}})),
        _ => Err(blocked("Codex decision is not a question")),
    })
}

fn respond<Q: Send + 'static>(
    lease: Lease<Q>,
    id: String,
    binding: Option<e_runtime::Binding>,
    approve: bool,
    payload: impl FnOnce(&Kind) -> Result<Value> + Send + 'static,
) -> sdk::Workflow {
    Box::pin(async move {
        let result = (|| {
            let decision = lease.decision()?;
            if decision.request != id || binding.is_some_and(|b| b != decision.owner.binding) {
                return Err(blocked("Wrong Codex decision identity"));
            }
            lease.transition(|domain| {
                let Domain::Run(session, runs) = domain else {
                    unreachable!()
                };
                let level = session.level();
                let review = runs
                    .reviews
                    .pending
                    .front_mut()
                    .filter(|r| r.decision == decision && r.visible && !r.stop_refused)
                    .ok_or_else(|| blocked("Codex review is no longer pending"))?;
                if approve && review.full_only && level != Some(PermissionLevel::Full) {
                    return Err(blocked(
                        "Codex opaque one-time approval requires current Full access",
                    ));
                }
                let bytes = reply_bytes(&review.wire_id, payload(&review.kind)?)?;
                review.reply = Some(Prepared {
                    attempt: lease.key(),
                    approve,
                    level,
                });
                Ok(bytes)
            })?
        })();
        match result {
            Ok(bytes) => {
                if let Some(binding) = binding.filter(|_| crate::policy::trace_enabled()) {
                    eprintln!("codex policy binding={}:{} operation={} tool_reply_prepared approve={approve}", binding.instance, binding.epoch, lease.key().operation.0);
                }
                lease.reply_once(bytes, Instant::now() + RPC_TIMEOUT).await
            }
            Err(error) => lease.fail(error),
        }
    })
}
