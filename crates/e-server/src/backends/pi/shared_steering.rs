use std::time::{Duration, Instant};

use e_runtime::{
    agent::{TimelineFact, TimelineRecord},
    OperationId, RuntimeError, RuntimeErrorKind, RuntimeEventKind,
};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::protocol::{RpcCommand, RpcRecord};

pub(super) const COMMAND: &str = "__pie_shared_steer_v2";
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
    cancel_by: Option<Instant>,
    sending: bool,
    settled: bool,
}

type Evidence = (Option<OperationId>, RuntimeEventKind);

impl Steering {
    pub fn deadline(&self) -> Option<Instant> {
        let pending = self.pending.as_ref()?;
        pending.ack_by.into_iter().chain(pending.cancel_by).min()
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
            ack_by: Some(Instant::now() + Duration::from_secs(15)),
            cancel_by: None,
            sending: false,
            settled: false,
        });
        Ok(None)
    }

    pub async fn cancel(
        &mut self,
        operation: OperationId,
        rpc: &mpsc::Sender<RpcCommand>,
    ) -> Result<(), String> {
        let Some(pending) = self.pending.as_mut().filter(|pending| {
            pending.operation == operation && !pending.sending && pending.cancel_by.is_none()
        }) else {
            return Ok(());
        };
        rpc.send(RpcCommand::Prompt {
            id: Some(format!("{}-cancel", pending.id)),
            message: format!("/{COMMAND} {}", json!({"id": pending.id, "cancel": true})),
            streaming_behavior: None,
        })
        .await
        .map_err(|_| "Pi RPC stdin channel closed".to_owned())?;
        pending.cancel_by = Some(Instant::now() + Duration::from_secs(15));
        Ok(())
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
                    self.available
                        .then_some((None, RuntimeEventKind::SteeringAvailable)),
                );
            }
            ("agent_end" | "agent_settled", _) => {
                self.active = false;
                if record.kind == "agent_settled" {
                    if let Some(pending) = &mut self.pending {
                        pending.settled = true;
                        if pending.ack_by.is_none() {
                            return (
                                false,
                                self.uncertain(
                                    "Pi settled without confirming steering consumption",
                                ),
                            );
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
                        .and_then(|text| text.split_once(' '));
                    match status.filter(|(id, _)| *id == pending.id) {
                        Some((_, "deferred")) if !pending.sending => {
                            let pending = self.pending.take().unwrap();
                            return (
                                true,
                                Some((Some(pending.operation), RuntimeEventKind::SteerDeferred)),
                            );
                        }
                        Some((_, "staged")) if !pending.sending => {
                            pending.ack_by = None;
                            if pending.settled {
                                return (
                                    true,
                                    self.uncertain("Pi settled without resolving staged steering"),
                                );
                            }
                        }
                        Some((_, "sending")) if pending.ack_by.is_none() && !pending.sending => {
                            pending.sending = true;
                            pending.cancel_by = None;
                            return (
                                true,
                                Some((Some(pending.operation), RuntimeEventKind::SteerSending)),
                            );
                        }
                        _ => {}
                    }
                }
                return (true, None);
            }
            ("message_end", _) => {
                if let Some(message) = record.field("message").filter(|msg| {
                    msg.get("role").and_then(Value::as_str) == Some("custom")
                        && msg.get("customType").and_then(Value::as_str) == Some(CUSTOM)
                }) {
                    if let Some(pending) = &self.pending {
                        if message.pointer("/details/id").and_then(Value::as_str)
                            == Some(&pending.id)
                        {
                            if pending.settled
                                || !pending.sending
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
        let pending = self.pending.as_ref()?;
        if pending.ack_by.is_some_and(|deadline| now >= deadline) {
            return self.uncertain("Pi steering admission timed out");
        }
        if pending.cancel_by.is_some_and(|deadline| now >= deadline) {
            return self.uncertain("Pi did not confirm withdrawal of the ASAP submission");
        }
        None
    }

    fn uncertain(&mut self, message: &str) -> Option<Evidence> {
        let pending = self.pending.take()?;
        Some((
            Some(pending.operation),
            RuntimeEventKind::Error(RuntimeError::new(RuntimeErrorKind::Uncertain, message)),
        ))
    }
}
