use e_runtime::{
    agent::{InteractionEvent, ToolCapability},
    ApprovalDecision, ApprovalKey,
};
use serde::Deserialize;

use super::*;
use crate::protocol::ExtensionUiResponse;

pub(super) const DECIDE: Handler<Pi, ToolDecision> = Handler {
    start: decide,
    register: |hooks| {
        hooks.handle(Selector::ToolReceipt, receipt);
        transfer_hooks(hooks);
    },
};

pub(super) struct State {
    tag: Option<String>,
    pending: Option<Pending>,
}

struct Pending {
    key: DecisionKey,
    session: String,
    call: String,
    nonce: String,
    answer: Option<(Attempt, bool)>,
    resolved: bool,
}

impl State {
    pub fn new(tag: Option<String>) -> Self {
        Self { tag, pending: None }
    }
    pub fn tag(&self) -> Option<&str> {
        self.tag.as_deref()
    }
    pub fn tracks(&self, id: Option<&str>) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| !p.resolved && id == Some(p.key.request.as_str()))
    }
    pub fn matches(&self, key: &DecisionKey) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| &p.key == key && !p.resolved)
    }
    pub fn permits(&self, key: Attempt, session: &str) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            p.session == session && !p.resolved && p.answer.is_some_and(|(answer, _)| answer == key)
        })
    }

    pub fn open(&mut self, owner: Attempt, session: &str, record: &RpcRecord) -> Result<Effects> {
        let request = protocol::extension_ui_request(record).map_err(|_| uncertain())?;
        if self.tag().is_none()
            || request.title.as_deref() != self.tag()
            || request.method != "confirm"
            || request.id.len() > 256
            || request.id.trim().is_empty()
            || request.id.chars().any(char::is_control)
            || self.pending.as_ref().is_some_and(|p| !p.resolved)
        {
            return Err(uncertain());
        }
        let key = DecisionKey {
            owner,
            kind: DecisionKind::Tool,
            request: request.id.clone(),
        };
        let call = crate::permission::Handler::parse_call(
            request.message.as_deref().ok_or_else(uncertain)?,
        )
        .ok_or_else(uncertain)?;
        let tool_call_id = call.id.clone();
        let nonce = call
            .nonce
            .clone()
            .filter(|nonce| {
                nonce.len() == 36
                    && nonce
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
            })
            .ok_or_else(uncertain)?;
        let (label, review) =
            crate::permission::Handler::review(approval_key(&key), call).ok_or_else(uncertain)?;
        self.pending = Some(Pending {
            key: key.clone(),
            session: session.to_owned(),
            call: tool_call_id,
            nonce,
            answer: None,
            resolved: false,
        });
        let fact = agent(AgentEvent::Interaction(InteractionEvent::Approval {
            id: request.id,
            capability: ToolCapability::Generic,
            label,
            reason: String::new(),
            review: Some(review),
        }));
        Ok(vec![Effect::Open(key), Effect::Project(owner, fact)])
    }

    pub fn retire(&mut self, owner: Attempt) -> Effects {
        let Some(p) = self
            .pending
            .as_mut()
            .filter(|p| !p.resolved && p.key.owner == owner)
        else {
            return vec![];
        };
        p.resolved = true;
        vec![
            Effect::Close(p.key.clone()),
            Effect::Project(owner, withdrawn(&p.key)),
        ]
    }

    pub fn tool_finished(&mut self, owner: Attempt, record: &RpcRecord) -> Effects {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| record.string("toolCallId") == Some(&p.call))
        {
            self.retire(owner)
        } else {
            vec![]
        }
    }
}

fn approval_key(key: &DecisionKey) -> ApprovalKey {
    ApprovalKey {
        binding: key.owner.binding,
        request_id: key.request.clone(),
    }
}

fn withdrawn(key: &DecisionKey) -> Fact {
    agent(AgentEvent::Interaction(
        InteractionEvent::ApprovalWithdrawn {
            key: approval_key(key),
        },
    ))
}

fn decide(
    _: Context<Pi>,
    lease: OpLease<Pi, ToolDecision>,
    ToolDecision(key, answer): ToolDecision,
) -> Workflow {
    Box::pin(async move {
        let frame = lease.transition(|d| {
            let DomainState::Review(state) = d.feature else {
                return Err(stale());
            };
            let attempt = lease.key();
            let p = state
                .pending
                .as_mut()
                .filter(|p| {
                    !p.resolved
                        && p.key.owner.run == attempt.run
                        && p.session == d.wire.session
                        && approval_key(&p.key) == key
                })
                .ok_or_else(stale)?;
            let confirmed = answer == ApprovalDecision::Approve;
            let mut bytes = serde_json::to_vec(&RpcCommand::ExtensionUiResponse {
                id: key.request_id,
                response: ExtensionUiResponse::Confirmed { confirmed },
            })
            .map_err(|_| stale())?;
            bytes.push(b'\n');
            p.answer = Some((attempt, confirmed));
            Ok(Frame {
                bytes,
                deadline: Instant::now() + Duration::from_secs(10),
                rpc: None,
            })
        });
        match frame.and_then(|frame| frame) {
            Ok(frame) => lease.stage_and_transfer(frame).await,
            Err(error) => lease.fail(error),
        }
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    id: String,
    nonce: String,
    allowed: bool,
}

fn receipt(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Review(state) = d.feature else {
        return Err(uncertain());
    };
    let record = record.ok_or_else(uncertain)?;
    let text = record
        .string("statusText")
        .filter(|text| text.len() <= 2048)
        .ok_or_else(uncertain)?;
    let receipt: Receipt = serde_json::from_str(text).map_err(|_| uncertain())?;
    let Some(p) = state.pending.as_mut().filter(|p| {
        !p.resolved
            && p.call == receipt.id
            && p.nonce == receipt.nonce
            && p.session == d.wire.session
    }) else {
        return Ok(vec![]);
    };
    let Some((key, allowed)) = p.answer.filter(|(key, _)| view.committed(*key)) else {
        // Native abort can close the hook without the host answering it.
        if receipt.allowed {
            return Err(uncertain());
        }
        return Ok(vec![]);
    };
    p.resolved = true;
    let mut effects = vec![Effect::Prove(view.step(key).ok_or_else(uncertain)?)];
    if allowed == receipt.allowed {
        effects.push(Effect::Terminal(key, withdrawn(&p.key)));
    } else if receipt.allowed {
        return Err(uncertain());
    } else {
        effects.push(Effect::Project(key, withdrawn(&p.key)));
        effects.push(Effect::Terminal(
            key,
            Fact::Refused(Refusal::Failed(rejected(
                "Pi cancelled the one-time tool request",
            ))),
        ));
    }
    Ok(effects)
}
