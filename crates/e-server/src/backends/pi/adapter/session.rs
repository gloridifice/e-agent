//! Session attachment, title, snapshot, and session-list projection for Pi.

use e_runtime::agent::{
    timeline::{TimelineFact, TimelineRecord},
    tool::ActivityState,
    AgentEvent, AgentStatus, AttachedSession, SessionEvent, TimelineEvent,
};

use serde_json::Value;

use super::super::{
    protocol::{RpcCommand, RpcResponse},
    session_index,
};

use super::{
    content::{assistant_fact, content_parts, content_text, usage_cost_usd_nanos, user_facts},
    tool, AdapterOutput, PiAdapter,
};

/// Classify one get_state payload into session attach/refresh events.
pub(super) fn state_response(adapter: &mut PiAdapter, data: Option<&Value>) -> AdapterOutput {
    let Some(data) = data else {
        return adapter.protocol_error("get_state response has no data".into());
    };
    adapter.current_model = data.get("model").filter(|value| !value.is_null()).cloned();
    adapter.thinking_level = data
        .get("thinkingLevel")
        .and_then(Value::as_str)
        .map(str::to_owned);
    adapter.is_streaming = data
        .get("isStreaming")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let native_id = data.get("sessionId").and_then(Value::as_str);
    if adapter.shared_extension_ui
        && (native_id.is_none_or(str::is_empty)
            || (adapter.last_attached_session.is_some()
                && native_id != Some(adapter.session_id.as_str())))
    {
        adapter.extension_ui.clear();
        return super::extension::unsupported_shared_decision();
    }
    adapter.session_id = native_id.unwrap_or("pi-session").to_owned();
    adapter.saved_session = data
        .get("sessionFile")
        .and_then(Value::as_str)
        .is_some_and(|path| !path.trim().is_empty());
    let session_key = data
        .get("sessionFile")
        .and_then(Value::as_str)
        .unwrap_or(&adapter.session_id)
        .to_owned();
    adapter.session_name = data
        .get("sessionName")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let provider = adapter
        .current_model
        .as_ref()
        .and_then(|model| model.get("provider"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let model = adapter
        .current_model
        .as_ref()
        .and_then(|model| model.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let switched = adapter.last_attached_session.as_deref() != Some(session_key.as_str());
    if switched {
        if adapter.shared_extension_ui {
            adapter.extension_ui.clear();
        }
        adapter.mcp.available = false;
        adapter.pending_btw.clear();
        if adapter.last_attached_session.is_some() {
            adapter.btw_available = false;
        }
        super::retry::reset(adapter);
    }
    let status = if adapter.is_streaming || adapter.retry.busy() {
        AgentStatus::Running
    } else {
        AgentStatus::Idle
    };
    // `Attached` mirrors the DSH welcome contract: it reports a session attach,
    // not a state refresh. Same-session refreshes (e.g. the `get_state` issued
    // after `/model` or a ping) must not re-emit it, because the frontend
    // discards a pending `/new` draft on every `Attached` and would visibly
    // switch back to the retained session.
    adapter.last_attached_session = Some(session_key.clone());
    let mut output = if switched {
        adapter.pending_stats_request = None;
        adapter.stats_refresh_queued = false;
        adapter.pending_queue = super::queue::PendingQueue::default();
        adapter.pending_prompt_admissions.clear();
        adapter.pending_command_prompt = None;
        adapter.pending_skill_prompt = None;
        adapter.pending_command_states.clear();
        // `Attached` already carries the title; mirror it in the dedup key
        // so the follow-up refresh does not emit a duplicate event.
        adapter.emitted_title = adapter.session_name.clone();
        AdapterOutput::event(AgentEvent::Session(SessionEvent::Attached(
            AttachedSession {
                protocol_version: None,
                max_frame_bytes: None,
                id: session_key,
                status,
                provider,
                model,
                mode: Some("pi".into()),
                title: adapter.session_name.clone(),
                workspace: Some(adapter.cwd.to_string_lossy().into_owned()),
            },
        )))
    } else {
        // Same-session refresh: the only path that observes in-session
        // renames (an extension command calling `set_session_name`).
        let mut output = AdapterOutput::event(AgentEvent::Session(SessionEvent::Status(status)));
        output.events.extend(title_events(adapter));
        output
    };
    output.merge(refresh_stats(adapter));
    output
}

pub(super) fn refresh_stats(adapter: &mut PiAdapter) -> AdapterOutput {
    if adapter.last_attached_session.is_none() {
        return AdapterOutput::default();
    }
    if adapter.pending_stats_request.is_some() {
        adapter.stats_refresh_queued = true;
        return AdapterOutput::default();
    }
    let id = adapter.request_id("stats");
    adapter.pending_stats_request = Some(id.clone());
    AdapterOutput::command(RpcCommand::GetSessionStats { id: Some(id) })
}

pub(super) fn stats_response(adapter: &mut PiAdapter, response: RpcResponse) -> AdapterOutput {
    if response.id.is_none() || response.id != adapter.pending_stats_request {
        return AdapterOutput::default();
    }
    adapter.pending_stats_request = None;
    let mut output = AdapterOutput::default();
    if response.success {
        if let Some(data) = response.data.as_ref().filter(|data| {
            data.get("sessionId").and_then(Value::as_str) == Some(adapter.session_id.as_str())
        }) {
            if let Some(session_id) = adapter.last_attached_session.clone() {
                output.events.push(AgentEvent::Session(SessionEvent::Cost {
                    session_id,
                    usd: data
                        .get("cost")
                        .and_then(Value::as_f64)
                        .filter(|cost| cost.is_finite() && *cost >= 0.0),
                }));
            }
        }
    }
    if std::mem::take(&mut adapter.stats_refresh_queued) {
        output.merge(refresh_stats(adapter));
    }
    output
}

/// Status-bar title: Pi's explicit session name when set, else the first
/// user message — the same precedence the session index uses.
pub(super) fn current_title(adapter: &PiAdapter) -> Option<String> {
    adapter
        .session_name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| adapter.derived_title.clone())
}

/// Report a `SessionEvent::Title` whenever the visible title changed since
/// the last report. Same-session state refreshes, snapshots, and live
/// first user messages flow through here; `Attached` already carries the
/// title on session switches.
pub(super) fn title_events(adapter: &mut PiAdapter) -> Vec<AgentEvent> {
    let title = current_title(adapter);
    if title == adapter.emitted_title {
        return Vec::new();
    }
    adapter.emitted_title = title.clone();
    vec![AgentEvent::Session(SessionEvent::Title(
        title.unwrap_or_default(),
    ))]
}

/// Seed the first-user-message fallback title. Pi only names sessions
/// explicitly (`set_session_name`); every other session is identified by
/// its first prompt, exactly like the session index.
pub(super) fn note_first_user_title(adapter: &mut PiAdapter, text: &str) {
    let named = adapter
        .session_name
        .as_deref()
        .is_some_and(|name| !name.trim().is_empty());
    if named || adapter.derived_title.is_some() {
        return;
    }
    let title = session_index::clean_title(text);
    if !title.is_empty() {
        adapter.derived_title = Some(title);
    }
}

pub(super) fn live_message(adapter: &mut PiAdapter, message: &Value) -> AdapterOutput {
    match message.get("role").and_then(Value::as_str) {
        Some("user") => {
            note_first_user_title(
                adapter,
                &content_text(message.get("content").unwrap_or(&Value::Null)),
            );
            let mut output = AdapterOutput::default();
            for fact in user_facts(message) {
                output.merge(adapter.timeline(fact));
            }
            output.events.extend(title_events(adapter));
            output
        }
        Some("assistant") => {
            let fact = assistant_fact(message, Some(adapter.current_turn.max(1)), Some(0));
            let outcome = match message.get("stopReason").and_then(Value::as_str) {
                Some("stop" | "toolUse") => {
                    Some(e_runtime::agent::timeline::LifecycleOutcome::Success)
                }
                Some("error" | "length") => {
                    Some(e_runtime::agent::timeline::LifecycleOutcome::Failure)
                }
                Some("aborted") => Some(e_runtime::agent::timeline::LifecycleOutcome::Cancelled),
                _ => None,
            };
            let mut output = adapter.timeline(TimelineFact::ResponseMetrics {
                duration_ms: message
                    .get("usage")
                    .and_then(|usage| usage.get("output"))
                    .and_then(Value::as_u64)
                    .and_then(|_| message.get("durationMs").and_then(Value::as_u64)),
                outcome,
                provider: message
                    .get("provider")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                model: message
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            });
            if let Some(usd_nanos) = usage_cost_usd_nanos(message) {
                output.merge(adapter.timeline(TimelineFact::UsageCost { usd_nanos }));
            }
            output.merge(adapter.timeline(fact));
            if message["stopReason"] == "toolUse" {
                output.merge(adapter.timeline(TimelineFact::AwaitingModel));
            }
            output
        }
        // `tool_execution_end` carries the same result immediately
        // before Pi appends its durable `toolResult` message. The former
        // owns live tool projection; suppress the latter duplicate.
        Some("toolResult") => {
            let id = message
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("pi-tool");
            if adapter.pending_tool_result_messages.remove(id) {
                AdapterOutput::default()
            } else {
                adapter.timeline(tool::tool_result_fact(message))
            }
        }
        _ => AdapterOutput::default(),
    }
}

pub(super) fn snapshot_message(
    adapter: &mut PiAdapter,
    message: &Value,
    turn: Option<u64>,
) -> Vec<TimelineRecord> {
    match message.get("role").and_then(Value::as_str) {
        Some("user") => user_facts(message)
            .into_iter()
            .map(|fact| adapter.record_fact(fact))
            .collect(),
        Some("assistant") => {
            let mut records = vec![adapter.record_fact(assistant_fact(message, turn, Some(0)))];
            let tool_state = match message.get("stopReason").and_then(Value::as_str) {
                Some("aborted") => ActivityState::Cancelled,
                Some("error") => ActivityState::Failure,
                _ => ActivityState::Running,
            };
            for call in content_parts(message)
                .filter(|part| part.get("type").and_then(Value::as_str) == Some("toolCall"))
            {
                records.push(adapter.record_fact(TimelineFact::ToolCall(
                    tool::tool_activity_with_state(
                        call.get("id").and_then(Value::as_str).unwrap_or("pi-tool"),
                        call.get("name").and_then(Value::as_str).unwrap_or("tool"),
                        call.get("arguments").cloned().unwrap_or(Value::Null),
                        tool_state,
                    ),
                )));
            }
            records
        }
        Some("toolResult") => vec![adapter.record_fact(tool::tool_result_fact(message))],
        Some("compactionSummary") => vec![adapter.record_fact(TimelineFact::CompactionSummary {
            id: "pi-compaction".into(),
            summary: message
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        })],
        Some("branchSummary") => vec![adapter.record_fact(TimelineFact::Custom {
            namespace: "pi".into(),
            kind: Some("branch-summary".into()),
            summary: message
                .get("summary")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })],
        _ => Vec::new(),
    }
}

pub(super) fn messages_response(adapter: &mut PiAdapter, data: Option<&Value>) -> AdapterOutput {
    let messages = data
        .and_then(|data| data.get("messages"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    // The first user message is the fallback title for unnamed sessions,
    // matching what the session list already shows.
    if let Some(first_user) = messages
        .iter()
        .find(|message| message.get("role").and_then(Value::as_str) == Some("user"))
    {
        note_first_user_title(
            adapter,
            &content_text(first_user.get("content").unwrap_or(&Value::Null)),
        );
    }
    let mut records = Vec::new();
    let mut snapshot_turn = 0_u64;
    for message in messages {
        let turn = if message.get("role").and_then(Value::as_str) == Some("assistant") {
            snapshot_turn = snapshot_turn.saturating_add(1);
            Some(snapshot_turn)
        } else {
            None
        };
        records.extend(snapshot_message(adapter, &message, turn));
    }
    adapter.current_turn = snapshot_turn;
    let mut output = AdapterOutput::event(AgentEvent::Timeline(TimelineEvent::Snapshot {
        records,
        truncated: false,
    }));
    output.events.extend(title_events(adapter));
    output
}
