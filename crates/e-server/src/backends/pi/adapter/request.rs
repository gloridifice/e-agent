//! Outbound provider-neutral request routing for Pi RPC.

use e_runtime::{
    action::AgentRequest,
    agent::{AgentEvent, InteractionEvent, TimelineEvent},
};

use super::super::protocol::{ExtensionUiResponse, RpcCommand, StreamingBehavior};

use super::{
    extension, session, AdapterOutput, NewSubmission, PendingExtensionUi, PendingReload, PiAdapter,
    ReloadStep,
};

fn admission_limit(code: &str) -> AdapterOutput {
    AdapterOutput::event(AgentEvent::Interaction(InteractionEvent::Error {
        code: code.into(),
        message: "Wait for outstanding prompt admissions to settle".into(),
    }))
}

fn command_line(adapter: &mut PiAdapter, line: String, record_id: Option<u64>) -> AdapterOutput {
    if let Some(output) = super::fork::command(adapter, &line) {
        return output;
    }
    let line = normalize_skill_line(line);
    let skill = line.starts_with("/skill:");
    if line.trim() == "/reload" {
        if !adapter.reload_available {
            return adapter.unsupported("Pi resource reload companion unavailable; restart `e`");
        }
        if adapter.is_streaming {
            return adapter.unsupported("Wait for Pi to become idle before /reload");
        }
        adapter.btw_available = false; // Re-discover the command after resource replacement.
        let id = adapter.request_id("reload");
        adapter.pending_reload = Some(PendingReload {
            id: id.clone(),
            step: ReloadStep::CompanionPrompt,
            error: None,
        });
        adapter.configuration_request = Some(id.clone());
        return AdapterOutput::command(RpcCommand::Prompt {
            id: Some(id),
            message: format!("/{}", super::RELOAD_COMMAND),
            streaming_behavior: None,
        });
    }
    if let Some(rest) = line
        .strip_prefix("/compact")
        .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return super::compaction::command(adapter, rest);
    }
    let id = adapter.request_id("command");
    // Its response triggers a same-session state refresh that reports
    // extension-side session renames.
    adapter.pending_command_prompt = Some(id.clone());
    prompt_command(
        adapter,
        id,
        line,
        (skill && adapter.is_streaming).then_some(StreamingBehavior::Steer),
        record_id,
    )
}

pub(super) fn prompt_command(
    adapter: &mut PiAdapter,
    id: String,
    line: String,
    streaming_behavior: Option<StreamingBehavior>,
    record_id: Option<u64>,
) -> AdapterOutput {
    let mut message = normalize_skill_line(line);
    let prompt = e_runtime::PromptInput::text(message.clone());
    let counted = id.starts_with("pie-command-") && prompt.skill_invocation().is_none();
    if adapter.pending_prompt_admissions.len() + adapter.pending_command_states.len()
        >= super::MAX_PENDING_PROMPT_ADMISSIONS
    {
        adapter.pending_command_prompt = None;
        let code = if counted {
            "command-failed"
        } else if prompt.skill_invocation().is_some() {
            "skill-failed"
        } else {
            "input-failed"
        };
        return admission_limit(code);
    }
    if let Some((name, text)) = prompt.skill_invocation() {
        message = format!("/skill:{name}");
        if !text.is_empty() {
            message.push(' ');
            message.push_str(text);
            session::note_first_user_title(adapter, text);
            adapter.pending_skill_prompt = Some(super::PendingSkillPrompt { id: id.clone() });
        }
    }
    adapter.pending_prompt_admissions.insert(
        id.clone(),
        super::PendingPromptAdmission {
            session_id: adapter.session_id.clone(),
            counted,
        },
    );
    let dispatched = AgentEvent::Interaction(InteractionEvent::PromptDispatched {
        record_id,
        request_id: id.clone(),
        session_id: super::queue::session_key(adapter),
    });
    let mut output = AdapterOutput::command(RpcCommand::Prompt {
        id: Some(id),
        message,
        streaming_behavior,
    });
    output.events.push(dispatched);
    output
}

fn normalize_skill_line(line: String) -> String {
    line.strip_prefix("/skill ")
        .map(|name| format!("/skill:{}", name.trim_start()))
        .unwrap_or(line)
}

pub(super) fn route(adapter: &mut PiAdapter, request: AgentRequest) -> AdapterOutput {
    let (request, record_id) = match request {
        AgentRequest::Record { record_id, request } => (*request, Some(record_id)),
        request => (request, None),
    };
    let mut output = super::retry::before_request(adapter, &request);
    output.merge(route_request(adapter, request, record_id));
    output
}

fn route_request(
    adapter: &mut PiAdapter,
    request: AgentRequest,
    record_id: Option<u64>,
) -> AdapterOutput {
    match request {
        AgentRequest::Record { .. } => adapter.protocol_error("Nested Record submission".into()),
        AgentRequest::GenerateText {
            id,
            instruction,
            text,
            max_tokens,
        } => super::btw::generate(adapter, id, instruction, text, max_tokens),
        AgentRequest::Btw {
            session_id,
            question,
        } => super::btw::request(adapter, session_id, question),
        AgentRequest::Mcp(request) => super::mcp::request(adapter, request),
        AgentRequest::Input { prompt } => {
            let Some(text) = prompt.plain_text().map(str::to_owned) else {
                return adapter
                    .unsupported("Pi image prompts must be pasted as temporary file paths");
            };
            // The first prompt of an unnamed session is its title in the
            // session list; report it immediately so the status bar stops
            // showing `新会话` as soon as the conversation starts.
            session::note_first_user_title(adapter, &text);
            let id = adapter.request_id("prompt");
            if adapter.pending_prompt_admissions.len() + adapter.pending_command_states.len()
                >= super::MAX_PENDING_PROMPT_ADMISSIONS
            {
                return admission_limit("input-failed");
            }
            adapter.pending_prompt_admissions.insert(
                id.clone(),
                super::PendingPromptAdmission {
                    session_id: adapter.session_id.clone(),
                    counted: false,
                },
            );
            let mut output = AdapterOutput::command(RpcCommand::Prompt {
                id: Some(id.clone()),
                message: text,
                streaming_behavior: adapter.is_streaming.then_some(StreamingBehavior::Steer),
            });
            output.events.push(AgentEvent::Interaction(
                InteractionEvent::PromptDispatched {
                    record_id,
                    request_id: id,
                    session_id: super::queue::session_key(adapter),
                },
            ));
            output.events.extend(session::title_events(adapter));
            output
        }
        AgentRequest::Steer { prompt } => {
            let Some(text) = prompt.plain_text().map(str::to_owned) else {
                return super::queue::event(
                    adapter,
                    Some(e_runtime::agent::AsapQueueOperation::Submit),
                    Some("Pi image prompts must be pasted as temporary file paths".into()),
                );
            };
            let id = adapter.request_id("asap");
            adapter.pending_queue.operation = Some((
                id.clone(),
                e_runtime::agent::AsapQueueOperation::Submit,
                super::queue::session_key(adapter),
            ));
            AdapterOutput::command(RpcCommand::Prompt {
                id: Some(id),
                message: text,
                streaming_behavior: Some(StreamingBehavior::Steer),
            })
        }
        AgentRequest::ClearAsap => {
            let id = adapter.request_id("clear-asap");
            adapter.pending_queue.operation = Some((
                id.clone(),
                e_runtime::agent::AsapQueueOperation::Clear,
                super::queue::session_key(adapter),
            ));
            AdapterOutput::command(RpcCommand::ClearQueue { id: Some(id) })
        }
        AgentRequest::NewInput { mode: _, prompt } => {
            let Some(text) = prompt.plain_text().map(str::to_owned) else {
                return adapter
                    .unsupported("Pi image prompts must be pasted as temporary file paths");
            };
            let id = adapter.request_id("new");
            adapter.configuration_request = Some(id.clone());
            adapter.pending_new.insert(
                id.clone(),
                NewSubmission {
                    record_id,
                    text: normalize_skill_line(text),
                    model: adapter.current_model.clone(),
                    thinking_level: adapter.thinking_level.clone(),
                },
            );
            AdapterOutput::command(RpcCommand::NewSession { id: Some(id) })
        }
        AgentRequest::Command { line, images } => {
            if images.is_empty() {
                command_line(adapter, line, record_id)
            } else {
                adapter.unsupported("Pi command images must be pasted as temporary file paths")
            }
        }
        AgentRequest::Interrupt => {
            if let Some(output) = super::fork::interrupt(adapter) {
                return output;
            }
            super::compaction::interrupt(adapter);
            adapter.pending_skill_prompt = None;
            let id = adapter.request_id("interrupt-abort");
            adapter.pending_interrupt = Some(id.clone());
            adapter.interrupt_context = Some((adapter.session_id.clone(), adapter.run_generation));
            AdapterOutput::command(RpcCommand::Abort { id: Some(id) })
        }
        AgentRequest::Attach { session_id } => {
            // Force the post-switch refresh to re-emit `Attached` even when the
            // resolved session key equals the last reported one (explicit re-attach).
            adapter.last_attached_session = None;
            let id = adapter.request_id("resume-switch");
            adapter.pending_resume = Some(id.clone());
            AdapterOutput::command(RpcCommand::SwitchSession {
                id: Some(id),
                session_path: session_id,
            })
        }
        // The runner services viewport-driven native discovery on a blocking worker.
        AgentRequest::ListSessions => AdapterOutput::default(),
        AgentRequest::DecideApproval { .. } => {
            adapter.unsupported("Pi does not use binding-owned approvals")
        }
        AgentRequest::ApprovalAnswer { id, allow } => {
            let response = match adapter.extension_ui.remove(&id) {
                Some(PendingExtensionUi::Confirm) => {
                    ExtensionUiResponse::Confirmed { confirmed: allow }
                }
                Some(PendingExtensionUi::ToolPermission { allow: once, deny }) => {
                    ExtensionUiResponse::Value {
                        value: if allow { once } else { deny },
                    }
                }
                _ => {
                    return adapter
                        .unsupported("Pi RPC does not expose a separate approval response")
                }
            };
            AdapterOutput::command(RpcCommand::ExtensionUiResponse { id, response })
        }
        AgentRequest::AnswerQuestions {
            request_id,
            answers,
        } => {
            if let Some(output) = super::fork::answer(adapter, &request_id, &answers) {
                output
            } else {
                extension::answer_question(adapter, request_id, answers)
            }
        }
        AgentRequest::CancelQuestions { request_id } => {
            if let Some(output) = super::fork::cancel(adapter, &request_id) {
                return output;
            }
            if adapter.extension_ui.remove(&request_id).is_some() {
                AdapterOutput::command(RpcCommand::ExtensionUiResponse {
                    id: request_id,
                    response: ExtensionUiResponse::Cancelled { cancelled: true },
                })
            } else {
                AdapterOutput::default()
            }
        }
        AgentRequest::History { .. } => {
            AdapterOutput::event(AgentEvent::Timeline(TimelineEvent::History {
                records: Vec::new(),
                has_more: false,
            }))
        }
        AgentRequest::CapturePromptState { record_id } => {
            super::prompt_state::request(adapter, record_id)
        }
        AgentRequest::ModelGet => {
            if super::compaction::controls_open(adapter) {
                super::model::available_model_catalog(adapter)
            } else {
                AdapterOutput {
                    commands: adapter.model_refresh_commands(),
                    events: Vec::new(),
                }
            }
        }
        AgentRequest::ModelSet {
            provider,
            model,
            reasoning_effort,
        } => {
            let same_model = adapter.current_model.as_ref().is_some_and(|current| {
                current.get("provider").and_then(serde_json::Value::as_str)
                    == Some(provider.as_str())
                    && current.get("id").and_then(serde_json::Value::as_str) == Some(model.as_str())
            });
            if same_model && adapter.pending_compaction.is_none() {
                if let Some(level) = reasoning_effort {
                    let id = adapter.request_id("thinking");
                    adapter.configuration_request = Some(id.clone());
                    return AdapterOutput::command(RpcCommand::SetThinkingLevel {
                        id: Some(id),
                        level,
                    });
                }
            }
            let id = adapter.request_id("model");
            adapter.configuration_request = Some(id.clone());
            adapter
                .pending_model_effort
                .insert(id.clone(), reasoning_effort.clone());
            super::compaction::begin_model_selection(
                adapter,
                id.clone(),
                provider.clone(),
                model.clone(),
                reasoning_effort,
            );
            AdapterOutput::command(RpcCommand::SetModel {
                id: Some(id),
                provider,
                model_id: model,
            })
        }
        AgentRequest::Ping => AdapterOutput::command(RpcCommand::GetState {
            id: Some(adapter.request_id("state")),
        }),
    }
}
