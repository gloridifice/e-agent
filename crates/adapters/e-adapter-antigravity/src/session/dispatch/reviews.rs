use e_agent_acp::permission::Acp;
use e_runtime::operation::DecisionKind;

use super::*;

#[derive(Default)]
pub(super) struct State {
    next: u64,
    refusals: HashMap<u64, Negative>,
    answers: HashMap<DecisionKey, Answer>,
}

struct Negative {
    decision: Option<String>,
    message: Value,
}

struct Answer {
    owner: Attempt,
    requires_full: bool,
    declined: bool,
}

pub(super) fn value_bytes(v: &Value) -> usize {
    match v {
        Value::Array(a) => {
            a.capacity() * size_of::<Value>() + a.iter().map(value_bytes).sum::<usize>()
        }
        Value::Object(o) => o
            .iter()
            .map(|(key, value)| {
                8 * (size_of::<Value>() + size_of::<String>()) + key.capacity() + value_bytes(value)
            })
            .sum(),
        Value::String(s) => s.capacity(),
        _ => 0,
    }
}

impl State {
    pub(super) fn queue(
        &mut self,
        id: Value,
        decision: Option<String>,
        message: Option<Value>,
    ) -> sdk::Result<u64> {
        if self.refusals.len() >= MAX_PERMISSIONS + e_runtime::CONTROL_CAPACITY {
            return Err(uncertain());
        }
        self.next = self.next.checked_add(1).ok_or_else(uncertain)?;
        self.refusals.insert(
            self.next,
            Negative {
                message: message.unwrap_or_else(|| wire::permission_response(&id, None)),
                decision,
            },
        );
        Ok(self.next)
    }

    fn refuse(
        &mut self,
        id: Value,
        decision: Option<String>,
        message: Option<Value>,
    ) -> sdk::Result<Effect> {
        Ok(Effect::RefuseReverse {
            token: self.queue(id, decision, message)?,
            deadline: Instant::now() + WRITE_LIMIT,
        })
    }

    pub(super) fn take(&mut self, token: u64) -> sdk::Result<Option<Vec<u8>>> {
        let Some(n) = self.refusals.remove(&token) else {
            return Ok(None);
        };
        if let Some(request) = n.decision {
            self.answers
                .retain(|decision, _| decision.request != request);
        }
        encode(n.message).map(Some)
    }

    pub(super) fn new_prompt(&mut self) {
        self.answers.clear();
    }
}

pub(super) fn stale() -> RuntimeError {
    error(
        RuntimeErrorKind::Rejected,
        "This Antigravity permission is no longer pending",
    )
}

fn decision_key(owner: Attempt, review: &PendingPermission) -> DecisionKey {
    DecisionKey {
        owner,
        kind: DecisionKind::Tool,
        request: review.key.request_id.clone(),
    }
}

fn index(session: &Session, d: &DecisionKey) -> Option<usize> {
    session.permissions.iter().position(|review| {
        review.operation == Some(d.owner.operation)
            && review.key.binding == d.owner.binding
            && review.key.request_id == d.request
    })
}

pub(super) fn eligible<'a>(
    session: &'a Session,
    fg: &Option<Foreground>,
    d: &DecisionKey,
) -> Option<&'a PendingPermission> {
    fg.as_ref()
        .filter(|p| p.key == d.owner && p.stop.is_none())?;
    let i = index(session, d)?;
    session.permissions.get(i).filter(|r| {
        d.kind == DecisionKind::Tool
            && (i == 0 || session.standalone_full_access)
            && !session.settled.contains(&r.tool_id)
    })
}

pub(super) fn settlement_dependencies(
    session: &Session,
    reviews: &State,
    owner: Attempt,
    view: &View<'_>,
) -> sdk::Result<Vec<Step>> {
    let committed = |answer: &Answer| {
        view.step(answer.owner)
            .filter(|&step| view.step_committed(step))
    };
    if !view.stopping()
        && session.permissions.iter().any(|review| {
            reviews
                .answers
                .get(&decision_key(owner, review))
                .and_then(committed)
                .is_none()
        })
    {
        return Err(uncertain());
    }
    Ok(reviews
        .answers
        .iter()
        .filter_map(|(key, answer)| (key.owner == owner).then(|| committed(answer)).flatten())
        .collect())
}

pub(super) fn permitted(s: &super::State, key: Attempt) -> bool {
    s.reviews.answers.iter().any(|(decision, a)| {
        a.owner == key
            && eligible(&s.session, &s.foreground, decision).is_some()
            && (!a.requires_full || s.session.access_full())
    })
}

pub(super) fn call(d: Domain<'_>, view: &View<'_>, msg: Option<&Message>) -> sdk::Result<Effects> {
    let (Domain::Foreground(s), Some(Message::Reverse(id, method, params))) = (d, msg) else {
        return Err(uncertain());
    };
    let session = &mut s.session;
    let reviews = &mut s.reviews;
    if session.permission_ids.contains(id)
        || reviews.refusals.values().any(|n| &n.message["id"] == id)
    {
        return Ok(vec![]);
    }
    if method != "session/request_permission" {
        return Ok(vec![reviews.refuse(
            id.clone(),
            None,
            Some(refusal(id.clone(), method)),
        )?]);
    }
    let tracked = session.permission_ids.len() < 4096 && session.permission_ids.insert(id.clone());
    let Some(fg) = live_foreground(session, &mut s.foreground, view).filter(|_| {
        session.permission_review && !view.stopping() && params["sessionId"] == session.id
    }) else {
        return Ok(vec![reviews.refuse(id.clone(), None, None)?]);
    };
    if !tracked {
        return Ok(vec![
            reviews.refuse(id.clone(), None, None)?,
            decline(session, fg.key, "the permission ledger is full"),
        ]);
    }
    if params["toolCall"]["toolCallId"]
        .as_str()
        .is_some_and(|id| session.background.contains_key(id))
    {
        return Ok(vec![reviews.refuse(id.clone(), None, None)?]);
    }
    let request: Permission = match wire::decode(params.clone(), "permission request") {
        Ok(request) => request,
        Err(_) => {
            return Ok(vec![
                reviews.refuse(
                    id.clone(),
                    None,
                    Some(rpc_error(
                        id.clone(),
                        -32602,
                        "Invalid ACP permission request",
                    )),
                )?,
                decline(session, fg.key, "invalid Antigravity permission request"),
            ])
        }
    };
    let tool_id = &request.tool_call.tool_call_id;
    if !wire::valid_id(tool_id)
        || session.settled.contains(tool_id)
        || (!session.evidence.contains_key(tool_id) && session.evidence.len() >= MAX_OPEN_TOOLS)
        || (session.uncertain && !session.tools.contains_key(tool_id))
    {
        return Ok(vec![
            reviews.refuse(id.clone(), None, None)?,
            decline(
                session,
                fg.key,
                "the Antigravity permission has no live tool owner",
            ),
        ]);
    }
    let context = session.permission_context(params);
    let mut effects = vec![];
    if context.conflict && !session.standalone_full_access {
        effects.extend(withdraw(
            session,
            reviews,
            fg.key,
            |p| p.tool_id == request.tool_call.tool_call_id,
            true,
        )?);
    }
    let key = session.next_review_key(fg.key.binding)?;
    let (review, allowed) = match session.classify_permission(&request, &key, context) {
        Ok(value) => value,
        Err(reason) => {
            effects.push(reviews.refuse(id.clone(), None, None)?);
            effects.push(decline(session, fg.key, reason));
            return Ok(effects);
        }
    };
    admit(session, fg, &mut effects);
    let review = pending_permission(
        id.clone(),
        Some(fg.key.operation),
        &request,
        review,
        allowed,
    );
    let decision = decision_key(fg.key, &review);
    let first = session.permissions.is_empty();
    session.permissions.push_back(review);
    if session.standalone_full_access {
        effects.push(Effect::LocalToolDecision {
            decision,
            deadline: Instant::now() + WRITE_LIMIT,
        });
    } else {
        effects.push(Effect::Open(decision));
        if first {
            effects.push(status(session, Some(fg.key)));
            effects.push(interaction(fg.key, session.permissions[0].event.clone()));
        }
    }
    Ok(effects)
}

fn decline(session: &mut Session, key: Attempt, reason: &'static str) -> Effect {
    if let Some(prompt) = session.prompt.as_mut() {
        prompt.unanswered_decline = true;
    }
    interaction(key, e_agent_adapter::permission::review_declined(reason))
}

pub(super) fn withdraw(
    session: &mut Session,
    reviews: &mut State,
    owner: Attempt,
    matches: impl Fn(&PendingPermission) -> bool,
    send_negative: bool,
) -> sdk::Result<Effects> {
    let mut out = vec![];
    let head = session
        .permissions
        .front()
        .filter(|r| !session.standalone_full_access && matches(r))
        .map(|r| r.key.clone());
    while let Some(index) = session.permissions.iter().position(&matches) {
        let pending = session.permissions.remove(index).expect("matched review");
        out.push(Effect::Close(decision_key(owner, &pending)));
        if head.as_ref() == Some(&pending.key) {
            out.push(interaction(
                owner,
                InteractionEvent::ApprovalWithdrawn {
                    key: pending.key.clone(),
                },
            ));
        }
        if send_negative
            && !reviews
                .refusals
                .values()
                .any(|r| r.decision.as_deref() == Some(&pending.key.request_id))
        {
            out.push(reviews.refuse(pending.id, Some(pending.key.request_id), None)?);
        }
    }
    if head.is_some() {
        out.push(status(session, Some(owner)));
        out.extend(
            session
                .permissions
                .front()
                .map(|r| interaction(owner, r.event.clone())),
        );
    }
    Ok(out)
}

pub(super) fn decide(
    _: Context,
    lease: Lease<sdk::ToolDecision>,
    sdk::ToolDecision(key, choice): sdk::ToolDecision,
) -> sdk::Workflow {
    Box::pin(async move {
        let bytes = lease.decision().and_then(|d| {
            lease
                .transition(|domain| {
                    let Domain::Review(session, fg, state) = domain else {
                        return Err(uncertain());
                    };
                    let review = eligible(session, fg, &d)
                        .filter(|r| !session.standalone_full_access && r.key == key)
                        .ok_or_else(stale)?;
                    let conflict = Acp::declined(&review.event, ApprovalDecision::Deny);
                    let declined =
                        conflict && (choice == ApprovalDecision::Deny || !session.access_full());
                    let option = if declined {
                        None
                    } else if choice == ApprovalDecision::Approve {
                        Some(review.allowed_once.as_str())
                    } else {
                        review.reject_once.as_deref()
                    };
                    let bytes = encode(wire::permission_response(&review.id, option))?;
                    remember(state, d, lease.key(), conflict && !declined, declined)?;
                    Ok(bytes)
                })
                .and_then(|r| r)
        });
        match bytes {
            Ok(bytes) => lease.reply_once(bytes, Instant::now() + WRITE_LIMIT).await,
            Err(e) => lease.fail(e),
        }
    })
}

fn remember(
    state: &mut State,
    decision: DecisionKey,
    owner: Attempt,
    requires_full: bool,
    declined: bool,
) -> sdk::Result<()> {
    if state.answers.len() >= MAX_PERMISSIONS + e_runtime::CONTROL_CAPACITY {
        return Err(uncertain());
    }
    state.answers.insert(
        decision,
        Answer {
            owner,
            requires_full,
            declined,
        },
    );
    Ok(())
}

pub(super) fn standalone(d: Domain<'_>, owner: Attempt, key: &DecisionKey) -> sdk::Result<Vec<u8>> {
    let Domain::Review(session, fg, state) = d else {
        return Err(uncertain());
    };
    let review = eligible(session, fg, key)
        .filter(|_| session.standalone_full_access)
        .ok_or_else(stale)?;
    let bytes = encode(wire::permission_response(
        &review.id,
        Some(&review.allowed_once),
    ))?;
    remember(state, key.clone(), owner, true, false)?;
    Ok(bytes)
}

pub(super) fn written(d: Domain<'_>, key: &DecisionKey) -> sdk::Result<Vec<InteractionEvent>> {
    let Domain::Review(session, fg, state) = d else {
        return Err(uncertain());
    };
    let answer = state.answers.remove(key).ok_or_else(uncertain)?;
    state
        .refusals
        .retain(|_, n| n.decision.as_deref() != Some(&key.request));
    let Some(i) = index(session, key) else {
        return Ok(vec![]);
    };
    let review = session.permissions.remove(i).expect("matched review");
    if session.standalone_full_access {
        return Ok(vec![]);
    }
    let mut events = vec![InteractionEvent::ApprovalWithdrawn { key: review.key }];
    if answer.declined {
        if let Some(p) = session.prompt.as_mut() {
            p.unanswered_decline = true;
        }
        events.push(e_agent_adapter::permission::review_declined(
            "conflicting Antigravity tool evidence",
        ));
    }
    if fg.as_ref().is_some_and(|p| p.stop.is_none()) {
        events.extend(session.permissions.front().map(|r| r.event.clone()));
    }
    Ok(events)
}
