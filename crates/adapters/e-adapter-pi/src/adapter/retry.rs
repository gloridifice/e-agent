//! Project native retry progress without submitting fallback prompts.
use super::super::protocol::RpcRecord;
use super::{AdapterOutput, AgentEvent, PiAdapter, TimelineFact};
use e_runtime::agent::{
    timeline::{retry_reason, LifecycleOutcome},
    TimelineEvent,
};
#[derive(Default)]
pub(super) struct RetryState {
    turn_error: Option<TurnFailure>,
    native: Option<NativeRetry>,
}
struct TurnFailure {
    sequence: u64,
    reason: Option<String>,
}

struct NativeRetry {
    id: String,
    attempt: u64,
    waiting: bool,
    aborted: bool,
}

impl RetryState {
    pub(super) fn awaiting_output(&self) -> bool {
        self.native
            .as_ref()
            .is_some_and(|n| !n.waiting && !n.aborted)
    }
}

pub(super) fn started(adapter: &mut PiAdapter) {
    adapter.retry.turn_error = None;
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
    if let Some(id) = state.native.take().map(|n| n.id) {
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
    adapter.timeline(TimelineFact::RetryFinished {
        id: native.id,
        outcome,
        reason,
        covered_turn_end,
    })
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

pub(super) fn message(adapter: &mut PiAdapter, message: &serde_json::Value) {
    if message["role"] == "assistant" && message["stopReason"] == "aborted" {
        if let Some(native) = &mut adapter.retry.native {
            native.aborted = true;
        }
    }
}
