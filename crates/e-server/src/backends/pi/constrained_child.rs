use e_runtime::{
    agent::{InteractionEvent, TimelineEvent, TimelineFact, TimelineRecord},
    spawn_runtime, AgentEvent, AgentRequest, ApprovalCeiling, Capabilities, LaunchPolicy,
    LaunchRequest, OperationId, ReadableRoots, RuntimeCommand, RuntimeEndpoint, RuntimeError,
    RuntimeErrorKind::{CleanupUnconfirmed, Rejected, Transport, Uncertain, Unsupported},
    RuntimeEventKind, RuntimeEventSender, RuntimeHandle, SandboxMode,
};
use serde_json::Value;

use super::{
    process::{PiLaunchOptions, PiProcess, PiProcessEvent},
    protocol::{RpcCommand, RpcRecord},
};

const STATE_ID: &str = "child-state";
const PROMPT_ID: &str = "child-prompt";
const ABORT_ID: &str = "child-abort";
const MAX_ANSWER_BYTES: usize = 16 * 1024;

pub(crate) fn open(
    launch: LaunchRequest,
    options: PiLaunchOptions,
) -> Result<RuntimeHandle, RuntimeError> {
    let LaunchPolicy::ConstrainedChild { requested, parent } = &launch.policy else {
        return Err(RuntimeError::new(
            Unsupported,
            "Expected a constrained Pi child launch",
        ));
    };
    if requested.workspace != launch.cwd
        || requested.workspace != parent.workspace
        || requested.sandbox != SandboxMode::ReadOnly
        || requested.approval_ceiling != ApprovalCeiling::Never
        || requested.readable_roots != ReadableRoots::NativeAmbient
        || parent.readable_roots != ReadableRoots::NativeAmbient
        || launch.continuation.is_some()
        || launch.initial_route.is_some()
        || !launch.host_tools.is_empty()
        || launch.host_mcp.is_some()
        || !launch.system_guidance.is_empty()
    {
        return Err(RuntimeError::new(Rejected, "Pi child requires read-only tools, native ambient reads, no approvals, and no parent resources"));
    }
    Ok(spawn_runtime(launch.binding, |mut endpoint| async move {
        if *endpoint.shutdown.borrow() {
            return Ok(());
        }
        let mut process = PiProcess::spawn_constrained(&options)
            .map_err(|error| RuntimeError::new(Transport, error.to_string()))?;
        let mut stop = endpoint.shutdown.clone();
        let result = tokio::select! {
            biased;
            _ = stop.wait_for(|stop| *stop) => Ok(()),
            result = run(&mut process, &mut endpoint) => result,
        };
        let cleaned = process.shutdown_confirmed().await;
        if !cleaned {
            return Err(RuntimeError::new(
                CleanupUnconfirmed,
                "Could not confirm Pi child process cleanup",
            ));
        }
        result
    }))
}

async fn run(process: &mut PiProcess, endpoint: &mut RuntimeEndpoint) -> Result<(), RuntimeError> {
    send(
        process,
        RpcCommand::GetState {
            id: Some(STATE_ID.into()),
        },
    )
    .await?;
    let session_id = loop {
        let record = receive(process).await?;
        if response_to(&record, STATE_ID, "get_state") {
            let state = record.field("data").unwrap_or(&Value::Null);
            if record.bool("success") == Some(true)
                && state["isStreaming"] == false
                && state["sessionFile"].is_null()
                && state.get("isCompacting").is_none_or(|value| value == false)
            {
                if let Some(id) = state["sessionId"].as_str().filter(|id| !id.is_empty()) {
                    break id.to_owned();
                }
            }
            return Err(RuntimeError::new(
                Rejected,
                "Pi did not confirm an idle, unsaved child session",
            ));
        }
    };
    endpoint
        .events
        .send(None, RuntimeEventKind::Ready(Capabilities::default()))
        .await?;
    let (operation, message) = loop {
        tokio::select! {
            request = endpoint.commands.recv() => {
                let Some(request) = request else { return Ok(()) };
                if let RuntimeCommand::Agent(AgentRequest::Input { prompt }) = request.command {
                    if let Some(text) = prompt.plain_text().filter(|text| !text.trim().is_empty() && !text.trim_start().starts_with('/')) {
                        break (request.operation, text.to_owned());
                    }
                }
                reject(&endpoint.events, request.operation, "Pi child accepts one ordinary text prompt").await?;
            }
            record = receive(process) => { let _ = record?; }
        }
    };
    send(
        process,
        RpcCommand::Prompt {
            id: Some(PROMPT_ID.into()),
            message,
            streaming_behavior: None,
        },
    )
    .await?;

    let mut admitted = false;
    let mut started = false;
    let mut interrupt = false;
    let mut abort_sent = false;
    let mut answer = String::new();
    let mut stop_reason = None;
    loop {
        tokio::select! {
            request = endpoint.commands.recv() => {
                let Some(request) = request else { return Ok(()) };
                if matches!(request.command, RuntimeCommand::Agent(AgentRequest::Interrupt)) {
                    interrupt = true;
                } else {
                    reject(&endpoint.events, request.operation, "Pi child already has its one prompt").await?;
                }
            }
            record = receive(process) => {
                let record = record?;
                match record.kind.as_str() {
                    "response" if response_to(&record, PROMPT_ID, "prompt") => {
                        if record.bool("success") != Some(true) || record.field("data").and_then(|v| v["disposition"].as_str()) != Some("started") {
                            return reject(&endpoint.events, operation, "Pi did not admit the child prompt").await;
                        }
                        admitted = true;
                        emit(&endpoint.events, operation, AgentEvent::Interaction(InteractionEvent::PromptDispatched {
                            record_id: None, request_id: PROMPT_ID.into(), session_id: session_id.clone(),
                        })).await?;
                    }
                    "response" if response_to(&record, ABORT_ID, "abort") && record.bool("success") != Some(true) => {
                        return Err(RuntimeError::new(Uncertain, "Pi rejected the child interrupt"));
                    }
                    "agent_start" => started = true,
                    "message_end" if started => {
                        let message = record.field("message").unwrap_or(&Value::Null);
                        if message["role"] == "assistant" {
                            stop_reason = message["stopReason"].as_str().map(str::to_owned);
                            answer.clear();
                            if let Some(parts) = message["content"].as_array() {
                                for text in parts.iter().filter(|part| part["type"] == "text").filter_map(|part| part["text"].as_str()) {
                                    let room = MAX_ANSWER_BYTES - answer.len();
                                    let end = text.floor_char_boundary(room.min(text.len()));
                                    answer.push_str(&text[..end]);
                                    if end < text.len() { break; }
                                }
                            }
                        }
                    }
                    "agent_settled" if admitted && started => {
                        let reason = match (record.bool("aborted"), stop_reason.as_deref()) {
                            (Some(true), _) | (_, Some("aborted")) => "interrupted",
                            (_, Some("stop")) if !answer.trim().is_empty() => "completed",
                            _ => "failed",
                        };
                        if reason == "completed" {
                            timeline(&endpoint.events, operation, TimelineFact::AssistantMessage {
                                text: answer, reasoning: String::new(), content: Vec::new(), turn: None, step: None, usage: None,
                            }).await?;
                        }
                        timeline(&endpoint.events, operation, TimelineFact::TurnEnd { reason: Some(reason.into()), error_code: None, error_message: None }).await?;
                        return emit(&endpoint.events, operation, AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                            request_id: PROMPT_ID.into(), session_id, confirmed: true,
                        })).await;
                    }
                    _ => {}
                }
            }
        }
        // Abort only once Pi owns the run; a preflight acknowledgement alone is not enough.
        if interrupt && started && !abort_sent {
            send(
                process,
                RpcCommand::Abort {
                    id: Some(ABORT_ID.into()),
                },
            )
            .await?;
            abort_sent = true;
        }
    }
}

fn response_to(record: &RpcRecord, id: &str, command: &str) -> bool {
    record.kind == "response"
        && record.string("id") == Some(id)
        && record.string("command") == Some(command)
}

async fn send(process: &PiProcess, command: RpcCommand) -> Result<(), RuntimeError> {
    process
        .send(command)
        .await
        .map_err(|error| RuntimeError::new(Transport, error))
}

async fn receive(process: &mut PiProcess) -> Result<RpcRecord, RuntimeError> {
    match process.recv().await {
        Some(PiProcessEvent::Record(record)) => Ok(record),
        Some(PiProcessEvent::Fatal(error)) => Err(RuntimeError::new(Transport, error)),
        _ => Err(RuntimeError::new(Transport, "Pi child RPC closed")),
    }
}

async fn reject(
    events: &RuntimeEventSender,
    operation: OperationId,
    message: &str,
) -> Result<(), RuntimeError> {
    events
        .send(
            Some(operation),
            RuntimeEventKind::Error(RuntimeError::new(Rejected, message)),
        )
        .await
}

async fn emit(
    events: &RuntimeEventSender,
    operation: OperationId,
    event: AgentEvent,
) -> Result<(), RuntimeError> {
    events
        .send(Some(operation), RuntimeEventKind::Agent(event))
        .await
}

async fn timeline(
    events: &RuntimeEventSender,
    operation: OperationId,
    fact: TimelineFact,
) -> Result<(), RuntimeError> {
    emit(
        events,
        operation,
        AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
            sequence: None,
            time_ms: None,
            surface: None,
            source_sequences: Vec::new(),
            fact,
        })),
    )
    .await
}
