//! Recovery after Pi's native retry/compaction loop has fully settled.

use std::time::{Duration, Instant};

use e_runtime::agent::{
    timeline::{retry_reason, LifecycleOutcome},
    tool::ActivityState,
    TimelineEvent,
};

use super::super::protocol::{RpcCommand, RpcRecord};
use super::{
    AdapterOutput, AgentEvent, AgentRequest, AgentStatus, PiAdapter, SessionEvent, TimelineFact,
    TimelineRecord,
};

const DELAYS_SECS: [u64; 5] = [60, 300, 900, 1800, 1800];
const CONTINUATION: &str = "Continue from where the previous attempt stopped after an error. Use the existing conversation and completed tool results; do not repeat completed work.";

#[derive(Default)]
pub(super) struct RetryState {
    enabled: bool,
    cancelled: bool,
    attempt: usize,
    response: Option<FailedResponse>,
    display_error: Option<String>,
    turn_error: Option<TurnFailure>,
    native: Option<NativeRetry>,
    activity: Option<FallbackActivity>,
    waiting: Option<Waiting>,
    prompt_id: Option<String>,
    state_id: Option<String>,
    starting: bool,
}

#[derive(Clone, Copy)]
enum FailedResponse {
    Error,
    Length,
}

struct TurnFailure {
    sequence: u64,
    reason: Option<String>,
}

struct FallbackActivity {
    id: String,
    attempt: u64,
}

struct NativeRetry {
    id: String,
    attempt: u64,
    waiting: bool,
    aborted: bool,
}

struct Waiting {
    due: Instant,
    next_tick: Instant,
}

impl RetryState {
    pub(super) fn awaiting_output(&self) -> bool {
        !self.busy()
            && match &self.native {
                Some(native) => !native.waiting && !native.aborted,
                None => self.activity.is_some(),
            }
    }

    pub(super) fn busy(&self) -> bool {
        self.waiting.is_some() || self.starting
    }
}

impl PiAdapter {
    pub fn set_error_auto_retry(&mut self, enabled: bool) -> AdapterOutput {
        if self.retry.enabled == enabled {
            return AdapterOutput::default();
        }
        self.retry.enabled = enabled;
        if enabled {
            // Do not revive recovery cancelled earlier in the current run.
            AdapterOutput::default()
        } else {
            cancel(self)
        }
    }

    pub fn retry_deadline(&self) -> Option<Instant> {
        self.retry.waiting.as_ref().map(|waiting| waiting.next_tick)
    }

    pub fn tick_retry(&mut self, now: Instant) -> AdapterOutput {
        let Some(waiting) = self.retry.waiting.as_mut() else {
            return AdapterOutput::default();
        };
        if now < waiting.next_tick {
            return AdapterOutput::default();
        }
        let remaining = waiting.due.saturating_duration_since(now);
        let blocked = self.configuration_request.is_some()
            || self.pending_interrupt.is_some()
            || self.pending_compaction.is_some()
            || self.pending_fork.is_some()
            || self.pending_skill_prompt.is_some()
            || self.pending_queue.operation.is_some();
        if remaining.is_zero() && !blocked {
            self.retry.waiting = None;
            self.retry.response = None;
            self.retry.starting = true;
            let id = self.request_id("retry-prompt");
            self.retry.prompt_id = Some(id.clone());
            let mut output = progress(self, ActivityState::Running, None, None);
            output.commands.push(RpcCommand::Prompt {
                id: Some(id),
                message: CONTINUATION.into(),
                streaming_behavior: None,
            });
            return output;
        }
        let seconds = remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0);
        waiting.next_tick = if seconds > 0 {
            now + remaining - Duration::from_secs(seconds - 1)
        } else {
            now + Duration::from_secs(1)
        };
        progress(self, ActivityState::Waiting, Some(seconds), None)
    }
}

fn progress(
    adapter: &PiAdapter,
    state: ActivityState,
    remaining_secs: Option<u64>,
    covered_turn_end: Option<u64>,
) -> AdapterOutput {
    let Some(activity) = &adapter.retry.activity else {
        return AdapterOutput::default();
    };
    AdapterOutput::event(AgentEvent::Timeline(TimelineEvent::Append(
        TimelineRecord {
            sequence: None,
            time_ms: None,
            surface: None,
            source_sequences: Vec::new(),
            fact: TimelineFact::RetryProgress {
                id: activity.id.clone(),
                state,
                retry: activity.attempt,
                max_retries: DELAYS_SECS.len() as u64,
                remaining_secs,
                reason: adapter.retry.display_error.clone(),
                covered_turn_end,
            },
        },
    )))
}

fn finish(
    adapter: &mut PiAdapter,
    state: ActivityState,
    covered_turn_end: Option<u64>,
) -> AdapterOutput {
    let output = progress(adapter, state, None, covered_turn_end);
    adapter.retry.activity = None;
    adapter.retry.display_error = None;
    adapter.retry.waiting = None;
    adapter.retry.starting = false;
    output
}

fn cancel_recovery(adapter: &mut PiAdapter) -> AdapterOutput {
    adapter.retry.cancelled = true;
    adapter.retry.response = None;
    adapter.retry.prompt_id = None;
    adapter.retry.state_id = None;
    adapter.retry.attempt = 0;
    finish(adapter, ActivityState::Cancelled, None)
}

pub(super) fn cancel(adapter: &mut PiAdapter) -> AdapterOutput {
    let pending = adapter.retry.busy();
    let mut output = cancel_recovery(adapter);
    if pending && !adapter.is_streaming {
        output
            .events
            .push(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)));
    }
    output
}

pub(super) fn before_request(adapter: &mut PiAdapter, request: &AgentRequest) -> AdapterOutput {
    match request {
        AgentRequest::Interrupt => cancel(adapter),
        AgentRequest::Input { .. }
        | AgentRequest::Steer { .. }
        | AgentRequest::NewInput { .. }
        | AgentRequest::Attach { .. }
        | AgentRequest::Command { .. } => {
            let output = cancel(adapter);
            // Only a new model prompt opens a fresh error-recovery budget.
            adapter.retry.cancelled = !matches!(
                request,
                AgentRequest::Input { .. }
                    | AgentRequest::Steer { .. }
                    | AgentRequest::NewInput { .. }
                    | AgentRequest::Command { .. }
            );
            output
        }
        _ => AdapterOutput::default(),
    }
}

pub(super) fn started(adapter: &mut PiAdapter) -> AdapterOutput {
    let output = if adapter.retry.waiting.is_some() {
        let output = cancel(adapter);
        adapter.retry.cancelled = false;
        output
    } else {
        AdapterOutput::default()
    };
    adapter.retry.starting = false;
    adapter.retry.response = None;
    adapter.retry.turn_error = None;
    output
}

pub(super) fn turn_started(adapter: &mut PiAdapter) -> AdapterOutput {
    adapter.retry.turn_error = None;
    let Some(native) = adapter
        .retry
        .native
        .as_mut()
        .filter(|native| native.waiting)
    else {
        return AdapterOutput::default();
    };
    native.waiting = false;
    let (id, retry) = (native.id.clone(), native.attempt);
    adapter.timeline(TimelineFact::RetryStarted {
        id,
        retry,
        step: None,
        reason: None,
    })
}

pub(super) fn turn_ended(adapter: &mut PiAdapter, record: &RpcRecord) -> AdapterOutput {
    let message = record.field("message");
    let reason = message
        .and_then(|m| m.get("stopReason"))
        .and_then(serde_json::Value::as_str);
    let error = message
        .and_then(|m| m.get("errorMessage"))
        .and_then(serde_json::Value::as_str);
    let record = adapter.record_fact(TimelineFact::TurnEnd {
        reason: reason.map(str::to_owned),
        error_message: error.map(str::to_owned),
        error_code: None,
    });
    adapter.retry.turn_error =
        record
            .sequence
            .filter(|_| reason == Some("error"))
            .map(|sequence| TurnFailure {
                sequence,
                reason: retry_reason(error),
            });
    if matches!(adapter.retry.response, Some(FailedResponse::Error)) {
        if let Some(reason) = adapter
            .retry
            .turn_error
            .as_ref()
            .and_then(|turn| turn.reason.clone())
        {
            adapter.retry.display_error = Some(reason);
        }
    }
    AdapterOutput::event(AgentEvent::Timeline(TimelineEvent::Append(record)))
}

pub(super) fn native_scheduled(adapter: &mut PiAdapter, record: &RpcRecord) -> AdapterOutput {
    let Some(attempt) = record
        .field("attempt")
        .and_then(serde_json::Value::as_u64)
        .filter(|&attempt| attempt > 0)
    else {
        return AdapterOutput::default();
    };
    let id = if let Some(native) = &mut adapter.retry.native {
        if attempt <= native.attempt {
            return AdapterOutput::default();
        }
        native.attempt = attempt;
        native.waiting = true;
        native.id.clone()
    } else {
        let id = adapter.request_id("native-retry");
        adapter.retry.native = Some(NativeRetry {
            id: id.clone(),
            attempt,
            waiting: true,
            aborted: false,
        });
        id
    };
    let turn = adapter.retry.turn_error.as_ref();
    adapter.timeline(TimelineFact::RetryScheduled {
        id,
        retry: attempt,
        max_retries: record
            .field("maxAttempts")
            .and_then(serde_json::Value::as_u64),
        delay_ms: record.field("delayMs").and_then(serde_json::Value::as_u64),
        reason: retry_reason(record.string("errorMessage"))
            .or_else(|| turn.and_then(|turn| turn.reason.clone())),
        step: None,
        covered_turn_end: turn.map(|turn| turn.sequence),
    })
}

pub(super) fn resumed(adapter: &mut PiAdapter) -> AdapterOutput {
    let mut output = AdapterOutput::default();
    let state = &mut adapter.retry;
    if !state.awaiting_output() {
        return output;
    }
    // Close the displayed retries without resetting Pi's recovery budget mid-message.
    let native = state.native.take().map(|n| n.id);
    let fallback = state.activity.take().map(|a| a.id);
    for id in [native, fallback].into_iter().flatten() {
        output.merge(adapter.timeline(TimelineFact::RetryFinished {
            id,
            outcome: LifecycleOutcome::Success,
            reason: None,
            covered_turn_end: None,
        }));
    }
    output
}

pub(super) fn native_finished(adapter: &mut PiAdapter, record: &RpcRecord) -> AdapterOutput {
    let attempt = record.field("attempt").and_then(serde_json::Value::as_u64);
    if adapter
        .retry
        .native
        .as_ref()
        .is_some_and(|native| attempt.is_some_and(|attempt| attempt != native.attempt))
    {
        return AdapterOutput::default();
    }
    let Some(native) = adapter.retry.native.take() else {
        return AdapterOutput::default();
    };
    let cancelled = record.string("finalError") == Some("Retry cancelled") || native.aborted;
    let outcome = if cancelled {
        LifecycleOutcome::Cancelled
    } else if record.bool("success") == Some(true) {
        LifecycleOutcome::Success
    } else {
        LifecycleOutcome::Failure
    };
    let turn = adapter.retry.turn_error.as_ref();
    let reason = if outcome == LifecycleOutcome::Failure {
        retry_reason(record.string("finalError"))
            .or_else(|| turn.and_then(|turn| turn.reason.clone()))
    } else {
        None
    };
    let covered_turn_end = turn
        .filter(|_| outcome == LifecycleOutcome::Failure)
        .map(|turn| turn.sequence);
    if covered_turn_end.is_some() && matches!(adapter.retry.response, Some(FailedResponse::Error)) {
        if let Some(reason) = &reason {
            adapter.retry.display_error = Some(reason.clone());
        }
    }
    let mut output = adapter.timeline(TimelineFact::RetryFinished {
        id: native.id,
        outcome,
        reason,
        covered_turn_end,
    });
    if cancelled {
        output.merge(cancel(adapter));
    }
    output
}

pub(super) fn native_settled(adapter: &mut PiAdapter, aborted: bool) -> AdapterOutput {
    let Some(native) = adapter.retry.native.take() else {
        return AdapterOutput::default();
    };
    adapter.timeline(if aborted {
        TimelineFact::RetryFinished {
            id: native.id,
            outcome: LifecycleOutcome::Cancelled,
            reason: None,
            covered_turn_end: None,
        }
    } else {
        TimelineFact::RetryPaused {
            id: native.id,
            reason: None,
        }
    })
}

pub(super) fn message(adapter: &mut PiAdapter, message: &serde_json::Value) -> AdapterOutput {
    if message.get("role").and_then(serde_json::Value::as_str) != Some("assistant") {
        return AdapterOutput::default();
    }
    let status = message
        .get("stopReason")
        .and_then(serde_json::Value::as_str);
    let error = message
        .get("errorMessage")
        .and_then(serde_json::Value::as_str);
    match status {
        Some("error") if adapter.retry.enabled && !adapter.retry.cancelled => {
            if let Some(reason) = retry_reason(error) {
                adapter.retry.display_error = Some(reason);
            }
            adapter.retry.response = Some(FailedResponse::Error);
            AdapterOutput::default()
        }
        Some("aborted") => {
            if let Some(native) = &mut adapter.retry.native {
                native.aborted = true;
            }
            cancel(adapter)
        }
        Some("error") => AdapterOutput::default(),
        Some("stop" | "toolUse" | "tool-use") => {
            adapter.retry.response = None;
            adapter.retry.attempt = 0;
            finish(adapter, ActivityState::Success, None)
        }
        Some("length") => {
            if let Some(reason) = retry_reason(error) {
                adapter.retry.display_error = Some(reason);
            }
            adapter.retry.response = Some(FailedResponse::Length);
            adapter.retry.attempt = 0;
            AdapterOutput::default()
        }
        _ => {
            adapter.retry.response = None;
            adapter.retry.attempt = 0;
            AdapterOutput::default()
        }
    }
}

pub(super) fn settled(adapter: &mut PiAdapter, now: Instant, aborted: bool) -> AdapterOutput {
    if aborted {
        return cancel_recovery(adapter);
    }
    if !adapter.retry.enabled || adapter.retry.cancelled || adapter.retry.busy() {
        return AdapterOutput::default();
    }
    match adapter.retry.response.take() {
        Some(FailedResponse::Error) => {}
        Some(FailedResponse::Length) => return finish(adapter, ActivityState::Failure, None),
        None => {
            adapter.retry.display_error = None;
            if let Some(activity) = adapter.retry.activity.take() {
                return adapter.timeline(TimelineFact::RetryPaused {
                    id: activity.id,
                    reason: None,
                });
            }
            return AdapterOutput::default();
        }
    }
    let covered_turn_end = adapter.retry.turn_error.take().map(|turn| turn.sequence);
    let Some(delay) = DELAYS_SECS.get(adapter.retry.attempt).copied() else {
        adapter.retry.cancelled = true;
        return finish(adapter, ActivityState::Failure, covered_turn_end);
    };
    adapter.retry.attempt += 1;
    let attempt = adapter.retry.attempt as u64;
    if let Some(activity) = &mut adapter.retry.activity {
        activity.attempt = attempt;
    } else {
        adapter.retry.activity = Some(FallbackActivity {
            id: adapter.request_id("fallback-retry"),
            attempt,
        });
    }
    adapter.retry.waiting = Some(Waiting {
        due: now + Duration::from_secs(delay),
        next_tick: now + Duration::from_secs(1),
    });
    progress(
        adapter,
        ActivityState::Waiting,
        Some(delay),
        covered_turn_end,
    )
}

pub(super) fn response(adapter: &mut PiAdapter, record: &RpcRecord) -> Option<AdapterOutput> {
    let id = record.string("id")?;
    if id.starts_with("pie-retry-state-") {
        if adapter.retry.state_id.as_deref() != Some(id) {
            return Some(AdapterOutput::default());
        }
        adapter.retry.state_id = None;
        if !adapter.retry.starting {
            return Some(AdapterOutput::default());
        }
        if record.bool("success") == Some(true)
            && record
                .field("data")
                .and_then(|data| data.get("isStreaming"))
                .and_then(serde_json::Value::as_bool)
                == Some(true)
        {
            adapter.is_streaming = true;
            adapter.retry.starting = false;
            return Some(AdapterOutput::default());
        }
        adapter.retry.cancelled = true;
        adapter.retry.response = None;
        if let Some(reason) = retry_reason(record.string("error")) {
            adapter.retry.display_error = Some(reason);
        }
        let mut output = finish(adapter, ActivityState::Failure, None);
        adapter.retry.attempt = 0;
        if !adapter.is_streaming {
            output
                .events
                .push(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)));
        }
        return Some(output);
    }
    if !id.starts_with("pie-retry-prompt-") {
        return None;
    }
    if adapter.retry.prompt_id.as_deref() != Some(id) {
        return Some(AdapterOutput::default());
    }
    adapter.retry.prompt_id = None;
    if record.bool("success") == Some(true) {
        if adapter.retry.starting {
            let id = adapter.request_id("retry-state");
            adapter.retry.state_id = Some(id.clone());
            return Some(AdapterOutput::command(RpcCommand::GetState {
                id: Some(id),
            }));
        }
        return Some(AdapterOutput::default());
    }
    adapter.retry.cancelled = true;
    adapter.retry.response = None;
    if let Some(reason) = retry_reason(record.string("error")) {
        adapter.retry.display_error = Some(reason);
    }
    let mut output = finish(adapter, ActivityState::Failure, None);
    if !adapter.is_streaming {
        output
            .events
            .push(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)));
    }
    Some(output)
}

pub(super) fn reset(adapter: &mut PiAdapter) {
    adapter.retry = RetryState {
        enabled: adapter.retry.enabled,
        ..RetryState::default()
    };
}
