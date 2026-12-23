use std::time::{Duration, Instant};

use e_runtime::{
    agent::{TimelineFact, TimelineRecord},
    OperationId, RuntimeError, RuntimeErrorKind, RuntimeEventKind,
};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::protocol::{RpcCommand, RpcRecord};

pub(super) const COMMAND: &str = "__pie_shared_steer_v4";
const ACK_TIMEOUT: Duration = Duration::from_secs(15);
const CUSTOM: &str = "pie-shared-steer";
const REQUEST: &str = "e-steer-";

#[derive(Default)]
pub(super) struct Steering {
    available: bool,
    active: bool,
    pending: Option<Pending>,
}

struct Pending {
    operation: OperationId,
    id: String,
    text: String,
    ack_by: Option<Instant>,
    cancellation: Option<Cancellation>,
    cancel_by: Option<Instant>,
    settled: bool,
}

#[derive(Clone, Copy)]
enum Cancellation {
    Interrupt,
    Withdrawal(OperationId),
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

impl Steering {
    pub fn deadline(&self) -> Option<Instant> {
        let pending = self.pending.as_ref()?;
        pending.ack_by.or(pending.cancel_by)
    }

    pub async fn send(
        &mut self,
        operation: OperationId,
        text: &str,
        rpc: &mpsc::Sender<RpcCommand>,
    ) -> Result<Option<RuntimeEventKind>, String> {
        if !self.available || !self.active {
            return Ok(Some(RuntimeEventKind::SteerDeferred));
        }
        if self.pending.is_some() {
            return Err("Pi already has an unsettled steering operation".into());
        }
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|e| e.to_string())?;
        let id = format!("{REQUEST}{:032x}", u128::from_be_bytes(nonce));
        let message = format!("/{COMMAND} {}", json!({"id": id, "text": text}));
        rpc.send(RpcCommand::Prompt {
            id: Some(id.clone()),
            message,
            streaming_behavior: None,
        })
        .await
        .map_err(|_| "Pi RPC stdin channel closed".to_owned())?;
        self.pending = Some(Pending {
            operation,
            id,
            text: text.into(),
            ack_by: Some(Instant::now() + ACK_TIMEOUT),
            cancellation: None,
            cancel_by: None,
            settled: false,
        });
        Ok(None)
    }

    pub fn interrupt(&mut self, rpc: &mpsc::Sender<RpcCommand>) {
        if let Some(pending) = &mut self.pending {
            if pending.cancellation.is_none() && rpc.try_send(pending.withdrawal()).is_ok() {
                pending.cancellation = Some(Cancellation::Interrupt);
            }
        }
    }

    pub async fn cancel(
        &mut self,
        attempt: OperationId,
        target: OperationId,
        rpc: &mpsc::Sender<RpcCommand>,
    ) -> Result<bool, String> {
        let Some(pending) = self
            .pending
            .as_mut()
            .filter(|pending| pending.operation == target && pending.cancellation.is_none())
        else {
            // Consumption or deferral may already be on its way to the actor.
            return Ok(false);
        };
        rpc.send(pending.withdrawal())
            .await
            .map_err(|_| "Pi RPC stdin channel closed".to_owned())?;
        pending.cancellation = Some(Cancellation::Withdrawal(attempt));
        pending.cancel_by = Some(Instant::now() + ACK_TIMEOUT);
        Ok(true)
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
                if record.kind == "agent_settled" {
                    if let Some(pending) = &mut self.pending {
                        pending.settled = true;
                        if pending.ack_by.is_none() {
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
                        && (p.ack_by.is_some() || record.bool("success") != Some(true))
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
                    match (status, pending.ack_by, pending.cancellation) {
                        (Some("withdrawn"), None, Some(cancel)) => {
                            let attempt = match cancel {
                                Cancellation::Withdrawal(id) => Some(id),
                                Cancellation::Interrupt => None,
                            };
                            let pending = self.pending.take().unwrap();
                            return (
                                true,
                                Some((
                                    Some(pending.operation),
                                    RuntimeEventKind::SteerWithdrawn { attempt },
                                )),
                            );
                        }
                        (Some("deferred"), Some(_), _) => {
                            let pending = self.pending.take().unwrap();
                            return (
                                true,
                                Some((Some(pending.operation), RuntimeEventKind::SteerDeferred)),
                            );
                        }
                        (Some("sending"), Some(_), _) => {
                            pending.ack_by = None;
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
                                || pending.ack_by.is_some()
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
                                    Some(pending.operation),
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
        let pending = self.pending.as_mut()?;
        if pending.ack_by.is_some_and(|deadline| now >= deadline) {
            return self.uncertain("Pi steering admission timed out");
        }
        if pending.cancel_by.is_some_and(|deadline| now >= deadline) {
            pending.cancel_by = None;
            if let Some(Cancellation::Withdrawal(attempt)) = pending.cancellation {
                return Some((
                    Some(attempt),
                    RuntimeEventKind::SteerWithdrawalUnconfirmed {
                        target: pending.operation,
                    },
                ));
            }
        }
        None
    }

    fn unresolved(&mut self) -> Option<Evidence> {
        Some((
            Some(self.pending.take()?.operation),
            RuntimeEventKind::SteerUnresolved,
        ))
    }

    fn uncertain(&mut self, message: &str) -> Option<Evidence> {
        let pending = self.pending.take()?;
        Some((
            Some(pending.operation),
            RuntimeEventKind::Error(RuntimeError::new(RuntimeErrorKind::Uncertain, message)),
        ))
    }
}
