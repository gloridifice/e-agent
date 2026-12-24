use e_runtime::agent::{TimelineFact, TimelineRecord};
use serde_json::json;

use super::*;

pub(super) use crate::protocol::STEER_COMMAND as COMMAND;
pub(super) const CUSTOM: &str = "pie-shared-steer";
const LIMIT: Duration = e_agent_kernel::timing::CONTROL_TIMEOUT;

pub(super) const STEER: Handler<Pi, Steer> = Handler {
    start: steer,
    register: register_steer,
};
pub(super) const WITHDRAW: Handler<Pi, Withdraw> = Handler {
    start: withdraw,
    register: register_withdraw,
};

pub(super) struct State {
    available: bool,
    pending: Option<Pending>,
    withdrawal: Option<Withdrawal>,
}

struct Pending {
    key: Attempt,
    nonce: String,
    text: String,
    ack: bool,
    proven: bool,
    admission: Option<Admission>,
    echo: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Admission {
    Sending,
    Deferred,
}

struct Withdrawal {
    key: Attempt,
    target: OperationId,
    nonce: String,
    ack: bool,
    result: Option<Disposition>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Disposition {
    Withdrawn,
    TooLate,
}

impl State {
    pub fn new(available: bool) -> Self {
        Self {
            available,
            pending: None,
            withdrawal: None,
        }
    }
    pub fn available(&self) -> bool {
        self.available
    }
    pub fn permits(&self, key: Attempt) -> bool {
        self.available && self.pending.as_ref().is_some_and(|p| p.key == key)
    }
    pub fn permits_withdraw(&self, key: Attempt) -> bool {
        self.withdrawal.as_ref().is_some_and(|w| {
            w.key == key
                && self.pending.as_ref().is_some_and(|p| {
                    p.nonce == w.nonce && !p.echo && p.admission != Some(Admission::Deferred)
                })
        })
    }
    pub fn linked_ready(&self, view: &View<'_, Pi>, run: Attempt, stopped: bool) -> bool {
        let steer = view
            .active(Slot::Steer)
            .find(|key| key.run == run.run && view.committed(*key));
        let withdraw = view
            .active(Slot::Withdraw)
            .find(|key| key.run == run.run && view.committed(*key));
        steer.is_none_or(|key| {
            self.pending
                .as_ref()
                .is_some_and(|p| p.key == key && p.proven)
        }) && withdraw.is_none_or(|key| {
            self.withdrawal
                .as_ref()
                .is_some_and(|w| w.key == key && w.ack && (w.result.is_some() || stopped))
        })
    }
}

fn register_steer(hooks: &mut Hooks<Pi>) {
    hooks.handle(Selector::SteerStatus, notice);
    hooks.handle(Selector::SteerMessage, notice);
    hooks.response(steer_ack);
    hooks.observe(steer_settlement);
    transfer_hooks(hooks);
}

fn register_withdraw(hooks: &mut Hooks<Pi>) {
    hooks.response(withdraw_ack);
    hooks.observe(withdraw_result);
    hooks.transferable(accepted);
    hooks.on_timeout(expiration);
    hooks.on_cleanup(expiration);
}

fn steer(_: Context<Pi>, lease: OpLease<Pi, Steer>, Steer(input): Steer) -> Workflow {
    Box::pin(async move {
        let Some(text) = input.plain_text().filter(|text| !text.trim().is_empty()) else {
            return lease.fail(rejected("Pi steering requires nonempty text"));
        };
        let mut random = [0; 16];
        if getrandom::fill(&mut random).is_err() {
            return lease.fail(rejected("Could not allocate a Pi steering ID"));
        }
        let nonce = format!("e-steer-{:032x}", u128::from_be_bytes(random));
        let frame = lease.transition(|d| {
            let DomainState::Steering(state) = d.feature else {
                return Err(stale());
            };
            if !state.available {
                return Err(stale());
            }
            let cmd = command(json!({"id": nonce, "text": text}));
            let frame = d.wire.frame(cmd, LIMIT)?;
            state.pending = Some(Pending {
                key: lease.key(),
                nonce,
                text: text.to_owned(),
                ack: false,
                proven: false,
                admission: None,
                echo: false,
            });
            Ok(frame)
        });
        match frame.and_then(|frame| frame) {
            Ok(frame) => lease.stage_and_transfer(frame).await,
            Err(error) => lease.fail(error),
        }
    })
}

fn withdraw(_: Context<Pi>, lease: OpLease<Pi, Withdraw>, req: Withdraw) -> Workflow {
    Box::pin(async move {
        if !req.approved_group {
            return lease.finish(Fact::ReviewRequired {
                target: req.target,
                group: true,
            });
        }
        let lease = match lease.revoke_unwritten() {
            Ok(finish) => return finish,
            Err(lease) => lease,
        };
        let frame = lease.transition(|d| {
            let DomainState::Steering(state) = d.feature else {
                return Err(stale());
            };
            let key = lease.key();
            let p = state
                .pending
                .as_ref()
                .filter(|p| {
                    p.key.operation == req.target
                        && p.key.run == key.run
                        && !p.echo
                        && p.admission != Some(Admission::Deferred)
                })
                .ok_or_else(stale)?;
            let frame = d
                .wire
                .frame(command(json!({"id": p.nonce, "cancel": true})), LIMIT)?;
            state.withdrawal = Some(Withdrawal {
                key,
                target: req.target,
                nonce: p.nonce.clone(),
                ack: false,
                result: None,
            });
            Ok(frame)
        });
        match frame.and_then(|frame| frame) {
            Ok(frame) => lease.stage_and_transfer(frame).await,
            Err(error) => lease.fail(error),
        }
    })
}

fn command(payload: Value) -> RpcCommand {
    RpcCommand::Prompt {
        id: None,
        message: format!("/{COMMAND} {payload}"),
        streaming_behavior: None,
    }
}

fn accepted(d: super::Domain<'_>, view: &View<'_, Pi>, _: Option<&RpcRecord>) -> Result<Effects> {
    let DomainState::Steering(state) = d.feature else {
        return Err(uncertain());
    };
    let key = lifecycle_key(view)?;
    let target = state
        .withdrawal
        .as_ref()
        .filter(|w| w.key == key)
        .ok_or_else(uncertain)?
        .target;
    Ok(vec![Effect::Project(
        key,
        Fact::WithdrawalAccepted { target },
    )])
}

fn steer_ack(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Steering(state) = d.feature else {
        return Err(uncertain());
    };
    let step = response_step(view)?;
    let record = record.ok_or_else(uncertain)?;
    let p = state
        .pending
        .as_mut()
        .filter(|p| p.key == step.key)
        .ok_or_else(uncertain)?;
    if record.bool("success") != Some(true) {
        return Err(uncertain());
    }
    p.ack = true;
    p.prove(view)
}

fn withdraw_ack(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Steering(state) = d.feature else {
        return Err(uncertain());
    };
    let step = response_step(view)?;
    let record = record.ok_or_else(uncertain)?;
    let w = state
        .withdrawal
        .as_mut()
        .filter(|w| w.key == step.key)
        .ok_or_else(uncertain)?;
    if record.bool("success") != Some(true) {
        return Err(uncertain());
    }
    w.ack = true;
    Ok(vec![])
}

fn notice(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Steering(state) = d.feature else {
        return Err(uncertain());
    };
    let record = record.ok_or_else(uncertain)?;
    let Some(p) = state.pending.as_mut() else {
        return Ok(vec![]);
    };
    if record.kind == "extension_ui_request" {
        let Some((id, status)) = record
            .string("statusText")
            .and_then(|text| text.split_once(' '))
        else {
            return Err(uncertain());
        };
        match status {
            "sending" | "deferred" if id == p.nonce && view.committed(p.key) => {
                let disposition = if status == "sending" {
                    Admission::Sending
                } else {
                    Admission::Deferred
                };
                if p.admission.is_some_and(|prior| prior != disposition)
                    || p.echo && disposition == Admission::Deferred
                {
                    return Err(uncertain());
                }
                p.admission = Some(disposition);
            }
            "withdrawn" | "too_late" => {
                if let Some(w) = state
                    .withdrawal
                    .as_mut()
                    .filter(|w| w.nonce == id && view.committed(w.key))
                {
                    let result = if status == "withdrawn" {
                        Disposition::Withdrawn
                    } else {
                        Disposition::TooLate
                    };
                    if w.result.is_some_and(|prior| prior != result)
                        || result == Disposition::Withdrawn
                            && (p.echo || p.admission == Some(Admission::Deferred))
                    {
                        return Err(uncertain());
                    }
                    w.result = Some(result);
                }
            }
            _ => {}
        }
    } else if record.kind == "message_end" && view.committed(p.key) {
        let msg = record.field("message").ok_or_else(uncertain)?;
        if msg["details"]["id"] == p.nonce {
            if msg["details"]["withdrawn"] == true {
                return Ok(vec![]);
            }
            if msg["content"] != p.text
                || p.admission == Some(Admission::Deferred)
                || state
                    .withdrawal
                    .as_ref()
                    .is_some_and(|w| w.nonce == p.nonce && w.result == Some(Disposition::Withdrawn))
            {
                return Err(uncertain());
            }
            p.echo = true;
        }
    }
    p.prove(view)
}

impl Pending {
    fn prove(&mut self, view: &View<'_, Pi>) -> Result<Effects> {
        if self.proven || !self.ack || self.admission.is_none() || !view.committed(self.key) {
            return Ok(vec![]);
        }
        self.proven = true;
        Ok(vec![Effect::Prove(
            view.step(self.key).ok_or_else(uncertain)?,
        )])
    }
}

fn steer_settlement(state: &super::State, view: &View<'_, Pi>, _: &RpcRecord) -> Result<Effects> {
    let Some(p) = state
        .steering
        .pending
        .as_ref()
        .filter(|p| p.proven && view.committed(p.key))
    else {
        return Ok(vec![]);
    };
    let has_withdrawal = state.steering.withdrawal.as_ref().is_some_and(|w| {
        w.nonce == p.nonce
            && view.committed(w.key)
            && !(w.ack
                && (w.result == Some(Disposition::TooLate)
                    || (w.result.is_none() && state.run.stopped(w.key))))
    });
    let event = match p.admission {
        Some(Admission::Deferred) => RuntimeEventKind::SteerDeferred,
        Some(Admission::Sending) if p.echo => RuntimeEventKind::SteerConsumed(TimelineRecord {
            sequence: None,
            time_ms: None,
            surface: None,
            source_sequences: Vec::new(),
            fact: TimelineFact::UserMessage {
                text: p.text.clone(),
                source_kind: Some("user".into()),
                content: Vec::new(),
                source: Default::default(),
            },
        }),
        Some(Admission::Sending) if state.run.ended(p.key) && !has_withdrawal => {
            RuntimeEventKind::SteerUnresolved
        }
        _ => return Ok(vec![]),
    };
    Ok(vec![Effect::Terminal(p.key, Fact::evidence(event))])
}

fn withdraw_result(state: &super::State, view: &View<'_, Pi>, _: &RpcRecord) -> Result<Effects> {
    let Some(w) = state
        .steering
        .withdrawal
        .as_ref()
        .filter(|w| w.ack && view.committed(w.key))
    else {
        return Ok(vec![]);
    };
    let fact = match w.result {
        None if state.run.stopped(w.key) => {
            Fact::evidence(RuntimeEventKind::SteerWithdrawalUnconfirmed { target: w.target })
        }
        None => return Ok(vec![]),
        Some(Disposition::Withdrawn)
            if state.steering.pending.as_ref().is_some_and(|p| {
                p.nonce == w.nonce
                    && p.proven
                    && view.committed(p.key)
                    && !p.echo
                    && p.admission == Some(Admission::Sending)
            }) =>
        {
            Fact::Withdrawn { target: w.target }
        }
        Some(Disposition::Withdrawn) => return Ok(vec![]),
        Some(Disposition::TooLate) => Fact::Refused(Refusal::Failed(rejected(
            "Pi could not withdraw the selected steer",
        ))),
    };
    Ok(vec![
        Effect::Prove(view.step(w.key).ok_or_else(uncertain)?),
        Effect::Terminal(w.key, fact),
    ])
}
