//! Conversion between DSH wire values and kernel-neutral frontend contracts.

use base64::Engine;
use e_runtime::{
    action::{AgentRequest, PromptInput, PromptPart, QuestionAnswer as UiQuestionAnswer},
    agent::{
        timeline::{
            retry_reason, ContentBlock, LifecycleOutcome, MessageSource, RetryStep,
            SurfaceOperation, TimelineFact, TimelineRecord, TokenUsage,
        },
        tool::{ActivityState, ToolActivity, ToolCapability},
        AgentEvent, AgentStatus, AttachedSession, CatalogEvent, CommandDescriptor,
        InteractionEvent, ModelDescriptor, ModelProvider, ModelReasoning, ModelSelection, Preset,
        Question, QuestionOption, ReasoningEffort, SessionEvent, SessionSummary, Skill,
        TimelineEvent,
    },
    tool_data::{LineSelection, MutationHunk},
    tool_observation::{EditMode, Shell, Targets, ToolCall, ToolInvocation, ToolResult},
};
use serde_json::Value;

use super::super::protocol::{
    ClientMessage, HostContentBlock, HostEvent, HostEventKind, HostLifecycleOutcome,
    HostMessageSource, HostMutationHunk, HostSurfaceOp, ModelCurrent, ModelInfo, ModelProviderInfo,
    PromptContentPart as WirePromptPart, PromptImage as WirePromptImage, QuestionAnswer,
    QuestionItem, ServerMessage, SessionInfo, TokenUsage as HostTokenUsage, WIRE_PROTOCOL_VERSION,
};

fn protocol_mismatch_fatal(detail: &str) -> String {
    format!(
        "bridge protocol mismatch: {detail}. Update the client and bridge from the same checkout: remount with `tools\\mount-bridge.ps1 -Profile {profile}`, run `dsh plugin --profile {profile} install`, rebuild/reinstall `e`, and restart DSH",
        profile = super::super::dsh_env::PROFILE_NAME,
    )
}

pub fn normalize_server_message(message: ServerMessage) -> Option<AgentEvent> {
    Some(match message {
        ServerMessage::Welcome {
            protocol_version,
            max_frame_bytes,
            session_id,
            status,
            provider,
            model,
            mode,
            title,
            cwd,
            ..
        } => {
            if let Some(bridge_version) = protocol_version {
                if bridge_version != WIRE_PROTOCOL_VERSION {
                    return Some(AgentEvent::Interaction(InteractionEvent::Error {
                        code: "fatal".into(),
                        message: protocol_mismatch_fatal(&format!(
                            "client protocol {WIRE_PROTOCOL_VERSION}, bridge protocol {bridge_version}"
                        )),
                    }));
                }
            }
            AgentEvent::Session(SessionEvent::Attached(AttachedSession {
                protocol_version,
                max_frame_bytes,
                id: session_id,
                status: normalize_status(status),
                provider,
                model,
                mode,
                title,
                workspace: cwd,
            }))
        }
        ServerMessage::Snapshot { events, truncated } => {
            AgentEvent::Timeline(TimelineEvent::Snapshot {
                records: events.into_iter().map(normalize_host_event).collect(),
                truncated,
            })
        }
        ServerMessage::Event { event } => {
            AgentEvent::Timeline(TimelineEvent::Append(normalize_host_event(event)))
        }
        ServerMessage::Status { status } => {
            AgentEvent::Session(SessionEvent::Status(normalize_status(status)))
        }
        ServerMessage::History { events, has_more } => {
            AgentEvent::Timeline(TimelineEvent::History {
                records: events.into_iter().map(normalize_host_event).collect(),
                has_more,
            })
        }
        ServerMessage::Sessions {
            sessions,
            titles_pending,
        } => AgentEvent::Session(SessionEvent::List {
            sessions: sessions.into_iter().map(normalize_session).collect(),
            titles_pending,
        }),
        ServerMessage::Presets { presets } => AgentEvent::Catalog(CatalogEvent::Presets(
            presets
                .into_iter()
                .map(|preset| Preset {
                    id: preset.id,
                    name: preset.name,
                    description: preset.description,
                    order: preset.order,
                    unavailable_reason: preset.broken,
                })
                .collect(),
        )),
        ServerMessage::Skills { skills } => AgentEvent::Catalog(CatalogEvent::Skills(
            skills
                .into_iter()
                .map(|skill| Skill {
                    name: skill.name,
                    description: skill.description,
                })
                .collect(),
        )),
        ServerMessage::Title { title } => AgentEvent::Session(SessionEvent::Title(title)),
        ServerMessage::Commands { commands } => AgentEvent::Catalog(CatalogEvent::Commands(
            commands
                .into_iter()
                .map(|command| CommandDescriptor {
                    name: command.name,
                    description: command.description,
                    input_hint: command.input.map(|input| input.hint),
                })
                .collect(),
        )),
        ServerMessage::CommandResult {
            command_id,
            kind,
            text,
        } => AgentEvent::Interaction(InteractionEvent::CommandResult {
            id: command_id,
            outcome: kind,
            text,
        }),
        ServerMessage::Login { .. } => return None,
        ServerMessage::GeneratedText { id, text } => AgentEvent::GeneratedText { id, text },
        ServerMessage::Model { providers, current } => AgentEvent::Catalog(CatalogEvent::Models {
            providers: providers
                .into_iter()
                .map(normalize_model_provider)
                .collect(),
            current: current.map(normalize_model_selection),
        }),
        ServerMessage::ApprovalWithdrawn { .. } => return None,
        ServerMessage::Approval {
            id,
            tool_name,
            reason,
            ..
        } => AgentEvent::Interaction(InteractionEvent::Approval {
            id,
            capability: normalize_capability(&tool_name, None),
            label: tool_name,
            reason,
            review: None,
        }),
        ServerMessage::Question {
            rpc_id,
            session_id,
            questions,
        } => AgentEvent::Interaction(InteractionEvent::Question {
            request_id: rpc_id,
            session_id,
            questions: questions.into_iter().map(normalize_question).collect(),
        }),
        ServerMessage::QuestionResolved {
            question_rpc_id,
            outcome,
        } => AgentEvent::Interaction(InteractionEvent::QuestionResolved {
            request_id: question_rpc_id,
            outcome,
        }),
        ServerMessage::Error { code, message } => {
            let fatal_message = match code.as_str() {
                "disconnected" => Some(format!("bridge disconnected: {message}")),
                "protocol-newer" => Some(protocol_mismatch_fatal(&message)),
                "bad-token" => Some(format!("bridge authentication failed: {message}")),
                "hello-failed" => Some(format!("bridge startup failed: {message}")),
                _ => None,
            };
            AgentEvent::Interaction(InteractionEvent::Error {
                code: if fatal_message.is_some() {
                    "fatal".into()
                } else {
                    code
                },
                message: fatal_message.unwrap_or(message),
            })
        }
        ServerMessage::AsapQueue {
            session_id,
            prompts,
            operation,
            error,
        } => {
            let operation = match operation.as_deref() {
                Some("submit") => Some(e_runtime::agent::AsapQueueOperation::Submit),
                Some("clear") => Some(e_runtime::agent::AsapQueueOperation::Clear),
                None => None,
                Some(other) => {
                    return Some(AgentEvent::Interaction(InteractionEvent::Error {
                        code: "protocol".into(),
                        message: format!("Unknown queue operation: {other}"),
                    }))
                }
            };
            AgentEvent::Interaction(InteractionEvent::AsapQueue {
                session_id,
                prompts,
                operation,
                error,
            })
        }
        ServerMessage::InputAdmitted { .. } | ServerMessage::InputSettled { .. } => {
            AgentEvent::Interaction(InteractionEvent::Error {
                code: "protocol".into(),
                message: "Unexpected shared-input evidence outside shared DSH".into(),
            })
        }
        ServerMessage::Pong => AgentEvent::Interaction(InteractionEvent::Heartbeat),
    })
}

fn prompt_to_wire(prompt: PromptInput) -> Vec<WirePromptPart> {
    prompt
        .parts
        .into_iter()
        .map(|part| match part {
            PromptPart::Text(text) => WirePromptPart::Text { text },
            PromptPart::Image(image) => WirePromptPart::Image {
                media_type: image.media_type,
                data: base64::engine::general_purpose::STANDARD.encode(image.data),
                name: image.name,
            },
        })
        .collect()
}

fn image_to_wire(image: e_runtime::PromptImage) -> WirePromptImage {
    WirePromptImage {
        media_type: image.media_type,
        data: base64::engine::general_purpose::STANDARD.encode(image.data),
        name: image.name,
    }
}

pub fn agent_request_to_client(request: AgentRequest) -> Result<ClientMessage, String> {
    Ok(match request {
        AgentRequest::Record { request, .. } => return agent_request_to_client(*request),
        AgentRequest::Input { prompt } => ClientMessage::Input {
            content: prompt_to_wire(prompt),
            mode: "queue".into(),
        },
        AgentRequest::Steer { prompt } => ClientMessage::Input {
            content: prompt_to_wire(prompt),
            mode: "steer".into(),
        },
        AgentRequest::NewInput { mode, prompt } => ClientMessage::NewInput {
            mode,
            content: prompt_to_wire(prompt),
        },
        AgentRequest::Command { line, images } => ClientMessage::Command {
            line,
            images: images.into_iter().map(image_to_wire).collect(),
        },
        AgentRequest::Interrupt => ClientMessage::Interrupt,
        AgentRequest::ClearAsap => ClientMessage::ClearAsap,
        AgentRequest::Attach { session_id } => ClientMessage::Attach { session_id },
        AgentRequest::ListSessions => ClientMessage::ListSessions,
        AgentRequest::ApprovalAnswer { id, allow } => ClientMessage::ApprovalAnswer { id, allow },
        AgentRequest::DecideApproval { .. } => {
            return Err("DSH does not use binding-owned approvals".into())
        }
        AgentRequest::AnswerQuestions {
            request_id,
            answers,
        } => ClientMessage::AnswerQuestions {
            rpc_id: request_id,
            answers: answers.into_iter().map(question_answer_to_wire).collect(),
        },
        AgentRequest::CancelQuestions { request_id } => {
            ClientMessage::CancelQuestions { rpc_id: request_id }
        }
        AgentRequest::History {
            before_sequence,
            limit,
        } => ClientMessage::History {
            before_seq: before_sequence,
            limit,
        },
        AgentRequest::GenerateText {
            id,
            instruction,
            text,
            max_tokens,
        } => ClientMessage::GenerateText {
            id,
            instruction,
            text,
            max_tokens,
        },
        AgentRequest::Btw { .. } => return Err("Side questions are not available from DSH".into()),
        AgentRequest::Mcp(_) => {
            return Err("MCP configuration management is not available from this adapter".into())
        }
        AgentRequest::ModelGet => ClientMessage::ModelGet,
        AgentRequest::ModelSet {
            provider,
            model,
            reasoning_effort,
        } => ClientMessage::ModelSet {
            provider,
            model,
            reasoning_effort,
        },
        AgentRequest::CapturePromptState { .. } | AgentRequest::Ping => ClientMessage::Ping,
    })
}

pub fn normalize_host_event(event: HostEvent) -> TimelineRecord {
    let surface = if event.surface_op_invalid {
        Some(SurfaceOperation::Invalid)
    } else {
        event.surface_op.map(|operation| match operation {
            HostSurfaceOp::Append => SurfaceOperation::Append,
            HostSurfaceOp::Replace { start, end } => SurfaceOperation::Replace { start, end },
        })
    };
    TimelineRecord {
        sequence: event.seq,
        time_ms: event.time_ms,
        surface,
        source_sequences: event.source_event_seqs,
        fact: normalize_host_fact(event.kind),
    }
}

fn normalize_host_fact(kind: HostEventKind) -> TimelineFact {
    match kind {
        HostEventKind::UserMessage {
            text,
            source_kind,
            content,
            source,
        } => TimelineFact::UserMessage {
            text,
            source_kind,
            content: content.into_iter().map(normalize_content).collect(),
            source: normalize_message_source(source),
        },
        HostEventKind::AssistantChunk {
            text,
            reasoning,
            turn,
            step,
            usage,
        } => TimelineFact::AssistantChunk {
            text,
            reasoning,
            turn,
            step,
            usage: usage.map(normalize_usage),
        },
        HostEventKind::AssistantMessage {
            text,
            reasoning,
            content,
            turn,
            step,
            usage,
        } => TimelineFact::AssistantMessage {
            text,
            reasoning,
            content: content.into_iter().map(normalize_content).collect(),
            turn,
            step,
            usage: usage.map(normalize_usage),
        },
        HostEventKind::ToolCall {
            call_id,
            name,
            arguments,
        } => TimelineFact::ToolCall(normalize_tool_call(call_id, name, arguments)),
        HostEventKind::ToolResult {
            call_id,
            output,
            is_error,
            output_truncated,
            mutation_hunks,
        } => ToolResult {
            output: Some(output),
            truncated: output_truncated,
            hunks: mutation_hunks
                .into_iter()
                .map(normalize_mutation_hunk)
                .collect(),
            ..Default::default()
        }
        .project(
            call_id,
            if is_error {
                ActivityState::Failure
            } else {
                ActivityState::Success
            },
            true,
        ),
        HostEventKind::TurnStart => TimelineFact::TurnStart,
        HostEventKind::StepStart { turn, step } => TimelineFact::StepStart { turn, step },
        HostEventKind::StepEnd { turn, step } => TimelineFact::StepEnd { turn, step },
        HostEventKind::TurnEnd {
            reason,
            error_message,
            error_code,
        } => TimelineFact::TurnEnd {
            reason,
            error_message,
            error_code,
        },
        HostEventKind::SessionTitle { title } => TimelineFact::SessionTitle { title },
        HostEventKind::TodoWrite { todos } => TimelineFact::TodoWrite { todos },
        HostEventKind::LlmRetry {
            retry_id,
            retry,
            max_retries,
            delay_ms,
            message,
            position: Some((turn, step)),
        } if !retry_id.is_empty() && retry > 0 => TimelineFact::RetryScheduled {
            id: retry_id,
            retry,
            max_retries,
            delay_ms,
            reason: retry_reason(message.as_deref()),
            step: Some(RetryStep { turn, step }),
            covered_turn_end: None,
        },
        HostEventKind::LlmRetryStarted {
            retry_id,
            retry,
            position: Some((turn, step)),
        } if !retry_id.is_empty() && retry > 0 => TimelineFact::RetryStarted {
            id: retry_id,
            retry,
            step: Some(RetryStep { turn, step }),
            reason: None,
        },
        HostEventKind::LlmRetry { .. } | HostEventKind::LlmRetryStarted { .. } => {
            TimelineFact::Audit {
                namespace: "dsh".into(),
                kind: "unqualified-retry".into(),
            }
        }
        HostEventKind::CommandRun {
            command_id,
            name,
            args,
        } => TimelineFact::CommandStarted {
            id: command_id,
            name,
            args,
        },
        HostEventKind::CommandDone {
            command_id,
            success,
            text,
        } => TimelineFact::CommandFinished {
            id: command_id,
            success,
            text,
        },
        HostEventKind::CodeDispatchStart {
            root_call_id,
            parent_call_id,
            sub_call_id,
            name,
            arguments,
        } => {
            let mut call = invocation(sub_call_id, name, arguments);
            call.parent = Some((root_call_id, parent_call_id));
            call.fact()
        }
        HostEventKind::CodeDispatchEnd {
            sub_call_id,
            is_error,
            name,
            arguments,
            output,
            output_truncated,
        } => {
            let update = name.map(|name| invocation(sub_call_id.clone(), name, arguments));
            ToolResult {
                output: Some(output),
                truncated: output_truncated,
                ..Default::default()
            }
            .nested(
                sub_call_id,
                if is_error {
                    ActivityState::Failure
                } else {
                    ActivityState::Success
                },
                update,
            )
        }
        HostEventKind::WorkflowRunStart { run_id, name } => {
            TimelineFact::WorkflowStarted { id: run_id, name }
        }
        HostEventKind::WorkflowAgentStart {
            run_id,
            member_seq,
            label,
        } => TimelineFact::WorkflowMemberStarted {
            workflow_id: run_id,
            sequence: member_seq,
            label,
        },
        HostEventKind::WorkflowAgentEnd {
            run_id,
            member_seq,
            outcome,
        } => TimelineFact::WorkflowMemberFinished {
            workflow_id: run_id,
            sequence: member_seq,
            outcome: normalize_outcome(outcome),
        },
        HostEventKind::WorkflowRunEnd { run_id, outcome } => TimelineFact::WorkflowFinished {
            id: run_id,
            outcome: normalize_outcome(outcome),
        },
        HostEventKind::CompactionStart {
            compaction_id,
            model_name,
        } => TimelineFact::CompactionStarted {
            id: compaction_id,
            model_name,
        },
        HostEventKind::CompactionSummary {
            compaction_id,
            summary,
        } => TimelineFact::CompactionSummary {
            id: compaction_id,
            summary,
        },
        HostEventKind::CompactionEnd {
            compaction_id,
            model_name,
            error,
        } => TimelineFact::CompactionFinished {
            id: compaction_id,
            model_name,
            error,
        },
        HostEventKind::GoalChange { summary } => TimelineFact::GoalChanged { summary },
        HostEventKind::PlanMode { mode } => TimelineFact::ModeChanged { mode },
        HostEventKind::AgentPresetSelected { preset } => TimelineFact::PresetSelected { preset },
        HostEventKind::SessionState { event_type } => {
            TimelineFact::SessionState { state: event_type }
        }
        HostEventKind::AuditOnly { event_type } => TimelineFact::Audit {
            namespace: "dsh".into(),
            kind: event_type,
        },
        HostEventKind::Unknown { event_type } => TimelineFact::Custom {
            namespace: "dsh".into(),
            kind: event_type,
            summary: None,
        },
    }
}

fn normalize_tool_call(call_id: String, name: String, arguments: String) -> ToolActivity {
    invocation(call_id, name, arguments).project()
}
fn invocation(id: String, name: String, arguments: String) -> ToolInvocation {
    let args = serde_json::from_str::<Value>(&arguments).unwrap_or(Value::Null);
    native_call(&name, &args).invoke(id, ActivityState::Running)
}
fn native_call(name: &str, args: &Value) -> ToolCall {
    let path = tool_path(args);
    let mut targets = Targets::one(path.as_deref());
    let string = |keys: &[&str]| keys.iter().find_map(|key| args[*key].as_str());
    let kind = name.to_ascii_lowercase();
    let kind = if kind == "str_replace_editor" {
        match args["command"].as_str() {
            Some("view") => "view",
            Some("create") => "create",
            Some("str_replace") => "replace",
            Some("insert") => "insert",
            _ => "edit",
        }
    } else {
        &kind
    };
    match kind {
        "read" | "read_image" | "read_text" | "view" | "view_image" => {
            let view = matches!(kind, "view" | "view_image");
            let range = &args["view_range"];
            let start = if view {
                range[0].as_u64()
            } else {
                args["offset"].as_u64()
            }
            .or_else(|| args["line_start"].as_u64())
            .or_else(|| args["start"].as_u64());
            targets.lines = start.filter(|s| *s > 0).map(|start| {
                let end = if view {
                    range[1].as_u64().filter(|n| *n >= start)
                } else {
                    args["limit"]
                        .as_u64()
                        .filter(|n| *n > 0)
                        .map(|n| start.saturating_add(n - 1))
                };
                LineSelection {
                    start: start as usize,
                    end: end.map(|n| n as usize),
                }
            });
            ToolCall::Read { targets, view }
        }
        "create" | "write" => ToolCall::Write(targets),
        "edit" | "insert" | "replace" => {
            let mode = match kind {
                "insert" => EditMode::Insert,
                "replace" => EditMode::Replace,
                _ => EditMode::Edit,
            };
            let old = if mode == EditMode::Insert {
                None
            } else {
                string(&["old_str", "old_string", "old", "before"]).map(str::to_owned)
            };
            let new = string(&["new_str", "new_string", "new", "after"]).map(str::to_owned);
            let anchor_line = args["insert_line"].as_u64().map(|n| n as usize);
            let hunks = (old.is_some() || new.is_some() || anchor_line.is_some())
                .then_some(MutationHunk {
                    path,
                    old,
                    new,
                    anchor_line,
                })
                .into_iter()
                .collect();
            ToolCall::Edit {
                targets,
                hunks,
                mode,
            }
        }
        "grep" | "search" | "web_search" | "glob" => {
            ToolCall::search(search_operand(Some(args)).as_deref(), path.as_deref())
        }
        "ls" | "list_directory" => ToolCall::List { path },
        "bash" | "pwsh" | "powershell" | "sh" | "cmd" | "fish" | "zsh" | "nu" | "nushell"
        | "shell" | "command" | "run_command" => {
            let identity = if matches!(kind, "command" | "run_command" | "shell") {
                args["shell"].as_str()
            } else {
                Some(kind)
            };
            ToolCall::command(
                Shell::explicit(identity),
                string(&["command", "cmd", "script"]),
                args["cwd"].as_str(),
            )
        }
        "ask_user_question" => {
            ToolCall::custom(Some("interaction"), Some("question"), None, Some(name))
        }
        _ => ToolCall::custom(None, Some(name), None, None),
    }
}

fn search_operand(arguments: Option<&Value>) -> Option<String> {
    use e_runtime::tool_data::literal_tool_text;
    let arguments = arguments?;
    ["pattern", "query"]
        .into_iter()
        .find_map(|key| literal_tool_text(arguments[key].as_str()?, 4096, false))
        .or_else(|| {
            let queries = arguments["queries"].as_array()?;
            let joined = queries
                .iter()
                .take(8)
                .filter_map(|query| literal_tool_text(query.as_str()?, 1024, false))
                .collect::<Vec<_>>()
                .join(" · ");
            literal_tool_text(&joined, 4096, false)
        })
}

fn normalize_mutation_hunk(hunk: HostMutationHunk) -> MutationHunk {
    MutationHunk {
        path: hunk.path,
        old: hunk.old_text,
        new: hunk.new_text,
        anchor_line: None,
    }
}

pub fn normalize_capability(name: &str, arguments: Option<&Value>) -> ToolCapability {
    native_call(name, arguments.unwrap_or(&Value::Null)).capability()
}

fn tool_path(arguments: &Value) -> Option<String> {
    ["path", "file_path", "filePath", "file", "image_path"]
        .into_iter()
        .find_map(|key| arguments.get(key).and_then(Value::as_str))
        .or_else(|| {
            arguments
                .get("target")
                .and_then(Value::as_str)
                .filter(|target| target.contains('/') || target.contains('\\'))
        })
        .and_then(e_runtime::tool_data::literal_tool_path)
}

fn normalize_status(status: String) -> AgentStatus {
    match status.as_str() {
        "idle" => AgentStatus::Idle,
        "running" => AgentStatus::Running,
        "waiting" => AgentStatus::Waiting,
        "error" => AgentStatus::Error,
        _ => AgentStatus::Custom(status),
    }
}

fn normalize_content(block: HostContentBlock) -> ContentBlock {
    match block {
        HostContentBlock::Text(text) => ContentBlock::Text(text),
        HostContentBlock::Reasoning(text) => ContentBlock::Reasoning(text),
        HostContentBlock::Image { label } => ContentBlock::Image { label },
        HostContentBlock::Other { block_type } => ContentBlock::Custom {
            namespace: "dsh".into(),
            kind: block_type,
        },
    }
}

fn normalize_message_source(source: HostMessageSource) -> MessageSource {
    MessageSource {
        kind: source.kind,
        form: source.form,
        summary: source.summary,
        producer: source.producer,
    }
}

fn normalize_usage(usage: HostTokenUsage) -> TokenUsage {
    TokenUsage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_read_tokens: usage.cache_read_tokens,
        cache_write_tokens: usage.cache_write_tokens,
    }
}

fn normalize_outcome(outcome: HostLifecycleOutcome) -> LifecycleOutcome {
    match outcome {
        HostLifecycleOutcome::Success => LifecycleOutcome::Success,
        HostLifecycleOutcome::Failure => LifecycleOutcome::Failure,
        HostLifecycleOutcome::Cancelled => LifecycleOutcome::Cancelled,
    }
}

fn normalize_session(session: SessionInfo) -> SessionSummary {
    SessionSummary {
        id: session.id,
        title: session.title,
        live: session.live,
        created_at: session.created_at,
        modified_at: None,
    }
}

fn normalize_model_provider(provider: ModelProviderInfo) -> ModelProvider {
    ModelProvider {
        id: provider.id,
        name: provider.name,
        models: provider.models.into_iter().map(normalize_model).collect(),
    }
}

fn normalize_model(model: ModelInfo) -> ModelDescriptor {
    ModelDescriptor {
        id: model.id,
        name: model.name,
        description: model.description,
        context_window: model.context_window,
        reasoning: model.reasoning.map(|reasoning| ModelReasoning {
            efforts: reasoning
                .efforts
                .into_iter()
                .map(|effort| ReasoningEffort {
                    id: effort.id,
                    name: effort.name,
                    description: effort.description,
                })
                .collect(),
            default_effort: reasoning.default_effort,
        }),
    }
}

fn normalize_model_selection(current: ModelCurrent) -> ModelSelection {
    ModelSelection {
        provider: current.provider,
        model: current.model,
        reasoning_effort: current.reasoning_effort,
    }
}

fn normalize_question(question: QuestionItem) -> Question {
    Question {
        id: question.id,
        question: question.question,
        header: question.header,
        options: question.options.map(|options| {
            options
                .into_iter()
                .map(|option| QuestionOption {
                    label: option.label,
                    description: option.description,
                })
                .collect()
        }),
        multi_select: question.multi_select,
    }
}

fn question_answer_to_wire(answer: UiQuestionAnswer) -> QuestionAnswer {
    QuestionAnswer {
        id: answer.id,
        selected: answer.selected,
        custom: answer.custom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use e_runtime::{
        agent::{ToolItem, ToolReference},
        tool_data::{ToolMetrics, ToolPreview, ToolPreviewPrimary},
    };

    #[test]
    fn compaction_model_metadata_matches_the_wire_contract() {
        let fixtures: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/testdata/dsh/wire-contract-fixtures.json"
        )))
        .unwrap();
        for event_type in ["compaction/start", "compaction/end"] {
            for variant in ["minimal", "full"] {
                let value = fixtures["hostEventExtensions"][event_type][variant].clone();
                let expected = value["data"]["modelName"].as_str().map(str::to_owned);
                let fact = normalize_host_event(HostEvent::from_value(value)).fact;
                let actual = match fact {
                    TimelineFact::CompactionStarted { model_name, .. }
                    | TimelineFact::CompactionFinished { model_name, .. } => model_name,
                    _ => panic!("compaction fact expected"),
                };
                assert_eq!(actual, expected);
            }
        }
    }

    #[test]
    fn image_prompt_is_base64_encoded_and_ordered_at_the_wire_boundary() {
        let message = agent_request_to_client(AgentRequest::Input {
            prompt: PromptInput {
                parts: vec![
                    PromptPart::Text("before".into()),
                    PromptPart::Image(e_tui::PromptImage {
                        media_type: "image/png".into(),
                        data: vec![0, 1, 2],
                        name: Some("clip.png".into()),
                    }),
                    PromptPart::Text("after".into()),
                ],
            },
        })
        .unwrap();
        let ClientMessage::Input { content, mode } = message else {
            panic!("expected input")
        };
        assert_eq!(mode, "queue");
        assert!(matches!(&content[0], WirePromptPart::Text { text } if text == "before"));
        assert!(matches!(
            &content[1],
            WirePromptPart::Image { media_type, data, name }
                if media_type == "image/png" && data == "AAEC" && name.as_deref() == Some("clip.png")
        ));
        assert!(matches!(&content[2], WirePromptPart::Text { text } if text == "after"));
    }

    #[test]
    fn asap_queue_wire_preserves_snapshot_and_operation_outcome() {
        let message: ServerMessage = serde_json::from_value(serde_json::json!({
            "type": "asap-queue", "sessionId": "s1", "prompts": ["same", "same"],
            "operation": "clear", "error": "cannot clear"
        }))
        .unwrap();
        assert!(matches!(normalize_server_message(message).unwrap(),
            AgentEvent::Interaction(InteractionEvent::AsapQueue {
                session_id, prompts, operation: Some(e_tui::agent::AsapQueueOperation::Clear),
                error: Some(error),
            }) if session_id == "s1" && prompts == ["same", "same"] && error == "cannot clear"));
        assert_eq!(
            serde_json::to_value(agent_request_to_client(AgentRequest::ClearAsap).unwrap())
                .unwrap(),
            serde_json::json!({"type": "clear-asap"})
        );
    }

    #[test]
    fn steering_prompt_sets_the_wire_input_mode() {
        let message = agent_request_to_client(AgentRequest::Steer {
            prompt: PromptInput::text("now"),
        })
        .unwrap();
        assert_eq!(
            serde_json::to_value(message).unwrap(),
            serde_json::json!({
                "type": "input",
                "content": [{"type": "text", "text": "now"}],
                "mode": "steer"
            })
        );
    }

    #[test]
    fn tool_frame_is_normalized_before_frontend_projection() {
        let wire = ServerMessage::from_wire(
            r#"{"type":"event","event":{"seq":7,"type":"tool/call","data":{"callId":"c1","name":"str_replace_editor","arguments":"{\"command\":\"view\",\"path\":\"src/main.rs\"}"}}}"#,
        )
        .expect("tool event parses");
        let event = normalize_server_message(wire).unwrap();
        let AgentEvent::Timeline(TimelineEvent::Append(record)) = event else {
            panic!("expected normalized timeline event");
        };
        let TimelineFact::ToolCall(activity) = record.fact else {
            panic!("expected normalized tool call");
        };
        assert_eq!(activity.capability, ToolCapability::View);
        assert_eq!(activity.label, "view");
        assert_eq!(activity.summary, "src/main.rs");
        assert!(matches!(
            activity.items.as_slice(),
            [ToolItem {
                reference: ToolReference::Lines { path, start: 1, lines },
                ..
            }] if path == "src/main.rs" && lines.is_empty()
        ));
    }

    #[test]
    fn str_replace_editor_view_produces_location_preview() {
        let activity = normalize_tool_call(
            "c1".into(),
            "str_replace_editor".into(),
            r#"{"command":"view","path":"/repo/src/main.rs","view_range":[12,20]}"#.into(),
        );
        let preview = activity.preview.expect("view call carries a preview seed");
        assert_eq!(preview.name, "view");
        assert!(matches!(
            &preview.primary,
            ToolPreviewPrimary::Location {
                path,
                lines: Some(LineSelection {
                    start: 12,
                    end: Some(20)
                })
            } if path == "/repo/src/main.rs"
        ));
        assert!(preview.secondary.is_none());
    }

    #[test]
    fn read_offset_limit_produces_closed_line_selection() {
        let activity = normalize_tool_call(
            "c1".into(),
            "read".into(),
            r#"{"file_path":"/repo/a.rs","offset":5,"limit":10}"#.into(),
        );
        let preview = activity.preview.expect("read call carries a preview seed");
        assert!(matches!(
            &preview.primary,
            ToolPreviewPrimary::Location {
                path,
                lines: Some(LineSelection {
                    start: 5,
                    end: Some(14)
                })
            } if path == "/repo/a.rs"
        ));
    }

    #[test]
    fn str_replace_produces_requested_mutation_hunks() {
        let activity = normalize_tool_call(
            "c1".into(),
            "str_replace_editor".into(),
            r#"{"command":"str_replace","path":"/repo/a.rs","old_str":"hello","new_str":"hi"}"#
                .into(),
        );
        assert!(
            activity.preview.is_none(),
            "mutations preview via reference"
        );
        assert!(matches!(
            activity.reference,
            Some(ToolReference::Hunks(ref hunks))
                if hunks.len() == 1
                    && hunks[0].old.as_deref() == Some("hello")
                    && hunks[0].new.as_deref() == Some("hi")
                    && hunks[0].anchor_line.is_none()
        ));
    }

    #[test]
    fn insert_produces_addition_only_hunk_with_anchor() {
        let activity = normalize_tool_call(
            "c1".into(),
            "str_replace_editor".into(),
            r#"{"command":"insert","path":"/repo/a.rs","insert_line":3,"new_str":"use x;"}"#.into(),
        );
        assert!(matches!(
            activity.reference,
            Some(ToolReference::Hunks(ref hunks))
                if hunks.len() == 1
                    && hunks[0].old.is_none()
                    && hunks[0].new.as_deref() == Some("use x;")
                    && hunks[0].anchor_line == Some(3)
        ));
    }

    #[test]
    fn shell_tools_keep_distinct_preview_names() {
        let bash = normalize_tool_call("c1".into(), "bash".into(), r#"{"command":"ls"}"#.into());
        let pwsh = normalize_tool_call("c2".into(), "pwsh".into(), r#"{"command":"ls"}"#.into());
        let bash_preview = bash.preview.expect("bash preview");
        let pwsh_preview = pwsh.preview.expect("pwsh preview");
        assert_eq!(bash_preview.name, "bash");
        assert_eq!(pwsh_preview.name, "pwsh");
        assert!(matches!(
            &pwsh_preview.primary,
            ToolPreviewPrimary::Command { command, metrics }
                if command == "ls" && *metrics == ToolMetrics::default()
        ));
    }

    #[test]
    fn shell_tools_preserve_transcript_label_and_command_is_fallback() {
        let bash = normalize_tool_call("c1".into(), "bash".into(), r#"{"command":"ls"}"#.into());
        let pwsh = normalize_tool_call("c2".into(), "pwsh".into(), r#"{"command":"ls"}"#.into());
        let cmd = normalize_tool_call("c3".into(), "cmd".into(), r#"{"command":"dir"}"#.into());
        assert_eq!(bash.label, "bash");
        assert_eq!(pwsh.label, "pwsh");
        assert_eq!(cmd.label, "cmd");
        // A Command-capability name that is not a recognized shell falls back
        // to the generic `command` label.
        let weird = normalize_tool_call(
            "c4".into(),
            "run_command".into(),
            r#"{"command":"x"}"#.into(),
        );
        assert_eq!(weird.label, "command");
        assert_eq!(weird.metadata.unwrap().shell.as_deref(), Some("unknown"));
        for (native, expected) in [
            ("PowerShell.exe", "powershell"),
            ("pwsh.exe", "pwsh"),
            ("Elvish", "elvish"),
            ("token-private", "unknown"),
        ] {
            let call = normalize_tool_call(
                "c5".into(),
                "run_command".into(),
                serde_json::json!({"command":"bash -c test", "shell":native}).to_string(),
            );
            assert_eq!(call.metadata.unwrap().shell.as_deref(), Some(expected));
        }
    }

    #[test]
    fn named_tool_does_not_project_arguments_as_operands() {
        let wire = ServerMessage::from_wire(
            r#"{"type":"event","event":{"seq":7,"type":"tool/call","data":{"callId":"c1","name":"mcp__fixture__search_logs","arguments":"{\"query\":\"private-marker\"}"}}}"#,
        ).unwrap();
        let AgentEvent::Timeline(TimelineEvent::Append(record)) =
            normalize_server_message(wire).unwrap()
        else {
            panic!("expected normalized timeline event")
        };
        let TimelineFact::ToolCall(activity) = record.fact else {
            panic!("expected tool call")
        };
        assert_eq!(activity.label, "mcp__fixture__search_logs");
        assert!(activity.summary.is_empty());
        assert!(activity.reference.is_none() && activity.items.is_empty());
        assert!(matches!(
            activity.preview.unwrap().primary,
            ToolPreviewPrimary::Named { tool, server: None } if tool == "mcp__fixture__search_logs"
        ));
    }

    #[test]
    fn nested_dispatch_enriches_its_row_without_settling_a_sibling() {
        use e_tui::{
            display::{ActivityState as DisplayState, DisplayId, DisplayItem},
            runtime::RuntimeState,
            PreviewContent, PreviewRef, ToolPreviewSecondary,
        };

        let mut state = RuntimeState::default();
        for (seq, kind, data) in [
            (
                1,
                "tool/call",
                serde_json::json!({"callId":"root","name":"code"}),
            ),
            (
                2,
                "tool/code-dispatch-start",
                serde_json::json!({"rootCallId":"root","parentCallId":"root","subCallId":"shell","name":"bash"}),
            ),
            (
                3,
                "tool/code-dispatch-start",
                serde_json::json!({"rootCallId":"root","parentCallId":"shell","subCallId":"read","name":"read","arguments":{"path":"src/a.rs"}}),
            ),
            (
                4,
                "tool/code-dispatch",
                serde_json::json!({"subCallId":"shell","name":"bash","arguments":{"script":"git status --short"},"content":[{"type":"text","text":"fixture status"}]}),
            ),
        ] {
            let wire =
                serde_json::json!({"type":"event","event":{"seq":seq,"type":kind,"data":data}});
            let wire = ServerMessage::from_wire(&wire.to_string()).unwrap();
            let AgentEvent::Timeline(TimelineEvent::Append(record)) =
                normalize_server_message(wire).unwrap()
            else {
                panic!("expected timeline event")
            };
            state.apply_host_event(&record);
        }
        let shell = DisplayId::correlated("code-dispatch", "shell");
        let read = DisplayId::correlated("code-dispatch", "read");
        let DisplayItem::Activity(shell_row) = &state.transcript.get(&shell).unwrap().item else {
            panic!("expected shell row")
        };
        let DisplayItem::Activity(read_row) = &state.transcript.get(&read).unwrap().item else {
            panic!("expected read row")
        };
        assert_eq!(shell_row.summary, "git status --short");
        assert_eq!(shell_row.state, DisplayState::Success);
        assert_eq!(read_row.summary, "src/a.rs");
        assert_eq!(read_row.state, DisplayState::Running);
        assert_eq!(read_row.parent_id.as_ref(), Some(&shell));
        assert_eq!(read_row.depth, shell_row.depth + 1);
        assert!(
            matches!(state.preview_refs.get(&shell), Some(PreviewRef::Inline {
            content: PreviewContent::Tool(ToolPreview {
                primary: ToolPreviewPrimary::Command { command, .. },
                secondary: Some(ToolPreviewSecondary::Terminal { output, .. }), ..
            }), ..
        }) if command == "git status --short" && output == "fixture status")
        );
    }

    #[test]
    fn trimmed_mutation_targets_and_search_reach_the_activity_and_preview() {
        use e_tui::{display::DisplayItem, runtime::RuntimeState, PreviewContent, PreviewRef};

        let mut state = RuntimeState::default();
        for wire in [
            r#"{"type":"event","event":{"seq":1,"type":"tool/call","data":{"callId":"edit","name":"str_replace_editor","arguments":"{\"command\":\"str_replace\",\"path\":\"src/a.rs\"}"}}}"#,
            r#"{"type":"event","event":{"seq":2,"type":"tool/result","data":{"message":{"content":[{"toolCallId":"edit","content":[{"type":"text","text":"ok"}]}]},"meta":{"dshTuiTrimmed":true,"diffs":[{"path":"src/a.rs"},{"path":"src/b.rs"}]}}}}"#,
            r#"{"type":"event","event":{"seq":3,"type":"tool/call","data":{"callId":"search","name":"grep","arguments":"{\"pattern\":\"cargo profiles\",\"path\":\"doco\"}"}}}"#,
        ] {
            let wire = ServerMessage::from_wire(wire).unwrap();
            let AgentEvent::Timeline(TimelineEvent::Append(record)) =
                normalize_server_message(wire).unwrap()
            else {
                panic!("expected timeline event")
            };
            state.apply_host_event(&record);
        }
        for (id, summary) in [
            ("edit", "src/a.rs (+1)"),
            ("search", "\"cargo profiles\" at \"doco\""),
        ] {
            let row_id = &state.projector.tool_calls[id];
            let DisplayItem::Activity(row) = &state.transcript.get(row_id).unwrap().item else {
                panic!("expected tool row")
            };
            assert_eq!(row.summary, summary);
            let PreviewRef::Inline {
                content: PreviewContent::Tool(preview),
                ..
            } = &state.preview_refs[row_id]
            else {
                panic!("expected typed Preview")
            };
            match &preview.primary {
                ToolPreviewPrimary::Locations {
                    paths,
                    omitted: false,
                } if id == "edit" => assert_eq!(paths, &["src/a.rs", "src/b.rs"]),
                ToolPreviewPrimary::Search {
                    query,
                    path: Some(path),
                } if id == "search" => {
                    assert_eq!((query.as_str(), path.as_str()), ("cargo profiles", "doco"))
                }
                _ => panic!("unexpected Preview: {preview:?}"),
            }
        }
    }

    #[test]
    fn tool_result_meta_diffs_narrow_to_mutation_hunks() {
        let wire = ServerMessage::from_wire(
            r#"{"type":"event","event":{"seq":8,"type":"tool/result","data":{"message":{"content":[{"toolCallId":"c1","isError":false,"content":[{"type":"text","text":"[exit code: 7]"}]}]},"meta":{"diffs":[{"path":"/repo/a.rs","oldText":"hello","newText":"hi"}]}}}}"#,
        )
        .expect("tool result parses");
        let event = normalize_server_message(wire).unwrap();
        let AgentEvent::Timeline(TimelineEvent::Append(record)) = event else {
            panic!("expected normalized timeline event");
        };
        let TimelineFact::ToolResult {
            mutation_hunks,
            state,
            ..
        } = record.fact
        else {
            panic!("expected tool result");
        };
        assert_eq!(
            state,
            ActivityState::Success,
            "file contents are not shell status"
        );
        assert_eq!(mutation_hunks.len(), 1);
        assert_eq!(mutation_hunks[0].old.as_deref(), Some("hello"));
        assert_eq!(mutation_hunks[0].new.as_deref(), Some("hi"));
    }

    #[test]
    fn question_action_maps_to_existing_wire_shape() {
        let message = agent_request_to_client(AgentRequest::AnswerQuestions {
            request_id: "rpc-1".into(),
            answers: vec![UiQuestionAnswer {
                id: "q1".into(),
                selected: vec!["A".into()],
                custom: None,
            }],
        })
        .unwrap();
        assert!(matches!(
            message,
            ClientMessage::AnswerQuestions { rpc_id, answers }
                if rpc_id == "rpc-1"
                    && answers.len() == 1
                    && answers[0].selected == ["A"]
        ));
    }

    #[test]
    fn attached_session_is_normalized_at_the_dsh_boundary() {
        let event = normalize_server_message(ServerMessage::Welcome {
            protocol_version: Some(WIRE_PROTOCOL_VERSION),
            max_frame_bytes: Some(1024),
            input_admission: false,
            input_settlement: false,
            session_id: "s1".into(),
            status: "idle".into(),
            provider: Some("p".into()),
            model: Some("m".into()),
            mode: Some("standard".into()),
            title: Some("title".into()),
            cwd: Some("C:\\work".into()),
        })
        .unwrap();
        assert!(matches!(
            event,
            AgentEvent::Session(SessionEvent::Attached(AttachedSession {
                id,
                protocol_version: Some(version),
                max_frame_bytes: Some(1024),
                workspace: Some(cwd),
                ..
            })) if id == "s1" && version == WIRE_PROTOCOL_VERSION && cwd == "C:\\work"
        ));
    }

    #[test]
    fn protocol_mismatch_becomes_a_provider_formatted_fatal_event() {
        let event = normalize_server_message(ServerMessage::Welcome {
            protocol_version: Some(WIRE_PROTOCOL_VERSION + 1),
            max_frame_bytes: Some(1024),
            input_admission: false,
            input_settlement: false,
            session_id: "s1".into(),
            status: "idle".into(),
            provider: None,
            model: None,
            mode: None,
            title: None,
            cwd: None,
        })
        .unwrap();
        assert!(matches!(
            event,
            AgentEvent::Interaction(InteractionEvent::Error { code, message })
                if code == "fatal"
                    && message.contains("bridge protocol mismatch")
                    && message.contains("rebuild/reinstall `e`")
        ));
    }
}
