//! Extension-UI request correlation and response projection for Pi.

use e_runtime::agent::{
    timeline::TimelineFact, AgentEvent, InteractionEvent, Question, QuestionOption, SessionEvent,
    ToolCapability,
};

use super::super::protocol::{
    extension_dialog, extension_ui_request, ExtensionUiRequest, RpcRecord,
};

use super::{AdapterOutput, PendingExtensionUi, PiAdapter};

pub const UNSUPPORTED_SHARED_DECISION: &str = "pi-shared-unsupported-decision";

pub(super) fn unsupported_shared_decision() -> AdapterOutput {
    AdapterOutput::event(AgentEvent::Interaction(InteractionEvent::Error {
        code: UNSUPPORTED_SHARED_DECISION.into(),
        message: "Pi extension decision is unsupported on this binding".into(),
    }))
}

pub(super) fn request(adapter: &mut PiAdapter, record: RpcRecord) -> AdapterOutput {
    let method = record.string("method");
    if method == Some("setStatus") {
        return super::status::update(
            adapter,
            record.string("statusKey").map(str::to_owned),
            record.string("statusText").map(str::to_owned),
        );
    }
    if !extension_dialog(method)
        && !matches!(method, Some("notify" | "setTitle" | "set_editor_text"))
    {
        return adapter.extension_notice(&record);
    }
    let request = match extension_ui_request(&record) {
        Ok(request) => request,
        Err(_) if adapter.shared_extension_ui => {
            adapter.extension_ui.clear();
            return unsupported_shared_decision();
        }
        Err(error) => return adapter.protocol_error(error.to_string()),
    };
    if adapter.shared_extension_ui {
        let displayable = |text: &str| {
            text.len() <= 4096
                && !text.trim().is_empty()
                && !text.chars().any(|ch| ch.is_control() && ch != '\n')
        };
        match request.method.as_str() {
            "select" | "confirm"
                if adapter.last_attached_session.is_some()
                    && adapter.is_streaming
                    && adapter.extension_ui.is_empty()
                    && request.id.len() <= 256
                    && !request.id.trim().is_empty()
                    && !request.id.chars().any(char::is_control)
                    && request.title.as_deref().is_none_or(displayable)
                    && request.message.as_deref().is_none_or(displayable)
                    && if request.method == "confirm" {
                        request
                            .title
                            .as_deref()
                            .is_some_and(|title| !title.contains('\n'))
                    } else {
                        !request.options.is_empty()
                            && request.options.len() <= 32
                            && request
                                .options
                                .iter()
                                .all(|option| displayable(option) && !option.contains('\n'))
                    } =>
            {
                if let Some(value) = record.field("timeout").filter(|v| !v.is_null()) {
                    let Some(ms) = value.as_f64() else {
                        return unsupported_shared_decision();
                    };
                    if ms != 0.0 && !(1.0..=2147483647.0).contains(&ms) {
                        return AdapterOutput::default();
                    }
                }
            }
            "notify" | "setTitle" | "set_editor_text" => {}
            _ => {
                adapter.extension_ui.clear();
                return unsupported_shared_decision();
            }
        }
    }
    match request.method.as_str() {
        "select" => question(adapter, request, PendingExtensionUi::Select, true),
        "input" => question(adapter, request, PendingExtensionUi::Input, false),
        "editor" => question(adapter, request, PendingExtensionUi::Editor, false),
        "confirm" => {
            adapter
                .extension_ui
                .insert(request.id.clone(), PendingExtensionUi::Confirm);
            AdapterOutput::event(AgentEvent::Interaction(InteractionEvent::Approval {
                id: request.id,
                capability: ToolCapability::Generic,
                label: request.title.unwrap_or_else(|| "Confirm".into()),
                reason: request.message.unwrap_or_default(),
                review: None,
            }))
        }
        "notify" => {
            let message = request.message.unwrap_or_default();
            if request.notify_type.as_deref() == Some("error") {
                AdapterOutput::event(AgentEvent::Interaction(InteractionEvent::Error {
                    code: "pi-notify".into(),
                    message,
                }))
            } else {
                adapter.timeline(TimelineFact::Custom {
                    namespace: "pi".into(),
                    kind: Some("notification".into()),
                    summary: Some(message),
                })
            }
        }
        "set_editor_text" => {
            AdapterOutput::event(AgentEvent::Interaction(InteractionEvent::SetEditorText {
                text: request.text.unwrap_or_default(),
            }))
        }
        "setTitle" => AdapterOutput::event(AgentEvent::Session(SessionEvent::Title(
            request.title.unwrap_or_default(),
        ))),
        _ => AdapterOutput::default(),
    }
}

pub(super) fn question(
    adapter: &mut PiAdapter,
    request: ExtensionUiRequest,
    method: PendingExtensionUi,
    has_options: bool,
) -> AdapterOutput {
    adapter.extension_ui.insert(request.id.clone(), method);
    let question = Question {
        id: "value".into(),
        question: request
            .message
            .or(request.placeholder)
            .or(request.prefill)
            .unwrap_or_else(|| request.title.clone().unwrap_or_default()),
        header: request.title,
        options: has_options.then(|| {
            request
                .options
                .into_iter()
                .map(|label| QuestionOption {
                    label,
                    description: None,
                    recommended: false,
                })
                .collect()
        }),
        multi_select: false,
        allow_other: false,
    };
    AdapterOutput::event(AgentEvent::Interaction(InteractionEvent::Question {
        request_id: request.id,
        session_id: if adapter.shared_extension_ui {
            adapter
                .last_attached_session
                .clone()
                .expect("qualified native attachment")
        } else {
            adapter.session_id.clone()
        },
        questions: vec![question],
        follow_up: false,
    }))
}
