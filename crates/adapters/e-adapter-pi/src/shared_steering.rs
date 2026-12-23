use std::time::{Duration, Instant};

use e_agent_adapter::features::{
    Feature::Supported, SteeringContext, SteeringFeatures, SteeringSlots,
};
use e_agent_kernel::steering::{Revocation, SteeringLease};
use e_runtime::{
    agent::{TimelineFact, TimelineRecord},
    OperationId, RuntimeError, RuntimeErrorKind, RuntimeEventKind,
};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::{
    process::Outbound,
    protocol::{RpcCommand, RpcRecord},
};
use e_agent_adapter::writer::WriteLease;

#[cfg(test)]
mod tests;

pub(super) const COMMAND: &str = "__pie_shared_steer_v4";
const ACK_TIMEOUT: Duration = Duration::from_secs(15);
const CUSTOM: &str = "pie-shared-steer";
const REQUEST: &str = "e-steer-";

#[derive(Default)]
pub(super) struct Steering {
    available: bool,
    active: bool,
    pending: Option<Pending>,
    preparing: Option<Preparing>,
}

struct Pending {
    lease: SteeringLease,
    write: WriteLease,
    id: String,
    text: String,
    ack_by: Instant,
    cancel_by: Option<Instant>,
    settled: bool,
}

impl Pending {
    fn withdrawal(&self) -> RpcCommand {
        RpcCommand::Prompt {
            id: Some(format!("{}-cancel", self.id)),
            message: format!("/{COMMAND} {}", json!({"id": self.id, "cancel": true})),
            streaming_behavior: None,
        }
    }
}

type Evidence = (Option<OperationId>, RuntimeEventKind);

struct Context {
    rpc: mpsc::Sender<Outbound>,
    current: Option<OperationId>,
}

struct Preparing {
    operation: OperationId,
    deadline: Instant,
    future: e_agent_adapter::features::Preparation<Prepared>,
}

struct Prepared {
    permit: mpsc::OwnedPermit<Outbound>,
    id: String,
    text: String,
    message: String,
}

impl SteeringContext for Context {
    type Steer = Prepared;
    type Withdrawal = Option<mpsc::OwnedPermit<Outbound>>;
}

impl Context {
    async fn reserve(self) -> Result<mpsc::OwnedPermit<Outbound>, RuntimeError> {
        self.rpc.reserve_owned().await.map_err(|_| {
            RuntimeError::new(RuntimeErrorKind::Transport, "Pi RPC stdin channel closed")
        })
    }
}

static FEATURES: SteeringFeatures<Context> = SteeringFeatures::new(SteeringSlots {
    steering: Supported(|ctx: Context, _, prompt| {
        Box::pin(async move {
            let text = prompt
                .plain_text()
                .ok_or_else(|| {
                    RuntimeError::new(RuntimeErrorKind::Rejected, "Pi steering requires text")
                })?
                .to_owned();
            let mut nonce = [0u8; 16];
            getrandom::fill(&mut nonce)
                .map_err(|e| RuntimeError::new(RuntimeErrorKind::Rejected, e.to_string()))?;
            let id = format!("{REQUEST}{:032x}", u128::from_be_bytes(nonce));
            let message = format!("/{COMMAND} {}", json!({"id": id, "text": text}));
            let permit = ctx.reserve().await?;
            Ok(Prepared {
                permit,
                id,
                text,
                message,
            })
        })
    }),
    withdrawal: Supported(|ctx, attempt, target| {
        Box::pin(async move {
            if ctx.current != Some(target) || attempt == target {
                return Ok(None);
            }
            match ctx.rpc.try_reserve_owned() {
                Ok(permit) => Ok(Some(permit)),
                Err(mpsc::error::TrySendError::Full(_)) => Ok(None),
                Err(mpsc::error::TrySendError::Closed(_)) => Err(RuntimeError::new(
                    RuntimeErrorKind::Transport,
                    "Pi RPC stdin channel closed",
                )),
            }
        })
    }),
});

impl Steering {
    pub fn deadline(&self) -> Option<Instant> {
        if let Some(stage) = &self.preparing {
            return Some(stage.deadline);
        }
        let pending = self.pending.as_ref()?;
        if pending.lease.admitted() {
            pending.cancel_by
        } else {
            Some(pending.ack_by)
        }
    }

    pub fn start(
        &mut self,
        operation: OperationId,
        prompt: e_runtime::PromptInput,
        rpc: &mpsc::Sender<Outbound>,
    ) -> Option<RuntimeEventKind> {
        if !self.available || !self.active || self.preparing.is_some() || self.pending.is_some() {
            return Some(RuntimeEventKind::SteerDeferred);
        }
        let ctx = Context {
            rpc: rpc.clone(),
            current: None,
        };
        self.preparing = Some(Preparing {
            operation,
            deadline: Instant::now() + ACK_TIMEOUT,
            future: FEATURES.steer(ctx, operation, prompt),
        });
        None
    }

    fn revoke_preparation(&mut self) -> Option<Evidence> {
        Some((
            Some(self.preparing.take()?.operation),
            RuntimeEventKind::SteerDeferred,
        ))
    }

    pub async fn advance(&mut self) -> Result<Option<Evidence>, String> {
        let Some(stage) = &mut self.preparing else {
            return std::future::pending().await;
        };
        let result = stage.future.as_mut().await;
        let stage = self.preparing.take().expect("owned preparation");
        if !self.active || !self.available || Instant::now() >= stage.deadline {
            return Ok(Some((
                Some(stage.operation),
                RuntimeEventKind::SteerDeferred,
            )));
        }
        let Prepared {
            permit,
            id,
            text,
            message,
        } = match result {
            Ok(staged) => staged,
            Err(error) if error.kind == RuntimeErrorKind::Rejected => {
                return Ok(Some((
                    Some(stage.operation),
                    RuntimeEventKind::Error(error),
                )))
            }
            Err(error) => return Err(error.to_string()),
        };
        let (write, ticket) = WriteLease::pair();
        self.pending = Some(Pending {
            lease: SteeringLease::new(stage.operation),
            write,
            id: id.clone(),
            text,
            ack_by: Instant::now() + ACK_TIMEOUT,
            cancel_by: None,
            settled: false,
        });
        permit.send((
            RpcCommand::Prompt {
                id: Some(id),
                message,
                streaming_behavior: None,
            },
            Some(ticket),
        ));
        Ok(None)
    }

    fn revoke_unwritten(&mut self) -> Option<Evidence> {
        let pending = self.pending.as_ref()?;
        if !pending.write.revoke() {
            return None;
        }
        let operation = pending.lease.operation();
        self.pending = None;
        Some((Some(operation), RuntimeEventKind::SteerDeferred))
    }

    pub fn interrupt(&mut self, rpc: &mpsc::Sender<Outbound>) -> Option<Evidence> {
        self.active = false;
        if let Some(revoked) = self.revoke_unwritten() {
            return Some(revoked);
        }
        if let (Some(pending), Ok(permit)) = (&mut self.pending, rpc.try_reserve()) {
            if pending
                .lease
                .revoke(pending.lease.operation(), Revocation::Interrupt)
            {
                permit.send((pending.withdrawal(), None));
            }
        }
        self.revoke_preparation()
    }

    pub async fn cancel(
        &mut self,
        attempt: OperationId,
        target: OperationId,
        rpc: &mpsc::Sender<Outbound>,
    ) -> Result<Option<Evidence>, String> {
        if self
            .preparing
            .as_ref()
            .is_some_and(|stage| stage.operation == target)
        {
            return Ok(self.revoke_preparation());
        }
        let unconfirmed = Some((
            Some(attempt),
            RuntimeEventKind::SteerWithdrawalUnconfirmed { target },
        ));
        let ctx = Context {
            rpc: rpc.clone(),
            current: self
                .pending
                .as_ref()
                .filter(|p| p.lease.revocation().is_none())
                .map(|p| p.lease.operation()),
        };
        let Some(permit) = FEATURES
            .withdraw(ctx, attempt, target)
            .await
            .map_err(|error| error.to_string())?
        else {
            return Ok(unconfirmed);
        };
        let Some(pending) = self.pending.as_mut() else {
            return Ok(unconfirmed);
        };
        if !pending
            .lease
            .revoke(target, Revocation::Withdrawal(attempt))
        {
            return Ok(unconfirmed);
        }
        pending.cancel_by = Some(Instant::now() + ACK_TIMEOUT);
        permit.send((pending.withdrawal(), None));
        Ok(None)
    }

    pub fn record(&mut self, record: &RpcRecord) -> (bool, Option<Evidence>) {
        match (record.kind.as_str(), record.string("command")) {
            ("response", Some("get_commands")) if record.bool("success") == Some(true) => {
                self.available = record
                    .field("data")
                    .and_then(|data| data.get("commands"))
                    .and_then(Value::as_array)
                    .is_some_and(|commands| {
                        commands.iter().any(|cmd| {
                            cmd.get("name").and_then(Value::as_str) == Some(COMMAND)
                                && cmd.get("source").and_then(Value::as_str) == Some("extension")
                        })
                    });
            }
            ("agent_start", _) => {
                self.active = true;
                if self.preparing.is_some() {
                    return (false, self.revoke_preparation());
                }
                return (
                    false,
                    self.available.then_some((
                        None,
                        RuntimeEventKind::SteeringAvailable { clear_only: true },
                    )),
                );
            }
            ("agent_end" | "agent_settled", _) => {
                self.active = false;
                if let Some(revoked) = self.revoke_unwritten() {
                    return (false, Some(revoked));
                }
                if self.preparing.is_some() {
                    return (false, self.revoke_preparation());
                }
                if record.kind == "agent_settled" {
                    if let Some(pending) = &mut self.pending {
                        pending.settled = true;
                        if pending.lease.admitted() {
                            return (false, self.unresolved());
                        }
                    }
                }
            }
            ("response", _)
                if record
                    .string("id")
                    .is_some_and(|id| id.starts_with(REQUEST)) =>
            {
                if self.pending.as_ref().is_some_and(|p| {
                    record.string("id") == Some(&p.id)
                        && (!p.lease.admitted() || record.bool("success") != Some(true))
                }) {
                    return (
                        true,
                        self.uncertain("Pi did not confirm steering admission"),
                    );
                }
                return (true, None);
            }
            ("extension_ui_request", _) if record.string("statusKey") == Some(COMMAND) => {
                if let Some(pending) = &mut self.pending {
                    let status = record
                        .string("statusText")
                        .and_then(|text| text.split_once(' '))
                        .filter(|(id, _)| *id == pending.id)
                        .map(|(_, status)| status);
                    match (status, pending.lease.admitted(), pending.lease.revocation()) {
                        (Some("withdrawn"), true, Some(cancel)) => {
                            let attempt = match cancel {
                                Revocation::Withdrawal(id) => Some(id),
                                Revocation::Interrupt => None,
                            };
                            let pending = self.pending.take().unwrap();
                            return (
                                true,
                                Some((
                                    Some(pending.lease.operation()),
                                    RuntimeEventKind::SteerWithdrawn { attempt },
                                )),
                            );
                        }
                        (Some("deferred"), false, _) => {
                            let pending = self.pending.take().unwrap();
                            return (
                                true,
                                Some((
                                    Some(pending.lease.operation()),
                                    RuntimeEventKind::SteerDeferred,
                                )),
                            );
                        }
                        (Some("sending"), false, _) => {
                            pending.lease.admit();
                            if pending.settled {
                                return (true, self.unresolved());
                            }
                        }
                        _ => {}
                    }
                }
                return (true, None);
            }
            ("message_start" | "message_end", _) => {
                if let Some(message) = record.field("message").filter(|msg| {
                    msg.get("role").and_then(Value::as_str) == Some("custom")
                        && msg.get("customType").and_then(Value::as_str) == Some(CUSTOM)
                }) {
                    if record.kind == "message_start" {
                        return (true, None);
                    }
                    if let Some(pending) = &self.pending {
                        if message.pointer("/details/id").and_then(Value::as_str)
                            == Some(&pending.id)
                        {
                            if pending.settled
                                || !pending.lease.admitted()
                                || message.get("content").and_then(Value::as_str)
                                    != Some(&pending.text)
                            {
                                return (
                                    true,
                                    self.uncertain(
                                        "Pi steering echo did not match the submitted message",
                                    ),
                                );
                            }
                            let pending = self.pending.take().unwrap();
                            let record = TimelineRecord {
                                sequence: None,
                                time_ms: None,
                                surface: None,
                                source_sequences: Vec::new(),
                                fact: TimelineFact::UserMessage {
                                    text: pending.text,
                                    source_kind: Some("user".into()),
                                    content: Vec::new(),
                                    source: Default::default(),
                                },
                            };
                            return (
                                true,
                                Some((
                                    Some(pending.lease.operation()),
                                    RuntimeEventKind::SteerConsumed(record),
                                )),
                            );
                        }
                    }
                    return (true, None);
                }
            }
            _ => {}
        }
        (false, None)
    }

    pub fn expire(&mut self, now: Instant) -> Option<Evidence> {
        if self
            .preparing
            .as_ref()
            .is_some_and(|stage| now >= stage.deadline)
        {
            return self.revoke_preparation();
        }
        let pending = self.pending.as_mut()?;
        if !pending.lease.admitted() && now >= pending.ack_by {
            return self
                .revoke_unwritten()
                .or_else(|| self.uncertain("Pi steering admission timed out"));
        }
        if pending.cancel_by.is_some_and(|deadline| now >= deadline) {
            pending.cancel_by = None;
            if let Some(Revocation::Withdrawal(attempt)) = pending.lease.revocation() {
                return Some((
                    Some(attempt),
                    RuntimeEventKind::SteerWithdrawalUnconfirmed {
                        target: pending.lease.operation(),
                    },
                ));
            }
        }
        None
    }

    fn unresolved(&mut self) -> Option<Evidence> {
        Some((
            Some(self.pending.take()?.lease.operation()),
            RuntimeEventKind::SteerUnresolved,
        ))
    }

    fn uncertain(&mut self, message: &str) -> Option<Evidence> {
        let pending = self.pending.take()?;
        Some((
            Some(pending.lease.operation()),
            RuntimeEventKind::Error(RuntimeError::new(RuntimeErrorKind::Uncertain, message)),
        ))
    }
}
