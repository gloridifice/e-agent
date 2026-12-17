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

#[derive(Default)]
pub(super) struct Reviews {
    calls: HashMap<String, (String, String)>,
    seen: HashSet<String>,
    pending: VecDeque<Pending>,
}

impl Reviews {
    pub async fn observe(
        &mut self,
        out: &RuntimeEventSender,
        event: &HostEventKind,
    ) -> Result<(), RuntimeError> {
        match event {
            HostEventKind::ToolCall {
                call_id,
                name,
                arguments,
            } => {
                if self.calls.contains_key(call_id) {
                    return Err(transport("Ambiguous live DSH tool identity"));
                }
                if self.calls.len() < 32
                    && valid(call_id)
                    && name.len() <= 256
                    && arguments.len() <= 64 * 1024
                {
                    self.calls
                        .insert(call_id.clone(), (name.clone(), arguments.clone()));
                }
            }
            HostEventKind::ToolResult { call_id, .. } => {
                self.calls.remove(call_id);
                self.withdraw(out, |p| p.call == *call_id).await?;
            }
            HostEventKind::TurnEnd { .. } => self.clear(out).await?,
            _ => {}
        }
        Ok(())
    }

    pub async fn clear(&mut self, out: &RuntimeEventSender) -> Result<(), RuntimeError> {
        self.calls.clear();
        self.withdraw(out, |_| true).await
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
            .filter(|(tool, args)| {
                self.pending.len() < 32
                    && tool == &name
                    && !tool.trim().is_empty()
                    && !tool.contains('\n')
                    && serde_json::from_str::<serde_json::Value>(args).is_ok_and(|v| v.is_object())
            })
            .map(|(_, args)| ApprovalReview {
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
                        value: args.clone(),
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
        // The WebSocket request has no typed grant or execution directory. It is manual only.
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

    async fn withdraw(
        &mut self,
        out: &RuntimeEventSender,
        matches: impl Fn(&Pending) -> bool,
    ) -> Result<(), RuntimeError> {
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
        self.withdraw(out, |p| p.review.key.request_id == id).await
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
