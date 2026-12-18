use std::collections::{HashMap, HashSet, VecDeque};

use e_runtime::{
    agent::ToolCapability, ApprovalAction, ApprovalDecision, ApprovalField, ApprovalKey,
    ApprovalReview, ApprovalScope, RuntimeEventSender,
};

use super::{
    transport, AgentEvent, BridgeIo, ClientMessage, InteractionEvent, RuntimeError,
    RuntimeEventKind,
};
use crate::backends::dsh::protocol::HostEventKind;

struct Pending {
    call: String,
    review: ApprovalReview,
}

struct Call {
    name: String,
    arguments: String,
    ancestors: Vec<String>,
}

#[derive(Default, PartialEq)]
enum Turn {
    #[default]
    Closed,
    Admitted,
    Active,
}

#[derive(Default)]
pub(super) struct Reviews {
    turn: Turn,
    calls: HashMap<String, Call>,
    call_ids: HashSet<String>,
    seen: HashSet<String>,
    pending: VecDeque<Pending>,
}

impl Reviews {
    pub fn admit(&mut self) {
        self.turn = Turn::Admitted;
        self.call_ids.clear();
    }

    pub async fn inactive(&mut self, out: &RuntimeEventSender) -> Result<(), RuntimeError> {
        if self.turn == Turn::Active {
            self.clear(out).await?;
        }
        Ok(())
    }

    pub async fn observe(
        &mut self,
        out: &RuntimeEventSender,
        event: &HostEventKind,
    ) -> Result<(), RuntimeError> {
        match event {
            HostEventKind::TurnStart if self.turn == Turn::Admitted => self.turn = Turn::Active,
            HostEventKind::TurnStart | HostEventKind::TurnEnd { .. } => self.clear(out).await?,
            _ if self.turn != Turn::Active => {}
            HostEventKind::ToolCall {
                call_id,
                name,
                arguments,
            } => {
                self.start(call_id, name, arguments, vec![])?;
            }
            HostEventKind::CodeDispatchStart {
                root_call_id,
                parent_call_id,
                sub_call_id,
                name,
                arguments,
            } => {
                let Some(parent) = self.calls.get(parent_call_id) else {
                    return Ok(());
                };
                if parent.name != "run_code"
                    || parent.ancestors.first().unwrap_or(parent_call_id) != root_call_id
                {
                    return Ok(());
                }
                let mut ancestors = parent.ancestors.clone();
                ancestors.push(parent_call_id.clone());
                self.start(sub_call_id, name, arguments, ancestors)?;
            }
            HostEventKind::ToolResult { call_id, .. }
            | HostEventKind::CodeDispatchEnd {
                sub_call_id: call_id,
                ..
            } => {
                self.calls
                    .retain(|id, call| id != call_id && !call.ancestors.contains(call_id));
                self.retire(out, None).await?;
            }
            _ => {}
        }
        Ok(())
    }

    fn start(
        &mut self,
        id: &str,
        name: &str,
        arguments: &str,
        ancestors: Vec<String>,
    ) -> Result<(), RuntimeError> {
        if !valid(id) {
            return Ok(());
        }
        if self.call_ids.len() >= 4096 || !self.call_ids.insert(id.into()) {
            return Err(transport("Repeated or excessive DSH tool identity"));
        }
        if self.calls.len() < 32 && name.len() <= 256 && arguments.len() <= 64 * 1024 {
            self.calls.insert(
                id.into(),
                Call {
                    name: name.into(),
                    arguments: arguments.into(),
                    ancestors,
                },
            );
        }
        Ok(())
    }

    pub async fn clear(&mut self, out: &RuntimeEventSender) -> Result<(), RuntimeError> {
        self.turn = Turn::Closed;
        self.calls.clear();
        self.retire(out, None).await
    }

    pub async fn request(
        &mut self,
        out: &RuntimeEventSender,
        bridge: &BridgeIo,
        id: String,
        call: Option<String>,
        name: String,
        reason: String,
    ) -> Result<(), RuntimeError> {
        if !valid(&id) || self.seen.len() >= 4096 || !self.seen.insert(id.clone()) {
            return Err(transport("Invalid or repeated DSH approval identity"));
        }
        let call = call.unwrap_or_default();
        let review = self
            .calls
            .get(&call)
            .filter(|tool| {
                self.pending.len() < 32
                    && tool.name == name
                    && !name.trim().is_empty()
                    && !name.contains('\n')
                    && serde_json::from_str::<serde_json::Value>(&tool.arguments)
                        .is_ok_and(|v| v.is_object())
            })
            .map(|tool| ApprovalReview {
                automation: crate::permissions::handlers::Handler::operation(
                    &super::super::permission::Handler,
                    super::super::permission::DshCall::Bridge(&tool.arguments),
                ),
                key: ApprovalKey {
                    binding: out.binding(),
                    request_id: id.clone(),
                },
                action: ApprovalAction::Permission,
                scope: ApprovalScope::Once,
                fields: vec![
                    ApprovalField {
                        label: "Tool".into(),
                        value: name,
                    },
                    ApprovalField {
                        label: "Call".into(),
                        value: call.clone(),
                    },
                    ApprovalField {
                        label: "Arguments".into(),
                        value: tool.arguments.clone(),
                    },
                ],
                reason: Some(reason),
                child_task: None,
            });
        let Some(review) = review.filter(|r| r.is_reviewable(LABEL)) else {
            answer(bridge, id, false).await?;
            let event = crate::backends::review_declined("DSH did not supply a complete, reviewable live tool call or the review queue is full");
            return out
                .send(
                    None,
                    RuntimeEventKind::Agent(AgentEvent::Interaction(event)),
                )
                .await;
        };
        self.pending.push_back(Pending { call, review });
        if self.pending.len() == 1 {
            self.publish(out).await?;
        }
        Ok(())
    }

    async fn publish(&self, out: &RuntimeEventSender) -> Result<(), RuntimeError> {
        if let Some(p) = self.pending.front() {
            let event = InteractionEvent::Approval {
                id: p.review.key.request_id.clone(),
                capability: ToolCapability::Generic,
                label: LABEL.into(),
                reason: p.review.reason.clone().unwrap_or_default(),
                review: Some(p.review.clone()),
            };
            out.send(
                None,
                RuntimeEventKind::Agent(AgentEvent::Interaction(event)),
            )
            .await?;
        }
        Ok(())
    }

    async fn retire(
        &mut self,
        out: &RuntimeEventSender,
        withdrawn: Option<&str>,
    ) -> Result<(), RuntimeError> {
        let matches = |p: &Pending| {
            !self.calls.contains_key(&p.call) || Some(p.review.key.request_id.as_str()) == withdrawn
        };
        let visible = self
            .pending
            .front()
            .filter(|p| matches(p))
            .map(|p| p.review.key.clone());
        self.pending.retain(|p| !matches(p));
        if let Some(key) = visible {
            out.send(
                None,
                RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::ApprovalWithdrawn { key },
                )),
            )
            .await?;
            self.publish(out).await?;
        }
        Ok(())
    }

    pub async fn revoke(&mut self, out: &RuntimeEventSender, id: &str) -> Result<(), RuntimeError> {
        self.retire(out, Some(id)).await
    }

    pub async fn decide(
        &mut self,
        out: &RuntimeEventSender,
        bridge: &BridgeIo,
        key: ApprovalKey,
        decision: ApprovalDecision,
    ) -> Result<(), RuntimeError> {
        if self.pending.front().is_some_and(|p| p.review.key == key) {
            answer(
                bridge,
                key.request_id.clone(),
                decision == ApprovalDecision::Approve,
            )
            .await?;
            self.revoke(out, &key.request_id).await?;
        }
        Ok(())
    }
}

const LABEL: &str = "DSH tool permission";

fn valid(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}

async fn answer(bridge: &BridgeIo, id: String, allow: bool) -> Result<(), RuntimeError> {
    bridge
        .outbound
        .send(ClientMessage::ApprovalAnswer { id, allow })
        .await
        .map_err(|_| transport("DSH approval delivery unconfirmed"))
}
