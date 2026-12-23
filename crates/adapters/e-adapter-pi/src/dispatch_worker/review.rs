use std::collections::HashMap;

use e_runtime::{
    agent::{InteractionEvent, ToolCapability},
    ApprovalDecision, ApprovalField, ApprovalKey,
};
use serde::Deserialize;

use super::*;
use crate::protocol::ExtensionUiResponse;

pub(super) const DECIDE: Handler<Pi, ToolDecision> = Handler {
    start: decide,
    register: |hooks| {
        hooks.handle(Selector::ToolReceipt, receipt);
        hooks.handle(Selector::BackgroundCommand, background_command);
        hooks.handle(Selector::BackgroundApproval, background_approval);
        transfer_hooks(hooks);
    },
};

pub(super) struct State {
    tag: Option<String>,
    pending: Option<Pending>,
    commands: HashMap<String, String>,
}

struct Pending {
    key: DecisionKey,
    session: String,
    call: String,
    nonce: String,
    task: Option<String>,
    expires: Option<Instant>,
    answer: Option<(Attempt, bool)>,
    resolved: bool,
}

impl Pending {
    fn live(&self) -> bool {
        !self.resolved && self.expires.is_none_or(|due| Instant::now() < due)
    }
}

impl State {
    pub fn new(tag: Option<String>) -> Self {
        Self {
            tag,
            pending: None,
            commands: HashMap::new(),
        }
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
            .is_some_and(|p| &p.key == key && p.live())
    }
    pub fn permits(&self, key: Attempt, session: &str) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            p.session == session && p.live() && p.answer.is_some_and(|(answer, _)| answer == key)
        })
    }
    pub fn background_active(&self) -> bool {
        !self.commands.is_empty()
    }
    pub fn background_tool(&self, record: &RpcRecord) -> bool {
        matches!(
            record.kind.as_str(),
            "tool_execution_start" | "tool_execution_end"
        ) && record.string("toolName") == Some("bash")
            && record
                .string("parentToolCallId")
                .is_some_and(|call| self.commands.contains_key(call))
    }
    pub fn open(&mut self, owner: Attempt, session: &str, record: &RpcRecord) -> Result<Effects> {
        self.open_review(owner.binding, Some(owner), session, record)
    }
    fn open_review(
        &mut self,
        binding: Binding,
        owner: Option<Attempt>,
        session: &str,
        record: &RpcRecord,
    ) -> Result<Effects> {
        let request = protocol::extension_ui_request(record).map_err(|_| uncertain())?;
        let title = if owner.is_none() {
            request
                .title
                .as_deref()
                .and_then(|title| title.strip_suffix("-background"))
        } else {
            request.title.as_deref()
        };
        if self.tag().is_none()
            || title != self.tag()
            || request.method != "confirm"
            || !reverse::identity(&request.id)
            || self.pending.as_ref().is_some_and(|p| !p.resolved)
        {
            return Err(uncertain());
        }
        let key = match owner {
            Some(owner) => DecisionKey {
                owner,
                kind: DecisionKind::Tool,
                request: request.id.clone(),
            },
            None => DecisionKey::background_tool(binding, request.id.clone()),
        };
        let call = crate::permission::Handler::parse_call(
            request.message.as_deref().ok_or_else(uncertain)?,
        )
        .ok_or_else(uncertain)?;
        let tool_call_id = call.id.clone();
        let task = call.background.clone();
        match (&task, owner) {
            (None, Some(_)) => {}
            (Some(task), None)
                if call.tool == "bash"
                    && tool_call_id
                        .rsplit_once('/')
                        .is_some_and(|(parent, serial)| {
                            self.commands.get(parent) == Some(task)
                                && serial.parse::<u32>().is_ok_and(|n| n > 0)
                        }) => {}
            _ => return Err(uncertain()),
        }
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
        let (label, mut review) =
            crate::permission::Handler::review(approval_key(&key), call).ok_or_else(uncertain)?;
        if let Some(task) = &task {
            review.fields.push(ApprovalField {
                label: "Background task".into(),
                value: task.clone(),
            });
        }
        self.pending = Some(Pending {
            key: key.clone(),
            session: session.to_owned(),
            call: tool_call_id,
            nonce,
            expires: task
                .as_ref()
                .map(|_| Instant::now() + Duration::from_secs(120)),
            task,
            answer: None,
            resolved: false,
        });
        let event = InteractionEvent::Approval {
            id: request.id,
            capability: ToolCapability::Generic,
            label,
            reason: String::new(),
            review: Some(review),
        };
        Ok(match owner {
            Some(owner) => vec![
                Effect::Open(key),
                Effect::Project(owner, agent(AgentEvent::Interaction(event))),
            ],
            None => vec![Effect::OpenBackgroundApproval(key, event)],
        })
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

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Start,
    End,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandMarker {
    session: String,
    task_id: String,
    call: String,
    phase: Phase,
}

fn background_command(
    d: super::Domain<'_>,
    _: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Review(state, _) = d.feature else {
        return Err(uncertain());
    };
    let json = record
        .and_then(|r| r.string("statusText"))
        .filter(|text| text.len() <= 2048)
        .ok_or_else(uncertain)?;
    let marker: CommandMarker = serde_json::from_str(json).map_err(|_| uncertain())?;
    if marker.session != d.wire.session
        || !reverse::identity(&marker.call)
        || marker.task_id.len() != 32
        || !marker.task_id.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(uncertain());
    }
    match marker.phase {
        Phase::Start
            if state.commands.len() < 64
                && !state.commands.contains_key(&marker.call)
                && !state.commands.values().any(|task| *task == marker.task_id) =>
        {
            state.commands.insert(marker.call, marker.task_id);
        }
        Phase::End
            if state.commands.get(&marker.call) == Some(&marker.task_id)
                && !state
                    .pending
                    .as_ref()
                    .is_some_and(|p| !p.resolved && p.task.as_ref() == Some(&marker.task_id)) =>
        {
            state.commands.remove(&marker.call);
        }
        _ => return Err(uncertain()),
    }
    Ok(vec![])
}

fn background_approval(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Review(state, reverse) = d.feature else {
        return Err(uncertain());
    };
    let record = record.ok_or_else(uncertain)?;
    if reverse.tracks(record.string("id")) {
        return Err(uncertain());
    }
    match state.open_review(view.binding(), None, &d.wire.session, record) {
        Ok(effects) => Ok(effects),
        Err(_) if !state.tracks(record.string("id")) => reverse.refuse(record),
        Err(error) => Err(error),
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
        let decision = match lease.decision() {
            Ok(key) => key,
            Err(error) => return lease.fail(error),
        };
        let frame = lease.transition(|d| {
            let DomainState::Review(state, _) = d.feature else {
                return Err(stale());
            };
            let attempt = lease.key();
            let p = state
                .pending
                .as_mut()
                .filter(|p| {
                    p.live()
                        && p.key == decision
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
            let mut deadline = Instant::now() + Duration::from_secs(10);
            if let Some(due) = p.expires {
                deadline = deadline.min(due)
            }
            Ok(Frame {
                bytes,
                deadline,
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
    let DomainState::Review(state, _) = d.feature else {
        return Err(uncertain());
    };
    let text = record
        .and_then(|r| r.string("statusText"))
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
        if receipt.allowed {
            return Err(uncertain());
        }
        if p.task.is_some() {
            p.resolved = true;
            return Ok(vec![Effect::CloseBackgroundApproval(p.key.clone())]);
        }
        // Foreground withdrawals are ordered with their run/tool settlement.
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
