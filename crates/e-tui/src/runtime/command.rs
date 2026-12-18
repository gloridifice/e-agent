//! Central slash-command registry and dispatcher.
//!
//! Every optimized (built-in) command is declared exactly once in
//! [`BUILTIN_COMMANDS`]: the same entry owns its description, argument
//! completion policy, and runtime effect. DSH/plugin commands arrive as
//! [`CommandDescriptor`] descriptors and are merged into discovery automatically;
//! built-ins win name collisions while unknown names use the generic bridge
//! executor.

use std::sync::{Arc, Mutex};

pub use crate::command_catalog::{
    builtin_command, completion_context, match_command_catalog, BuiltinCommand, CommandCandidate,
    CommandSource, CompletionKind, FixedSubcommandAction, BUILTIN_COMMANDS,
};
use crate::runtime::state::RuntimeState;
use crate::{
    agent::{CommandDescriptor, ModelProvider, ModelSelection},
    AgentRequest, Config, Theme,
};
use crate::{
    catalog::resolve_model_reference,
    command_catalog::{
        parse_command_line as parse_line, resolve_fixed_subcommand, CommandAction, NewMode,
    },
    i18n::{tr, tr_args, Language},
    input_page::InputPageSession,
    model_picker::{ModelRouteIntent, ModelRouteTarget},
    ThemeFile,
};

#[derive(Default)]
pub struct CommandOutcome {
    pub custom_prompt: Option<crate::custom_prompt::CustomPrompt>,
    pub outbound: Vec<AgentRequest>,
    /// The outbound command runs through `commands.execute` and remains
    /// interruptible until its direct result/error arrives.
    pub starts_interruptible_command: bool,
    pub reload_config: bool,
    pub config_changed: bool,
    pub restore_input: bool,
    pub new_conversation: bool,
    pub activate_reading: bool,
    pub history: Option<FixedSubcommandAction>,
    pub copy_markdown: Option<String>,
    pub open_help: bool,
    pub quit: bool,
}

pub struct LocalCommandContext<'a> {
    pub language: Language,
    pub input_page: &'a mut Option<InputPageSession>,
    pub integrated_commands: &'a [CommandDescriptor],
    pub config: &'a mut Config,
    pub themes: &'a mut Vec<ThemeFile>,
    pub new_modes: &'a [NewMode],
    pub model_providers: &'a [ModelProvider],
    pub current_model: Option<&'a ModelSelection>,
    pub input_paste_placeholder_chars: &'a mut usize,
    pub input_history_limit: &'a mut usize,
    pub theme: &'a mut Theme,
    /// A question page or approval card is open (the caller reads the live
    /// interaction, which is not reachable through the state lock while the
    /// main loop holds the InteractionModel out of RuntimeState).
    pub question_open: bool,
    pub approval_open: bool,
    pub state: &'a Arc<Mutex<RuntimeState>>,
}

pub(crate) fn temporary_route_compatible(line: &str) -> bool {
    if line.starts_with(['!']) || line.starts_with("//") {
        return false;
    }
    let Some((name, input)) = parse_line(line) else {
        return true;
    };
    if is_colon_skill_invocation(name) || (name == "skill" && !input.trim().is_empty()) {
        return true;
    }
    if name.eq_ignore_ascii_case("agent")
        || e_runtime::agent::is_provider_login_command(name)
        || matches!(name, "fork" | "clone" | "mcp")
    {
        return false;
    }
    builtin_command(name).is_none_or(|command| command.action == CommandAction::Forward)
}

pub(crate) fn macro_state(
    entry: &crate::prompt_macros::PromptMacro,
    config: &Config,
    providers: &[ModelProvider],
) -> Result<crate::interaction::PromptState, String> {
    let mut state = crate::interaction::PromptState {
        model: None,
        effort: entry.effort.clone(),
    };
    if let Some(reference) = &entry.model {
        let (provider, model) = resolve_model_reference(providers, reference)
            .ok_or_else(|| format!("Macro model is unavailable or ambiguous: {reference}"))?;
        state.model = Some(ModelSelection {
            provider: provider.id.clone(),
            model: model.id.clone(),
            reasoning_effort: None,
        });
        if state.effort.is_none() {
            state.effort = crate::catalog::configured_model_effort(
                &config.model_default_efforts,
                &provider.id,
                model,
            );
        }
    }
    Ok(state)
}

pub(crate) use e_runtime::prompt_queue::record_route;

pub(crate) fn command_mutates_backend(line: &str, application: bool) -> bool {
    let Some((name, args)) = parse_line(line) else {
        return true;
    };
    if name.eq_ignore_ascii_case("agent")
        || (name == "model" && args.trim().is_empty())
        || (application && name == "resume")
    {
        return false;
    }
    !builtin_command(name).is_some_and(|command| {
        matches!(
            command.action,
            CommandAction::Help
                | CommandAction::Reading
                | CommandAction::History
                | CommandAction::Copy
                | CommandAction::Btw
                | CommandAction::Econfig
                | CommandAction::Settings
                | CommandAction::Permissions
                | CommandAction::Theme
                | CommandAction::CustomPrompt
                | CommandAction::PromptMacro
                | CommandAction::Side
                | CommandAction::Tasks
                | CommandAction::Delegate
        )
    })
}

fn is_colon_skill_invocation(name: &str) -> bool {
    name.split_once(':')
        .is_some_and(|(prefix, skill)| prefix.eq_ignore_ascii_case("skill") && !skill.is_empty())
}

fn reject_arguments(context: &LocalCommandContext<'_>, command: &str, raw_input: &str) -> bool {
    if raw_input.trim().is_empty() {
        return false;
    }
    push_error(
        context.state,
        tr_args(
            context.language,
            "command.usage",
            &[("command", command.to_owned())],
        ),
    );
    true
}

/// Append a client-side usage error through the public transcript surface.
fn push_error(state: &Arc<Mutex<RuntimeState>>, text: impl Into<String>) {
    state.lock().unwrap().push_error_message(text);
}

fn has_new_conversation(state: &Arc<Mutex<RuntimeState>>) -> bool {
    state.lock().unwrap().is_new_conversation()
}

fn set_new_conversation_notice(state: &Arc<Mutex<RuntimeState>>, text: impl Into<String>) {
    state.lock().unwrap().set_new_conversation_notice(text);
}

fn forward(line: String, outcome: &mut CommandOutcome, interruptible: bool) {
    outcome.outbound.push(AgentRequest::Command {
        line,
        images: Vec::new(),
    });
    outcome.starts_interruptible_command = interruptible;
}

pub(crate) fn backend_command(app: &mut RuntimeState, prompt: &crate::PromptInput) -> AgentRequest {
    if prompt.skill_invocation().is_some() {
        app.admit_submission(prompt, true);
    } else {
        app.begin_command_execution();
    }
    AgentRequest::Command {
        line: prompt.plain_text().unwrap_or_default().into(),
        images: Vec::new(),
    }
}

fn submit_skill(line: String, context: &LocalCommandContext<'_>, outcome: &mut CommandOutcome) {
    let prompt = crate::PromptInput::text(line.clone());
    let mut state = context.state.lock().unwrap();
    if state.is_new_conversation() {
        if let Some(request) = state.materialize_new_conversation(prompt) {
            outcome.outbound.push(request);
        } else {
            state.set_new_conversation_notice(tr(context.language, "command.new.in_progress"));
        }
    } else {
        outcome.outbound.push(backend_command(&mut state, &prompt));
    }
}

fn resolve_effort_reference(
    providers: &[ModelProvider],
    current: Option<&ModelSelection>,
    reference: &str,
) -> Option<(String, String, String)> {
    let current = current?;
    let effort = providers
        .iter()
        .find(|provider| provider.id == current.provider)?
        .models
        .iter()
        .find(|model| model.id == current.model)?
        .reasoning
        .as_ref()?
        .efforts
        .iter()
        .find(|effort| effort.id.eq_ignore_ascii_case(reference.trim()))?;
    Some((
        current.provider.clone(),
        current.model.clone(),
        effort.id.clone(),
    ))
}

fn application_effort(
    app: &mut RuntimeState,
    reference: &str,
    language: Language,
    input_page: &mut Option<InputPageSession>,
) {
    if reference.is_empty() {
        *input_page = app.open_effort_picker();
        return;
    }
    if reference.split_whitespace().count() != 1 {
        app.push_error_message(tr(language, "command.effort.usage"));
        return;
    }
    let (backend, route, reasoning) = match app.effort_route() {
        Ok(value) => value,
        Err(key) => {
            app.push_error_message(tr(language, key));
            return;
        }
    };
    if let Some(level) = reasoning
        .efforts
        .iter()
        .find(|level| level.id.eq_ignore_ascii_case(reference))
    {
        let route = ModelSelection {
            reasoning_effort: Some(level.id.clone()),
            ..route.clone()
        };
        app.request_effort_route(backend, route);
    } else {
        app.push_error_message(tr_args(
            language,
            "command.effort.not_found",
            &[("reference", reference.to_owned())],
        ));
    }
}

fn new_command_line(raw_input: &str, default_mode: &str) -> Option<String> {
    let mode = raw_input.trim();
    if mode.is_empty() {
        let default_mode = match default_mode.trim() {
            "" => "standard",
            configured => configured,
        };
        return Some(format!("/new {default_mode}"));
    }
    (mode.split_whitespace().count() == 1).then(|| format!("/new {mode}"))
}

pub(crate) fn open_shared_mcp(app: &mut RuntimeState, input: &str) -> Option<AgentRequest> {
    use crate::mcp::{McpOperation, McpState};
    use e_runtime::BackendId::{Codex, Pi};
    let backend = match (app.frontend, app.session.session_id.is_some()) {
        (crate::FrontendKind::Pi, true) if app.mcp_available => Pi,
        (crate::FrontendKind::Pi, true) => {
            app.push_error_message("This Pi binding does not expose its native MCP manager");
            return None;
        }
        (crate::FrontendKind::Codex, true) => Codex,
        _ => {
            app.push_error_message("MCP management requires an attached Pi or Codex session");
            return None;
        }
    };
    let prefix = app.next_mcp_page_id.checked_add(1)?;
    let (menu, request) = match (
        backend,
        input.split_whitespace().collect::<Vec<_>>().as_slice(),
    ) {
        (_, []) => McpState::open(prefix),
        (Codex, ["reload"]) => McpState::open_reload(prefix),
        (Pi, [operation @ ("login" | "logout" | "reconnect"), server]) => {
            let operation = match *operation {
                "login" => McpOperation::Login,
                "logout" => McpOperation::Logout,
                _ => McpOperation::Reconnect,
            };
            McpState::open_action(prefix, (*server).to_owned(), operation)
        }
        _ => {
            app.push_error_message(if backend == Codex {
                "Usage: /mcp [reload]; edit servers and credentials in native Codex"
            } else {
                "Usage: /mcp [login|logout|reconnect <server>]"
            });
            return None;
        }
    };
    app.next_mcp_page_id = prefix;
    app.mcp = Some(menu.for_backend(backend));
    app.reading = None;
    app.history_page = None;
    Some(request)
}

pub fn handle_local_command(line: String, context: LocalCommandContext<'_>) -> CommandOutcome {
    let mut outcome = CommandOutcome::default();
    let Some((name, raw_input)) = parse_line(&line) else {
        return outcome;
    };
    if name == "mcp" {
        let mut app = context.state.lock().unwrap();
        if app.application_conversation {
            let request = open_shared_mcp(&mut app, raw_input);
            outcome.restore_input = request.is_none();
            outcome.outbound.extend(request);
            return outcome;
        }
    }
    if e_runtime::agent::is_provider_login_command(name) {
        push_error(
            context.state,
            tr(context.language, "command.credentials.native_cli"),
        );
        outcome.restore_input = true;
        return outcome;
    }
    {
        let mut app = context.state.lock().unwrap();
        if name == "customprompt" {
            if app.application_conversation {
                outcome.custom_prompt = crate::custom_prompt::CustomPrompt::parse(raw_input);
            }
            if outcome.custom_prompt.is_none() {
                app.push_error_message(tr(context.language, "help.custom_prompt"));
                outcome.restore_input = true;
            }
            return outcome;
        }
        if name == "rename" {
            if app.application_conversation && app.session.new_conversation.is_none() {
                forward(line, &mut outcome, false);
            } else {
                app.push_error_message("Rename requires an attached e conversation");
                outcome.restore_input = true;
            }
            return outcome;
        }
        if app.application_conversation && name == "resume" {
            if raw_input.trim().is_empty() {
                *context.input_page = Some(InputPageSession::application_resume());
            } else {
                app.push_error_message(tr(context.language, "command.resume.application_usage"));
                outcome.restore_input = true;
            }
            return outcome;
        }
        if app.application_conversation && name == "new" {
            if raw_input.trim().is_empty() && !context.question_open && !context.approval_open {
                app.open_new_conversation = true;
            } else {
                app.push_error_message("Use bare /new to open a detached e conversation when idle");
                outcome.restore_input = true;
            }
            return outcome;
        }
        if name.eq_ignore_ascii_case("agent") {
            app.push_error_message(tr(context.language, "command.agent.retired"));
            return outcome;
        }
        if app.application_conversation && name == "model" && raw_input.trim().is_empty() {
            *context.input_page = Some(app.open_model_picker());
            return outcome;
        }
        if app.application_conversation && name == "effort" {
            application_effort(
                &mut app,
                raw_input.trim(),
                context.language,
                context.input_page,
            );
            return outcome;
        }
        if app.pending_backend.is_some() {
            if name == "reload" {
                outcome.reload_config = true;
                return outcome;
            }
            if !matches!(
                name,
                "help"
                    | "read"
                    | "history"
                    | "tasks"
                    | "delegate"
                    | "worktree"
                    | "settings"
                    | "permissions"
                    | "theme"
                    | "econfig"
                    | "copy"
                    | "side"
                    | "quit"
                    | "exit"
                    | "q"
            ) {
                app.push_error_message("Send an ordinary message before using native controls");
                outcome.restore_input = true;
                return outcome;
            }
        }
    }
    let (is_application, active_frontend) = {
        let app = context.state.lock().unwrap();
        (app.application_conversation, app.frontend)
    };
    if is_application
        && active_frontend == crate::FrontendKind::Pi
        && !matches!(name, "fork" | "clone" | "mcp")
        && (is_colon_skill_invocation(name)
            || builtin_command(name).is_none_or(|command| {
                matches!(
                    command.action,
                    CommandAction::Skill | CommandAction::Forward
                )
            }))
    {
        let mut app = context.state.lock().unwrap();
        if app.session.session_id.is_some() {
            let mut record = crate::interaction::PendingPrompt::new(
                crate::PromptInput::text(line),
                crate::interaction::PromptDelivery::Asap,
            );
            record.restore_route = false;
            app.first_record = Some(record);
        } else {
            app.push_error_message("Native commands and skills require an attached Pi binding");
        }
        outcome.restore_input = true;
        return outcome;
    }
    if is_application
        && (builtin_command(name).is_none_or(|command| {
            matches!(
                command.action,
                CommandAction::Skill | CommandAction::Forward | CommandAction::Btw
            )
        }) || (name == "compact"
            && !matches!(
                active_frontend,
                crate::FrontendKind::Pi | crate::FrontendKind::Codex
            )))
    {
        push_error(
            context.state,
            format!("/{name} is not yet supported by the session service"),
        );
        outcome.restore_input = true;
        return outcome;
    }
    if is_colon_skill_invocation(name) || (name == "skill" && !raw_input.trim().is_empty()) {
        submit_skill(line, &context, &mut outcome);
        return outcome;
    }
    let (frontend, application, mcp_available) = {
        let app = context.state.lock().unwrap();
        (
            app.frontend,
            app.application_conversation,
            app.mcp_available,
        )
    };
    let is_pi = frontend == crate::FrontendKind::Pi;
    if name == "mcp" && mcp_available {
        let parts = raw_input.split_whitespace().collect::<Vec<_>>();
        let action = match parts.as_slice() {
            [] => None,
            ["login", server] => Some(((*server).to_owned(), crate::mcp::McpOperation::Login)),
            ["logout", server] => Some(((*server).to_owned(), crate::mcp::McpOperation::Logout)),
            ["reconnect", server] => {
                Some(((*server).to_owned(), crate::mcp::McpOperation::Reconnect))
            }
            _ => {
                push_error(
                    context.state,
                    "Usage: /mcp [login|logout|reconnect <server>]",
                );
                return outcome;
            }
        };
        let request = {
            let mut app = context.state.lock().unwrap();
            app.next_mcp_page_id += 1;
            let (menu, request) = if let Some((server, operation)) = action {
                crate::mcp::McpState::open_action(app.next_mcp_page_id, server, operation)
            } else {
                crate::mcp::McpState::open(app.next_mcp_page_id)
            };
            app.mcp = Some(menu);
            app.reading = None;
            app.history_page = None;
            request
        };
        outcome.outbound.push(request);
        return outcome;
    }
    let Some(command) = builtin_command(name) else {
        // A client-only draft is not attached to an agent of its own. Never
        // let an integrated command mutate the retained old session.
        if has_new_conversation(context.state) {
            set_new_conversation_notice(
                context.state,
                tr(context.language, "command.new.must_send"),
            );
        } else {
            let interruptible = !is_colon_skill_invocation(name);
            forward(line, &mut outcome, interruptible);
        }
        return outcome;
    };

    if !frontend.has_legacy_controls()
        && (matches!(
            command.action,
            CommandAction::New | CommandAction::Resume | CommandAction::Effort
        ) || (command.action == CommandAction::Compact
            && !(application && frontend == crate::FrontendKind::Codex))
            || (!application
                && command.action == CommandAction::Model
                && !raw_input.trim().is_empty()))
    {
        push_error(
            context.state,
            "This control is unavailable on the active backend",
        );
        outcome.restore_input = true;
        return outcome;
    }

    match command.action {
        CommandAction::PromptMacro => {
            let definition = (|| {
                let mut entry = crate::prompt_macros::parse_definition(&line)?;
                if let Some(reference) = &entry.model {
                    let (provider, model) =
                        resolve_model_reference(context.model_providers, reference).ok_or_else(
                            || format!("Macro model is unavailable or ambiguous: {reference}"),
                        )?;
                    entry.model = Some(format!("{}/{}", provider.id, model.id));
                    if let Some(effort) = &entry.effort {
                        entry.effort = Some(
                            model
                                .reasoning
                                .as_ref()
                                .and_then(|reasoning| {
                                    reasoning
                                        .efforts
                                        .iter()
                                        .find(|value| value.id.eq_ignore_ascii_case(effort))
                                })
                                .ok_or_else(|| format!("Unsupported macro effort: {effort}"))?
                                .id
                                .clone(),
                        );
                    }
                }
                Ok::<_, String>(entry)
            })();
            match definition {
                Ok(entry) => {
                    context.config.prompt_macros.set(entry);
                    outcome.config_changed = true;
                }
                Err(error) => {
                    push_error(context.state, error);
                    outcome.restore_input = true;
                }
            }
        }
        CommandAction::Settings | CommandAction::Permissions => {
            if reject_arguments(&context, name, raw_input) {
                return outcome;
            }
            let app = context.state.lock().unwrap();
            let mut page = app.open_settings(context.new_modes, context.themes);
            if let (CommandAction::Permissions, crate::input_page::InputPage::Settings(settings)) =
                (command.action, &mut page.page)
            {
                settings.edit_session_permission(context.config);
                page.rebuild_focus();
            }
            *context.input_page = Some(page);
        }
        CommandAction::Theme => {
            if reject_arguments(&context, name, raw_input) {
                return outcome;
            }
            *context.input_page = Some(InputPageSession::theme(
                context.themes,
                &context.config.theme,
            ));
        }
        CommandAction::Model => {
            let reference = raw_input.trim();
            if reference.is_empty() {
                // The model picker is session-independent: providers and models
                // come from the host catalog, and a pending selection is applied
                // to the next materialized session (including a deferred `/new`).
                *context.input_page = Some(if frontend.has_legacy_controls() {
                    InputPageSession::model().for_model_backend(frontend.backend())
                } else {
                    InputPageSession::model_catalog()
                });
                outcome.outbound.push(AgentRequest::ModelGet);
            } else {
                if !context.config.agents.contains(frontend.backend()) {
                    push_error(
                        context.state,
                        tr(context.language, "command.model.disabled"),
                    );
                    return outcome;
                }
                let parts: Vec<_> = reference.split_whitespace().collect();
                let default_effort = match parts.as_slice() {
                    [_] => None,
                    [_, "set-default-effort", effort] => Some(*effort),
                    _ => {
                        push_error(context.state, tr(context.language, "command.model.usage"));
                        return outcome;
                    }
                };
                let Some((provider, model)) =
                    resolve_model_reference(context.model_providers, parts[0])
                else {
                    push_error(
                        context.state,
                        tr_args(
                            context.language,
                            "command.model.not_found",
                            &[("reference", parts[0].to_owned())],
                        ),
                    );
                    return outcome;
                };
                if let Some(reference) = default_effort {
                    let effort = model.reasoning.as_ref().and_then(|reasoning| {
                        reasoning
                            .efforts
                            .iter()
                            .find(|effort| effort.id.eq_ignore_ascii_case(reference))
                    });
                    if let Some(effort) = effort {
                        context.config.model_default_efforts.set(
                            &provider.id,
                            &model.id,
                            &effort.id,
                        );
                        outcome.config_changed = true;
                    } else {
                        push_error(
                            context.state,
                            tr_args(
                                context.language,
                                "command.model.effort_not_found",
                                &[
                                    ("reference", reference.to_owned()),
                                    ("model", parts[0].to_owned()),
                                ],
                            ),
                        );
                    }
                } else {
                    if application {
                        let mut app = context.state.lock().unwrap();
                        if app.catalogs.current_model.as_ref().is_some_and(|current| {
                            current.provider == provider.id && current.model == model.id
                        }) {
                            return outcome;
                        }
                        let backend = frontend.backend();
                        let effort = context
                            .config
                            .model_selection_effort(backend, &provider.id, model)
                            .or_else(|| {
                                let discovered =
                                    app.discovered_model(backend, &provider.id, &model.id)?;
                                let default =
                                    discovered.reasoning.as_ref()?.default_effort.as_ref()?;
                                model
                                    .reasoning
                                    .as_ref()?
                                    .efforts
                                    .iter()
                                    .any(|level| &level.id == default)
                                    .then(|| default.clone())
                            });
                        app.request_model_route(ModelRouteIntent {
                            backend,
                            target: ModelRouteTarget::Exact(ModelSelection {
                                provider: provider.id.clone(),
                                model: model.id.clone(),
                                reasoning_effort: effort,
                            }),
                        });
                    } else {
                        outcome.outbound.push(AgentRequest::ModelSet {
                            provider: provider.id.clone(),
                            model: model.id.clone(),
                            reasoning_effort: crate::catalog::configured_model_effort(
                                &context.config.model_default_efforts,
                                &provider.id,
                                model,
                            ),
                        });
                    }
                }
            }
        }
        CommandAction::Compact => {
            let args = raw_input.trim();
            if frontend == crate::FrontendKind::Codex && !args.is_empty() {
                push_error(
                    context.state,
                    tr(context.language, "command.compact.codex_usage"),
                );
                outcome.restore_input = true;
                return outcome;
            }
            let mut parts = args.split_whitespace();
            match parts.next() {
                Some("set-model") => {
                    let reference = parts.next();
                    if parts.next().is_some() {
                        push_error(context.state, tr(context.language, "command.compact.usage"));
                    } else if let Some(reference) = reference {
                        if let Some((provider, model)) =
                            resolve_model_reference(context.model_providers, reference)
                        {
                            forward(
                                format!("/compact set-model {}/{}", provider.id, model.id),
                                &mut outcome,
                                false,
                            );
                        } else {
                            push_error(
                                context.state,
                                tr_args(
                                    context.language,
                                    "command.model.not_found",
                                    &[("reference", reference.to_owned())],
                                ),
                            );
                        }
                    } else {
                        *context.input_page = Some(
                            InputPageSession::compaction_model()
                                .for_model_backend(frontend.backend()),
                        );
                        outcome.outbound.push(AgentRequest::ModelGet);
                    }
                }
                Some("unset-model") => {
                    if parts.next().is_some() {
                        push_error(context.state, tr(context.language, "command.compact.usage"));
                    } else {
                        forward("/compact unset-model".into(), &mut outcome, false);
                    }
                }
                _ => {
                    if has_new_conversation(context.state) {
                        set_new_conversation_notice(
                            context.state,
                            tr(context.language, "command.new.must_send"),
                        );
                    } else {
                        forward(line, &mut outcome, true);
                    }
                }
            }
        }
        CommandAction::Effort => {
            let reference = raw_input.trim();
            if reference.is_empty() {
                // The effort picker reads the exact current route's adapter-declared
                // efforts from the same model catalog; the selected effort is applied
                // to the materialized session (including a deferred `/new`).
                *context.input_page = Some(InputPageSession::effort());
                outcome.outbound.push(AgentRequest::ModelGet);
            } else if reference.split_whitespace().count() != 1 {
                push_error(context.state, tr(context.language, "command.effort.usage"));
            } else if let Some((provider, model, reasoning_effort)) =
                resolve_effort_reference(context.model_providers, context.current_model, reference)
            {
                outcome.outbound.push(AgentRequest::ModelSet {
                    provider,
                    model,
                    reasoning_effort: Some(reasoning_effort),
                });
            } else {
                push_error(
                    context.state,
                    tr_args(
                        context.language,
                        "command.effort.not_found",
                        &[("reference", reference.to_owned())],
                    ),
                );
            }
        }
        CommandAction::Reload => {
            if reject_arguments(&context, name, raw_input) {
                return outcome;
            }
            outcome.reload_config = true;
            forward("/reload".into(), &mut outcome, false);
        }
        CommandAction::Econfig => {
            if !reject_arguments(&context, name, raw_input) {
                context
                    .state
                    .lock()
                    .unwrap()
                    .push_system_message(context.config.config_path_display.clone());
            }
        }
        CommandAction::Copy => {
            if reject_arguments(&context, name, raw_input) {
                return outcome;
            }
            outcome.copy_markdown = context
                .state
                .lock()
                .unwrap()
                .latest_completed_assistant_markdown()
                .map(str::to_owned);
            if outcome.copy_markdown.is_none() {
                push_error(
                    context.state,
                    tr(context.language, "command.copy.unavailable"),
                );
            }
        }
        CommandAction::Help => {
            if !reject_arguments(&context, name, raw_input) {
                outcome.open_help = true;
            }
        }
        CommandAction::Reading => {
            if !reject_arguments(&context, name, raw_input) {
                outcome.activate_reading = true;
            }
        }
        CommandAction::History => {
            if context.question_open || context.approval_open {
                push_error(
                    context.state,
                    tr(context.language, "command.history.blocked"),
                );
            } else if let Some(action) = resolve_fixed_subcommand(command, raw_input) {
                outcome.history = Some(action);
            } else {
                push_error(context.state, tr(context.language, "command.history.usage"));
            }
        }
        CommandAction::Btw => {
            let mut app = context.state.lock().unwrap();
            if !is_pi {
                app.push_error_message(tr(context.language, "command.btw.unavailable"));
            } else if app.is_new_conversation() {
                app.set_new_conversation_notice(tr(context.language, "command.new.must_send"));
            } else if raw_input.trim().is_empty() {
                app.push_error_message(tr(context.language, "command.btw.usage"));
            } else if let Some(session_id) = app.session.session_id.clone() {
                outcome.outbound.push(AgentRequest::Btw {
                    session_id,
                    question: raw_input.trim_start().to_owned(),
                });
                return outcome;
            } else {
                app.push_error_message(tr(context.language, "command.btw.unavailable"));
            }
            outcome.restore_input = true;
        }
        CommandAction::Side => {
            let available = context.state.lock().unwrap().side_sessions_available;
            if !available {
                outcome.restore_input = true;
                push_error(
                    context.state,
                    "Side sessions are not available in this runtime",
                );
            } else {
                match super::sessions::SideSessionCommand::parse(raw_input) {
                    Ok(command) => context
                        .state
                        .lock()
                        .unwrap()
                        .side_commands
                        .push_back(command),
                    Err(message) => push_error(context.state, message),
                }
            }
        }
        CommandAction::Worktree => {
            let mut app = context.state.lock().unwrap();
            if app.application_conversation {
                app.worktree_command = Some(raw_input.trim().into());
            } else {
                app.push_error_message(tr(context.language, "command.worktree.unavailable"));
                outcome.restore_input = true;
            }
        }
        CommandAction::Tasks => {
            use super::state::AppTaskAction;
            let mut app = context.state.lock().unwrap();
            if !app.application_conversation {
                app.push_error_message(tr(context.language, "command.tasks.unavailable"));
            } else {
                match raw_input.split_whitespace().collect::<Vec<_>>().as_slice() {
                    [] => app.app_task_action = Some(AppTaskAction::List),
                    ["resume"] => app.app_task_action = Some(AppTaskAction::Resume),
                    ["show", id] => app.app_task_action = Some(AppTaskAction::Show((*id).into())),
                    ["dismiss", id] => {
                        app.app_task_action = Some(AppTaskAction::Dismiss((*id).into()))
                    }
                    ["cancel", id] => {
                        app.app_task_action = Some(AppTaskAction::Cancel((*id).into()))
                    }
                    _ => {
                        app.push_error_message(tr(context.language, "command.tasks.usage"));
                        outcome.restore_input = true;
                    }
                }
            }
        }
        CommandAction::Delegate => {
            use super::state::AppTaskAction;
            let mut app = context.state.lock().unwrap();
            let pair = raw_input.trim().split_once(char::is_whitespace);
            match (app.application_conversation, pair) {
                (false, _) => {
                    app.push_error_message(tr(context.language, "command.delegate.unavailable"));
                    outcome.restore_input = true;
                }
                (true, Some((agent, prompt))) if !prompt.trim().is_empty() => {
                    app.app_task_action = Some(AppTaskAction::Delegate {
                        agent: agent.into(),
                        prompt: prompt.trim().into(),
                    });
                }
                _ => {
                    app.push_error_message(tr(context.language, "command.delegate.usage"));
                    outcome.restore_input = true;
                }
            }
        }
        CommandAction::Quit => {
            if !reject_arguments(&context, name, raw_input) {
                outcome.quit = true;
                return outcome;
            }
        }
        CommandAction::Rename | CommandAction::CustomPrompt => {
            unreachable!("handled locally before backend dispatch")
        }
        CommandAction::Resume => {
            let session_id = raw_input.trim();
            if session_id.is_empty() {
                *context.input_page = Some(InputPageSession::resume());
                outcome.outbound.push(AgentRequest::ListSessions);
            } else if session_id.split_whitespace().count() == 1 {
                outcome.outbound.push(AgentRequest::Attach {
                    session_id: session_id.to_owned(),
                });
            } else {
                push_error(context.state, tr(context.language, "command.resume.usage"));
            }
        }
        CommandAction::New => {
            let blocked = context.question_open || context.approval_open;
            let materializing = context
                .state
                .lock()
                .unwrap()
                .session
                .new_conversation
                .as_ref()
                .is_some_and(|draft| draft.pending_input.is_some());
            if blocked {
                push_error(context.state, tr(context.language, "command.new.blocked"));
            } else if materializing {
                set_new_conversation_notice(
                    context.state,
                    tr(context.language, "command.new.in_progress"),
                );
            } else if let Some(line) = new_command_line(raw_input, &context.config.default_mode) {
                let mode = line.trim_start_matches("/new ").to_owned();
                context.state.lock().unwrap().begin_new_conversation(mode);
                outcome.new_conversation = true;
            } else {
                push_error(context.state, tr(context.language, "command.new.usage"));
            }
        }
        // Bridge-optimized commands and known DSH commands still use the
        // command plane; their declaration remains local so richer argument
        // completion can be added without duplicating metadata elsewhere.
        CommandAction::Skill | CommandAction::Forward => {
            if has_new_conversation(context.state) {
                set_new_conversation_notice(
                    context.state,
                    tr(context.language, "command.new.must_send"),
                );
            } else {
                // `/skill` is injected as a model follow-up and is covered by
                // agent status. Other forwarded commands run directly through
                // DSH's abortable command executor.
                forward(line, &mut outcome, command.action == CommandAction::Forward);
            }
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::DisplayItem;

    #[test]
    fn skill_can_be_the_first_submission_with_immediate_feedback() {
        for drafting in [false, true] {
            for line in ["/skill:review", "/skill review"] {
                let state = Arc::new(Mutex::new(RuntimeState::default()));
                if drafting {
                    state.lock().unwrap().begin_new_conversation("standard");
                }
                let mut input_page = None;
                let mut config = Config::default();
                let mut paste = config.paste_placeholder_chars;
                let mut history = config.history_limit;
                let mut theme = config.theme();
                let outcome = handle_local_command(
                    line.into(),
                    LocalCommandContext {
                        language: config.language,
                        input_page: &mut input_page,
                        integrated_commands: &[],
                        config: &mut config,
                        themes: &mut Vec::new(),
                        new_modes: &[],
                        model_providers: &[],
                        current_model: None,
                        input_paste_placeholder_chars: &mut paste,
                        input_history_limit: &mut history,
                        theme: &mut theme,
                        question_open: false,
                        approval_open: false,
                        state: &state,
                    },
                );
                assert!(!outcome.starts_interruptible_command);
                let app = state.lock().unwrap();
                if drafting {
                    assert!(
                        matches!(outcome.outbound.as_slice(), [AgentRequest::NewInput { prompt, .. }] if prompt == &line)
                    );
                    assert_eq!(
                        app.session
                            .new_conversation
                            .as_ref()
                            .unwrap()
                            .pending_card
                            .as_ref()
                            .unwrap()
                            .content,
                        "review"
                    );
                } else {
                    assert!(matches!(
                        outcome.outbound.as_slice(),
                        [AgentRequest::Command { .. }]
                    ));
                    assert!(
                        matches!(&app.transcript.nodes()[0].item, DisplayItem::Card(card) if card.content == "review")
                    );
                    assert!(app.session.working);
                }
            }
        }
    }

    #[test]
    fn help_requests_the_shared_modal_without_mutating_the_transcript() {
        let state = Arc::new(Mutex::new(RuntimeState::default()));
        let mut input_page = None;
        let mut config = Config::default();
        let mut themes = Vec::new();
        let mut paste_placeholder_chars = config.paste_placeholder_chars;
        let mut history_limit = config.history_limit;
        let mut theme = config.theme();

        let outcome = handle_local_command(
            "/help".into(),
            LocalCommandContext {
                language: config.language,
                input_page: &mut input_page,
                integrated_commands: &[CommandDescriptor {
                    name: "feedback".into(),
                    description: "record feedback".into(),
                    input_hint: Some("<text>".into()),
                }],
                config: &mut config,
                themes: &mut themes,
                new_modes: &[],
                model_providers: &[],
                current_model: None,
                input_paste_placeholder_chars: &mut paste_placeholder_chars,
                input_history_limit: &mut history_limit,
                theme: &mut theme,
                question_open: false,
                approval_open: false,
                state: &state,
            },
        );

        assert!(outcome.open_help);
        assert!(outcome.outbound.is_empty());
        assert!(state.lock().unwrap().transcript.nodes().is_empty());
    }

    #[test]
    fn econfig_prints_adapter_path_without_an_agent_request() {
        for (line, valid) in [("/econfig", true), ("/econfig extra", false)] {
            let state = Arc::new(Mutex::new(RuntimeState::default()));
            let mut input_page = None;
            let mut config = Config {
                config_path_display: "C:\\用户\\e\\config.toml".into(),
                ..Config::default()
            };
            let expected = config.config_path_display.clone();
            let mut themes = Vec::new();
            let mut paste_placeholder_chars = config.paste_placeholder_chars;
            let mut history_limit = config.history_limit;
            let mut theme = config.theme();
            let outcome = handle_local_command(
                line.into(),
                LocalCommandContext {
                    language: config.language,
                    input_page: &mut input_page,
                    integrated_commands: &[],
                    config: &mut config,
                    themes: &mut themes,
                    new_modes: &[],
                    model_providers: &[],
                    current_model: None,
                    input_paste_placeholder_chars: &mut paste_placeholder_chars,
                    input_history_limit: &mut history_limit,
                    theme: &mut theme,
                    question_open: false,
                    approval_open: false,
                    state: &state,
                },
            );
            assert!(outcome.outbound.is_empty());
            assert!(input_page.is_none());
            let state = state.lock().unwrap();
            let DisplayItem::Block(block) = &state.transcript.nodes().last().unwrap().item else {
                panic!("econfig must append a transcript block");
            };
            assert_eq!(block.content == expected, valid);
            assert!(!block.streaming);
        }
    }

    #[test]
    fn copy_without_source_or_with_arguments_reports_a_local_error() {
        for (line, expected) in [
            (
                "/copy",
                "No completed assistant Markdown response is available to copy",
            ),
            ("/copy extra", "Usage: /copy"),
        ] {
            let state = Arc::new(Mutex::new(RuntimeState::default()));
            let mut input_page = None;
            let mut config = Config::default();
            let mut paste = config.paste_placeholder_chars;
            let mut history = config.history_limit;
            let mut theme = config.theme();
            let outcome = handle_local_command(
                line.into(),
                LocalCommandContext {
                    language: config.language,
                    input_page: &mut input_page,
                    integrated_commands: &[],
                    config: &mut config,
                    themes: &mut Vec::new(),
                    new_modes: &[],
                    model_providers: &[],
                    current_model: None,
                    input_paste_placeholder_chars: &mut paste,
                    input_history_limit: &mut history,
                    theme: &mut theme,
                    question_open: false,
                    approval_open: false,
                    state: &state,
                },
            );
            assert!(outcome.copy_markdown.is_none());
            assert!(outcome.outbound.is_empty());
            let app = state.lock().unwrap();
            assert!(matches!(
                &app.transcript.nodes().last().unwrap().item,
                DisplayItem::Block(block) if block.copy_source == expected
            ));
        }
    }

    #[test]
    fn history_default_and_fixed_actions_dispatch_locally_and_reject_extras() {
        for (line, expected) in [
            ("/history", Some(FixedSubcommandAction::HistoryShow)),
            ("/history show", Some(FixedSubcommandAction::HistoryShow)),
            ("/history path", Some(FixedSubcommandAction::HistoryPath)),
            ("/history copy", Some(FixedSubcommandAction::HistoryCopy)),
            (
                "/history copy-10",
                Some(FixedSubcommandAction::HistoryCopy10),
            ),
            ("/history missing", None),
            ("/history copy extra", None),
        ] {
            let state = Arc::new(Mutex::new(RuntimeState::default()));
            let mut input_page = None;
            let mut config = Config::default();
            let mut themes = Vec::new();
            let mut paste = config.paste_placeholder_chars;
            let mut input_history = config.history_limit;
            let mut theme = config.theme();
            let outcome = handle_local_command(
                line.into(),
                LocalCommandContext {
                    language: config.language,
                    input_page: &mut input_page,
                    integrated_commands: &[],
                    config: &mut config,
                    themes: &mut themes,
                    new_modes: &[],
                    model_providers: &[],
                    current_model: None,
                    input_paste_placeholder_chars: &mut paste,
                    input_history_limit: &mut input_history,
                    theme: &mut theme,
                    question_open: false,
                    approval_open: false,
                    state: &state,
                },
            );
            assert_eq!(outcome.history, expected, "{line}");
            assert!(outcome.outbound.is_empty(), "{line}");
            if expected.is_none() {
                assert!(
                    !state.lock().unwrap().transcript.nodes().is_empty(),
                    "{line}"
                );
            }
        }
    }

    fn model_provider(id: &str, model_ids: &[&str]) -> ModelProvider {
        ModelProvider {
            id: id.into(),
            name: id.into(),
            models: model_ids
                .iter()
                .map(|model| crate::agent::ModelDescriptor {
                    id: (*model).into(),
                    name: (*model).into(),
                    description: None,
                    context_window: None,
                    reasoning: None,
                })
                .collect(),
        }
    }

    #[test]
    fn model_argument_selects_canonical_or_unique_bare_reference() {
        let providers = vec![
            model_provider("anthropic", &["claude-sonnet", "shared"]),
            model_provider("openrouter", &["shared"]),
        ];
        assert_eq!(
            resolve_model_reference(&providers, "anthropic/claude-sonnet")
                .map(|(p, m)| (p.id.as_str(), m.id.as_str())),
            Some(("anthropic", "claude-sonnet"))
        );
        assert_eq!(
            resolve_model_reference(&providers, "claude-sonnet")
                .map(|(p, m)| (p.id.as_str(), m.id.as_str())),
            Some(("anthropic", "claude-sonnet"))
        );
        assert_eq!(resolve_model_reference(&providers, "shared"), None);

        let state = Arc::new(Mutex::new(RuntimeState::default()));
        let mut input_page = None;
        let mut config = Config::default();
        let mut themes = Vec::new();
        let mut paste_placeholder_chars = config.paste_placeholder_chars;
        let mut history_limit = config.history_limit;
        let mut theme = config.theme();
        let mut select = |config: &mut Config| {
            handle_local_command(
                "/model anthropic/claude-sonnet".into(),
                LocalCommandContext {
                    language: config.language,
                    input_page: &mut input_page,
                    integrated_commands: &[],
                    config,
                    themes: &mut themes,
                    new_modes: &[],
                    model_providers: &providers,
                    current_model: None,
                    input_paste_placeholder_chars: &mut paste_placeholder_chars,
                    input_history_limit: &mut history_limit,
                    theme: &mut theme,
                    question_open: false,
                    approval_open: false,
                    state: &state,
                },
            )
        };
        let backend = state.lock().unwrap().frontend.backend();
        config.agents.set(backend, false);
        assert!(select(&mut config).outbound.is_empty());
        config.agents.set(backend, true);
        let outcome = select(&mut config);
        assert!(input_page.is_none());
        assert!(matches!(
            outcome.outbound.as_slice(),
            [AgentRequest::ModelSet {
                provider,
                model,
                reasoning_effort: None,
            }] if provider == "anthropic" && model == "claude-sonnet"
        ));
    }

    #[test]
    fn model_default_effort_command_validates_route_and_never_calls_backend() {
        let mut providers = vec![
            model_provider("p", &["m", "shared", "plain"]),
            model_provider("q", &["shared"]),
        ];
        providers[0].models[0].reasoning = Some(crate::agent::ModelReasoning {
            efforts: vec![crate::agent::ReasoningEffort {
                id: "high".into(),
                name: "High".into(),
                description: None,
            }],
            default_effort: None,
        });
        for (line, valid) in [
            ("/model p/m set-default-effort high", true),
            ("/model M set-default-effort HIGH", true),
            ("/model shared set-default-effort high", false),
            ("/model p/plain set-default-effort high", false),
            ("/model missing set-default-effort high", false),
            ("/model p/m set-default-effort low", false),
            ("/model p/m set-default-effort", false),
            ("/model p/m set-default-effort high extra", false),
            ("/model p/m unknown high", false),
        ] {
            let state = Arc::new(Mutex::new(RuntimeState::default()));
            let mut config = Config::default();
            config.model_default_efforts.set("q", "shared", "low");
            let mut page = None;
            let mut paste = config.paste_placeholder_chars;
            let mut history = config.history_limit;
            let mut theme = config.theme();
            let outcome = handle_local_command(
                line.into(),
                LocalCommandContext {
                    language: config.language,
                    input_page: &mut page,
                    integrated_commands: &[],
                    config: &mut config,
                    themes: &mut Vec::new(),
                    new_modes: &[],
                    model_providers: &providers,
                    current_model: None,
                    input_paste_placeholder_chars: &mut paste,
                    input_history_limit: &mut history,
                    theme: &mut theme,
                    question_open: false,
                    approval_open: false,
                    state: &state,
                },
            );
            assert!(outcome.outbound.is_empty(), "{line}");
            assert!(!outcome.starts_interruptible_command);
            assert_eq!(outcome.config_changed, valid, "{line}");
            assert_eq!(
                config.model_default_efforts.get("p", "m"),
                valid.then_some("high")
            );
            assert_eq!(config.model_default_efforts.get("q", "shared"), Some("low"));
            assert_eq!(
                state.lock().unwrap().transcript.nodes().is_empty(),
                valid,
                "{line}"
            );
        }
    }

    #[test]
    fn compaction_model_commands_reuse_catalog_without_selecting_chat_model() {
        let providers = vec![
            model_provider("p", &["small", "shared"]),
            model_provider("q", &["shared"]),
        ];
        for line in [
            "/compact set-model small",
            "/compact set-model",
            "/compact unset-model",
            "/compact set-model shared",
            "/compact unset-model extra",
            "/reload",
        ] {
            let state = Arc::new(Mutex::new(RuntimeState::default()));
            let mut input_page = None;
            let mut config = Config::default();
            let mut paste = config.paste_placeholder_chars;
            let mut history = config.history_limit;
            let mut theme = config.theme();
            let outcome = handle_local_command(
                line.into(),
                LocalCommandContext {
                    language: config.language,
                    input_page: &mut input_page,
                    integrated_commands: &[],
                    config: &mut config,
                    themes: &mut Vec::new(),
                    new_modes: &[],
                    model_providers: &providers,
                    current_model: None,
                    input_paste_placeholder_chars: &mut paste,
                    input_history_limit: &mut history,
                    theme: &mut theme,
                    question_open: false,
                    approval_open: false,
                    state: &state,
                },
            );
            assert!(!outcome.starts_interruptible_command);
            match line {
                "/reload" => {
                    assert!(outcome.reload_config);
                    assert!(
                        matches!(&outcome.outbound[..], [AgentRequest::Command { line, .. }] if line == "/reload")
                    );
                }
                "/compact set-model small" => assert!(
                    matches!(&outcome.outbound[..], [AgentRequest::Command { line, .. }] if line == "/compact set-model p/small")
                ),
                "/compact unset-model" => assert!(
                    matches!(&outcome.outbound[..], [AgentRequest::Command { line, .. }] if line == "/compact unset-model")
                ),
                "/compact set-model" => {
                    assert_eq!(outcome.outbound, vec![AgentRequest::ModelGet]);
                    let page = input_page.unwrap();
                    assert!(
                        matches!(page.page, crate::input_page::InputPage::Model(model) if model.for_compaction)
                    );
                }
                _ => assert!(outcome.outbound.is_empty()),
            }
        }
    }

    #[test]
    fn compaction_model_configuration_works_while_a_new_conversation_is_drafted() {
        let providers = vec![model_provider("p", &["small"])];
        let state = Arc::new(Mutex::new(RuntimeState::default()));
        state.lock().unwrap().begin_new_conversation("standard");
        let mut config = Config::default();
        let language = config.language;
        let mut paste = config.paste_placeholder_chars;
        let mut history = config.history_limit;
        let mut theme = config.theme();
        let mut input_page = None;
        let mut run = |line: &str, input_page: &mut Option<InputPageSession>| {
            handle_local_command(
                line.into(),
                LocalCommandContext {
                    language,
                    input_page,
                    integrated_commands: &[],
                    config: &mut config,
                    themes: &mut Vec::new(),
                    new_modes: &[],
                    model_providers: &providers,
                    current_model: None,
                    input_paste_placeholder_chars: &mut paste,
                    input_history_limit: &mut history,
                    theme: &mut theme,
                    question_open: false,
                    approval_open: false,
                    state: &state,
                },
            )
        };
        let notice = |state: &Arc<Mutex<RuntimeState>>| {
            state
                .lock()
                .unwrap()
                .session
                .new_conversation
                .as_ref()
                .and_then(|draft| draft.notice.clone())
        };

        let outcome = run("/compact set-model small", &mut input_page);
        assert!(matches!(
            &outcome.outbound[..],
            [AgentRequest::Command { line, .. }] if line == "/compact set-model p/small"
        ));
        assert_eq!(notice(&state), None);

        // A bare `/compact` still needs the materialized session.
        let outcome = run("/compact", &mut input_page);
        assert!(outcome.outbound.is_empty());
        assert_eq!(
            notice(&state).as_deref(),
            Some(tr(language, "command.new.must_send").as_str())
        );
    }

    #[test]
    fn effort_argument_selects_current_models_declared_effort() {
        let current = ModelSelection {
            provider: "openai".into(),
            model: "gpt".into(),
            reasoning_effort: Some("low".into()),
        };
        let providers = vec![ModelProvider {
            id: "openai".into(),
            name: "OpenAI".into(),
            models: vec![crate::agent::ModelDescriptor {
                id: "gpt".into(),
                name: "GPT".into(),
                description: None,
                context_window: None,
                reasoning: Some(crate::agent::ModelReasoning {
                    efforts: vec![crate::agent::ReasoningEffort {
                        id: "high".into(),
                        name: "High".into(),
                        description: None,
                    }],
                    default_effort: None,
                }),
            }],
        }];
        assert_eq!(
            resolve_effort_reference(&providers, Some(&current), "HIGH"),
            Some(("openai".into(), "gpt".into(), "high".into()))
        );

        let state = Arc::new(Mutex::new(RuntimeState::default()));
        let mut input_page = None;
        let mut config = Config::default();
        let mut themes = Vec::new();
        let mut paste_placeholder_chars = config.paste_placeholder_chars;
        let mut history_limit = config.history_limit;
        let mut theme = config.theme();
        let outcome = handle_local_command(
            "/effort high".into(),
            LocalCommandContext {
                language: config.language,
                input_page: &mut input_page,
                integrated_commands: &[],
                config: &mut config,
                themes: &mut themes,
                new_modes: &[],
                model_providers: &providers,
                current_model: Some(&current),
                input_paste_placeholder_chars: &mut paste_placeholder_chars,
                input_history_limit: &mut history_limit,
                theme: &mut theme,
                question_open: false,
                approval_open: false,
                state: &state,
            },
        );
        assert!(input_page.is_none());
        assert!(matches!(
            outcome.outbound.as_slice(),
            [AgentRequest::ModelSet {
                provider,
                model,
                reasoning_effort: Some(effort),
            }] if provider == "openai" && model == "gpt" && effort == "high"
        ));
    }

    #[test]
    fn retired_login_and_logout_do_not_open_a_page_or_forward() {
        for line in ["/login", "/login OpenAI", "/LOGOUT"] {
            let state = Arc::new(Mutex::new(RuntimeState::default()));
            state.lock().unwrap().frontend = crate::FrontendKind::Pi;
            let mut input_page = None;
            let mut config = Config::default();
            let mut themes = Vec::new();
            let mut paste = config.paste_placeholder_chars;
            let mut history = config.history_limit;
            let mut theme = config.theme();
            let outcome = handle_local_command(
                line.into(),
                LocalCommandContext {
                    language: config.language,
                    input_page: &mut input_page,
                    integrated_commands: &[],
                    config: &mut config,
                    themes: &mut themes,
                    new_modes: &[],
                    model_providers: &[],
                    current_model: None,
                    input_paste_placeholder_chars: &mut paste,
                    input_history_limit: &mut history,
                    theme: &mut theme,
                    question_open: false,
                    approval_open: false,
                    state: &state,
                },
            );
            assert!(outcome.outbound.is_empty());
            assert!(outcome.restore_input);
            assert!(input_page.is_none());
        }
    }
}
