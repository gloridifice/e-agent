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
const INVALID_REQUEST: &str = "incomplete, unsafe or unsupported Codex action or grant scope";

#[derive(Default)]
pub(super) struct Reviews {
    // Issued decisions cannot be replayed even after the turn or the review closes.
    issued: HashSet<Id>,
    // Only calls without an issued decision can age out of this duplicate filter.
    recent_refusals: VecDeque<Id>,
    reported: HashSet<&'static str>,
    serial: u64,
    pending: VecDeque<Review>,
    items: HashMap<String, ItemState>,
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

    fn claim(
        &mut self,
        session: &Session,
        method: &str,
        params: &Value,
        key: ApprovalKey,
    ) -> std::result::Result<(String, Kind, InteractionEvent), &'static str> {
        if !params["startedAtMs"].is_null() && !params["startedAtMs"].is_u64() {
            return Err(INVALID_REQUEST);
        }
        let full = session.level() == Some(PermissionLevel::Full);
        if method == interaction::mcp::METHOD {
            // Untracked calls can make even a retained MCP identity ambiguous.
            if self.items.len() >= MAX_CALLS {
                return Err(INVALID_REQUEST);
            }
            return self.mcp.claim(params, key, full, session.local_environment);
        }
        let item = params["itemId"]
            .as_str()
            .filter(|s| protocol::valid_id(s))
            .ok_or(INVALID_REQUEST)?;
        match self.items.get(item) {
            Some(ItemState::Completed) => return Err("the Codex item has ended"),
            None if self.items.len() >= MAX_CALLS => return Err(INVALID_REQUEST),
            _ => {}
        }
        let (kind, event) = interaction::present(
            method,
            params,
            &session.thread,
            &key,
            self.patches.get(item).map(Vec::as_slice),
            session.local_environment,
        )
        .or_else(|| {
            if !full {
                return None;
            }
            interaction::one_time_callback(method, params, key, session.local_environment)
        })
        .ok_or(INVALID_REQUEST)?;

        if method == "item/commandExecution/requestApproval" && !params["approvalId"].is_null() {
            // Subcommands and stdin can share an item but not an approval ID.
            let id = params["approvalId"]
                .as_str()
                .filter(|s| protocol::valid_id(s))
                .ok_or(INVALID_REQUEST)?;
            if !self.approval_ids.insert(id.into()) {
                return Err(INVALID_REQUEST);
            }
        }
        self.items.entry(item.into()).or_insert(ItemState::Observed);
        Ok((item.into(), kind, event))
    }

    fn decline(
        &mut self,
        token: u64,
        id: &Id,
        method: &str,
        params: &Value,
    ) -> Result<Option<Effect>> {
        if self.recent_refusals.len() == MAX_REVIEWS {
            self.recent_refusals.pop_front();
        }
        self.recent_refusals.push_back(id.clone());
        if self.negatives.len() >= e_runtime::CONTROL_CAPACITY {
            return Ok(None);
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
        Ok(Some(Effect::RefuseReverse {
            token,
            deadline: Instant::now() + RPC_TIMEOUT,
        }))
    }

    pub(super) fn discard_refusal(&mut self, token: u64) -> bool {
        self.negatives.remove(&token).is_some()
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
        resolved: &Resolved,
        stopping: bool,
    ) -> sdk::Effects {
        self.negatives.retain(|_, n| {
            n.id != resolved.request_id || n.thread.as_ref() != Some(&resolved.thread_id)
        });
        if resolved.thread_id != *session.thread {
            return vec![];
        }
        self.withdraw("resolved", !stopping, |r| r.wire_id == resolved.request_id)
    }

    pub(super) fn item(
        &mut self,
        owner: Attempt,
        id: &str,
        item: &Value,
        completed: bool,
        stopping: bool,
    ) -> sdk::Effects {
        // Only tools and callbacks reserve identities. A terminal notice for a
        // known identity still retires it even if its reported type changed.
        let known = self.items.contains_key(id);
        if !(item["type"].as_str().is_some_and(protocol::tool_item) || completed && known) {
            return vec![];
        }
        if known || self.items.len() < MAX_CALLS {
            let state = self.items.entry(id.into()).or_insert(ItemState::Observed);
            if *state == ItemState::Completed || !completed && *state == ItemState::Started {
                return vec![];
            }
            *state = if completed {
                ItemState::Completed
            } else {
                ItemState::Started
            };
        } else if !completed {
            return vec![];
        }
        if completed {
            self.mcp.end(id);
            self.patches.remove(id);
            self.withdraw("item ended", !stopping, |r| {
                r.decision.owner == owner && r.item == id
            })
        } else {
            self.mcp.start(
                id,
                item,
                value_size(&item["arguments"]) <= MAX_REVIEW_PAYLOAD,
            );
            if self.patches.len() < MAX_PATCH_REVIEWS {
                if let Some(fields) = interaction::file_fields(item) {
                    self.patches.insert(id.into(), fields);
                }
            }
            vec![]
        }
    }

    pub(super) fn turn_ended(&mut self, owner: Attempt, stopped: bool) -> sdk::Effects {
        self.items.clear();
        self.patches.clear();
        self.mcp = Default::default();
        self.approval_ids.clear();
        self.reported.clear();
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
    let reviews = &mut runs.reviews;
    if reviews.issued.contains(id)
        || reviews.recent_refusals.contains(id)
        || reviews.negatives.values().any(|n| &n.id == id)
    {
        return Ok(vec![]);
    }
    let token = reviews
        .serial
        .checked_add(1)
        .ok_or_else(|| fault("Codex request IDs exhausted"))?;
    reviews.serial = token;
    let active = runs.reverse_owner(session, view, params);
    let mut refusal = INVALID_REQUEST;
    if let Some((owner, native_auto)) = active.filter(|_| {
        !view.stopping()
            && session.sandbox.is_none()
            && (method == "item/tool/requestUserInput" || session.command_approvals)
            && runs.reviews.pending.len() < MAX_REVIEWS
            && runs.reviews.issued.len() < MAX_CALLS
            && value_size(params) <= MAX_REVIEW_PAYLOAD
    }) {
        let request = format!("codex-{token}");
        let key = ApprovalKey {
            binding: owner.binding,
            request_id: request.clone(),
        };
        match runs.reviews.claim(session, method, params, key) {
            Err(reason) => refusal = reason,
            Ok((item, kind, mut event)) => {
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
                runs.reviews.issued.insert(id.clone());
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
    let mut effects = vec![];
    let Some(negative) = runs.reviews.decline(token, id, method, params)? else {
        // Even requests without a turn ID can fill the binding's refusal queue.
        const BLOCKED: &str = "Some Codex requests could not be answered. No approval was granted.";
        if let Some(key) = view.active(Slot::Prompt).find(|key| view.committed(*key)) {
            if runs.reviews.reported.insert(BLOCKED) {
                effects.push(Effect::Project(
                    key,
                    super::interaction(InteractionEvent::Error {
                        code: e_agent_adapter::permission::REVIEW_DECLINED.into(),
                        message: BLOCKED.into(),
                    }),
                ));
            }
        }
        return Ok(effects);
    };
    effects.push(negative);
    if let Some((key, _)) = active {
        let reason = if view.stopping() {
            "the Codex turn is being interrupted"
        } else if session.sandbox.is_some() || !session.command_approvals {
            "this Codex binding does not permit escalation"
        } else if runs.reviews.pending.len() >= MAX_REVIEWS {
            "the Codex review queue is full"
        } else if runs.reviews.issued.len() >= MAX_CALLS {
            "the Codex decision identity budget is full"
        } else if value_size(params) > MAX_REVIEW_PAYLOAD {
            "the Codex reverse request exceeds the protocol budget"
        } else {
            refusal
        };
        if runs.reviews.reported.insert(reason) {
            effects.push(Effect::Project(
                key,
                super::interaction(e_agent_adapter::permission::review_declined(reason)),
            ));
        }
    }
    Ok(effects)
}

fn reply_bytes(id: &Id, response: Value) -> Result<Vec<u8>> {
    super::super::super::wire::encode(&json!({"id":id,"result":response}))
}

fn refusal_bytes(id: &Id, method: &str) -> Result<Vec<u8>> {
    use super::super::super::wire;
    wire::encode(&wire::refusal(id, method))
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
