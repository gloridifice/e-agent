use super::{rejection, Actor, MAX_OUTBOUND_FRAME};
use e_agent_adapter::features::{
    Feature::{Supported, Unsupported},
    SteeringContext, SteeringFeatures, SteeringSlots,
};
use e_runtime::{OperationId, RuntimeError, RuntimeErrorKind::Rejected};
use serde_json::{json, Value};

pub(super) struct Context {
    thread: String,
    turn: Option<String>,
    client: String,
}

impl Actor {
    pub(super) fn steering_context(&self, operation: OperationId) -> Context {
        let turn = self
            .active
            .as_ref()
            .filter(|active| {
                active.steering_available
                    && active.rpc.is_none()
                    && active.completed.is_none()
                    && active.deferred_interrupt.is_none()
            })
            .filter(|_| self.steer.is_none() && self.interrupt.is_none() && self.pending.is_none())
            .and_then(|active| active.id.clone());
        Context {
            thread: self.thread.clone(),
            turn,
            client: self.client_input_id(operation),
        }
    }
}

pub(super) struct Prepared {
    pub text: String,
    pub params: Value,
}

impl SteeringContext for Context {
    type Steer = Prepared;
    type Withdrawal = std::convert::Infallible;
}

pub(super) static FEATURES: SteeringFeatures<Context> = SteeringFeatures::new(SteeringSlots {
    steering: Supported(|ctx: Context, _, prompt| {
        Box::pin(async move {
            let turn = ctx
                .turn
                .ok_or_else(|| rejection("turn/steer (no qualified active turn)", -32600))?;
            let text = prompt
                .plain_text()
                .filter(|text| {
                    !text.trim().is_empty()
                        && !text.trim_start().starts_with(['/', '!'])
                        && text.len() <= MAX_OUTBOUND_FRAME / 2
                })
                .ok_or_else(|| {
                    RuntimeError::new(Rejected, "Codex steering requires bounded ordinary text")
                })?;
            let params = json!({
                "threadId": ctx.thread,
                "expectedTurnId": turn,
                "clientUserMessageId": ctx.client,
                "input": [{"type":"text", "text":text, "textElements":[]}],
            });
            Ok(Prepared {
                text: text.to_owned(),
                params,
            })
        })
    }),
    withdrawal: Unsupported,
});
