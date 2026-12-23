//! Project authoritative Pi queue notifications.

use e_runtime::agent::{AgentEvent, InteractionEvent};
use serde_json::Value;

use super::super::protocol::RpcRecord;
use super::{AdapterOutput, PiAdapter};

pub(super) fn session_key(adapter: &PiAdapter) -> String {
    adapter
        .last_attached_session
        .clone()
        .unwrap_or_else(|| adapter.session_id.clone())
}

pub(super) fn update(adapter: &mut PiAdapter, record: &RpcRecord) -> AdapterOutput {
    let Some(steering) = record.field("steering").and_then(Value::as_array) else {
        return adapter.protocol_error("queue_update has no steering array".into());
    };
    let Some(follow_up) = record.field("followUp").and_then(Value::as_array) else {
        return adapter.protocol_error("queue_update has no followUp array".into());
    };
    let Some(prompts) = steering
        .iter()
        .chain(follow_up)
        .map(|text| text.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
    else {
        return adapter.protocol_error("queue_update contains a non-text prompt".into());
    };
    AdapterOutput::event(AgentEvent::Interaction(InteractionEvent::AsapQueue {
        session_id: session_key(adapter),
        prompts,
        operation: None,
        error: None,
    }))
}
