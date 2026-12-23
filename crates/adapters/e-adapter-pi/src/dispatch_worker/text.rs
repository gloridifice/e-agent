use serde::Deserialize;
use serde_json::json;

use super::*;

pub(super) use crate::protocol::TEXT_COMMAND as COMMAND;
pub(super) const STATUS: &str = "pie-btw-v1";
pub(super) const GENERATE: Handler<Pi, Generate> = Handler {
    start,
    register: |hooks| {
        hooks.handle(Selector::PrivateText, status);
        hooks.response(response);
        transfer_hooks(hooks);
    },
};

pub(super) struct State {
    available: bool,
    pending: Option<Pending>,
}

struct Pending {
    key: Attempt,
    job: u64,
    native: String,
    ack: bool,
    reply: Option<Option<String>>,
}

impl State {
    pub fn new(available: bool) -> Self {
        Self {
            available,
            pending: None,
        }
    }
    pub fn permits(&self, key: Attempt) -> bool {
        self.available && self.pending.as_ref().is_some_and(|p| p.key == key)
    }
}

fn start(
    _: Context<Pi>,
    lease: OpLease<Pi, Generate>,
    Generate {
        id,
        instruction,
        text,
        max_tokens,
    }: Generate,
) -> Workflow {
    Box::pin(async move {
        if instruction.len() > 65_536
            || text.len() > 65_536
            || text.trim().is_empty()
            || !(1..=2048).contains(&max_tokens)
        {
            return lease.fail(rejected("Invalid Pi private generation request"));
        }
        let frame = lease.transition(|d| {
            let DomainState::Text(state) = d.feature else { return Err(stale()); };
            if !state.available { return Ok(None); }
            let native = format!("pie-btw-{}", d.wire.next_id.checked_add(1).ok_or_else(uncertain)?);
            let payload = json!({"id": native, "sessionId": d.wire.session, "question": text, "instruction": instruction, "maxTokens": max_tokens});
            let cmd = RpcCommand::Prompt { id: None, message: format!("/{COMMAND} {payload}"), streaming_behavior: None };
            let frame = d.wire.frame(cmd, Duration::from_secs(15))?;
            state.pending = Some(Pending { key: lease.key(), job: id, native, ack: false, reply: None });
            Ok(Some(frame))
        });
        match frame.and_then(|frame| frame) {
            Ok(Some(frame)) => lease.stage_and_transfer(frame).await,
            Ok(None) => lease.finish(unavailable(HoldReason::NotReady(Condition::NativeTarget))),
            Err(error) => lease.fail(error),
        }
    })
}

fn response(d: Domain<'_>, view: &View<'_, Pi>, record: Option<&RpcRecord>) -> Result<Effects> {
    let DomainState::Text(state) = d.feature else {
        return Err(uncertain());
    };
    let step = response_step(view)?;
    let p = state
        .pending
        .as_mut()
        .filter(|p| p.key == step.key)
        .ok_or_else(uncertain)?;
    let record = record.ok_or_else(uncertain)?;
    if record.bool("success") == Some(false) && p.reply.is_none() {
        p.reply = Some(None);
    } else if record.bool("success") != Some(true)
        || record.field("data").and_then(|d| d["disposition"].as_str()) != Some("handled")
    {
        return Err(uncertain());
    }
    p.ack = true;
    finish(p, view)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    id: String,
    session_id: String,
    ok: bool,
    text: String,
}

fn status(d: Domain<'_>, view: &View<'_, Pi>, record: Option<&RpcRecord>) -> Result<Effects> {
    let DomainState::Text(state) = d.feature else {
        return Err(uncertain());
    };
    let Some(p) = state.pending.as_mut().filter(|p| view.committed(p.key)) else {
        return Ok(vec![]);
    };
    let raw = record
        .and_then(|r| r.string("statusText"))
        .ok_or_else(uncertain)?;
    if raw.len() > 512 * 1024 {
        return Err(uncertain());
    }
    let answer: Answer = serde_json::from_str(raw).map_err(|_| uncertain())?;
    if answer.id != p.native || answer.session_id != d.wire.session {
        return Ok(vec![]);
    }
    if answer.text.len() > 65_536 {
        return Err(uncertain());
    }
    let answer = answer.ok.then_some(answer.text);
    if p.reply.as_ref().is_some_and(|old| *old != answer) {
        return Err(uncertain());
    }
    p.reply = Some(answer);
    finish(p, view)
}

fn finish(p: &mut Pending, view: &View<'_, Pi>) -> Result<Effects> {
    if !p.ack {
        return Ok(vec![]);
    }
    let Some(text) = p.reply.take() else {
        return Ok(vec![]);
    };
    Ok(vec![
        Effect::Prove(view.step(p.key).ok_or_else(uncertain)?),
        Effect::Terminal(p.key, agent(AgentEvent::GeneratedText { id: p.job, text })),
    ])
}
