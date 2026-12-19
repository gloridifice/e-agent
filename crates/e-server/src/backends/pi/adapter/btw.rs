//! Private title and checkpoint generation. Keep the existing companion wire names.
use super::super::protocol::{RpcCommand, RpcRecord};
use super::{AdapterOutput, PiAdapter};
use e_runtime::agent::AgentEvent;
use serde::Deserialize;

pub(super) const COMMAND: &str = "__pie_btw_v1";
pub(super) const STATUS: &str = "pie-btw-v1";

pub(super) fn generate(
    adapter: &mut PiAdapter,
    job: u64,
    instruction: String,
    text: String,
    max_tokens: u32,
) -> AdapterOutput {
    if !adapter.btw_available || adapter.pending_reload.is_some() || adapter.pending_text.len() >= 3
    {
        return AdapterOutput::event(AgentEvent::GeneratedText {
            id: job,
            text: None,
        });
    }
    let id = adapter.request_id("btw");
    let payload = serde_json::json!({"id": id, "sessionId": adapter.session_id, "question":text, "instruction":instruction, "maxTokens":max_tokens});
    adapter.pending_text.insert(id.clone(), job);
    AdapterOutput::command(RpcCommand::Prompt {
        id: Some(id),
        message: format!("/{COMMAND} {payload}"),
        streaming_behavior: None,
    })
}

fn finish(adapter: &mut PiAdapter, id: &str, text: Option<String>) -> AdapterOutput {
    adapter
        .pending_text
        .remove(id)
        .map(|id| AdapterOutput::event(AgentEvent::GeneratedText { id, text }))
        .unwrap_or_default()
}

pub(super) fn response(adapter: &mut PiAdapter, record: &RpcRecord) -> Option<AdapterOutput> {
    let id = record
        .string("id")
        .filter(|id| id.starts_with("pie-btw-"))?;
    // A response without a preceding status settles a rejected or withdrawn command.
    Some(finish(adapter, id, None))
}

pub(super) fn status(adapter: &mut PiAdapter, json: &str) -> AdapterOutput {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Answer {
        id: String,
        session_id: String,
        ok: bool,
        text: String,
    }
    if json.len() > 2 * 1024 * 1024 {
        return AdapterOutput::default();
    }
    let Ok(answer) = serde_json::from_str::<Answer>(json) else {
        return AdapterOutput::default();
    };
    if answer.session_id != adapter.session_id || answer.text.len() > 256 * 1024 {
        return AdapterOutput::default();
    }
    finish(adapter, &answer.id, answer.ok.then_some(answer.text))
}
