//! Effect completion, config reload, and deferred queue controller behavior.

use super::{
    agent_action, paste_text, AgentRequest, ClipboardPaste, Config, EffectResult, InputState,
    Instant, Mutex, RuntimeState, TerminalUiState, Theme, ThemeFile, UiAction,
};
use crate::i18n::{tr, tr_args};

/// Apply the derived state shared by settings changes and config reloads.
pub(super) fn sync_live_config(
    config: &Config,
    state: &Mutex<RuntimeState>,
    input: &mut InputState,
    theme: &mut Theme,
) {
    *theme = config.theme();
    input.language = config.language;
    input.key_mapping = config.key_mapping.clone();
    input.paste_placeholder_chars = config.paste_placeholder_chars;
    input.history_limit = config.history_limit;
    let catalogs = {
        let mut state = state.lock().unwrap();
        state.config = config.clone();
        state.render.markdown_layout.invalidate_all();
        state.render.transcript_cache.invalidate();
        state.preview.invalidate_layout();
        state.catalogs.clone()
    };
    input.catalog_changed_with_macros(&catalogs, &config.prompt_macros);
}

pub(super) fn apply_reloaded_config(
    config: Config,
    themes: Vec<ThemeFile>,
    state: &Mutex<RuntimeState>,
    ui: &mut TerminalUiState<'_>,
) {
    let mut config = config;
    if let Some(error) = config.key_mapping_error.take() {
        config.key_mapping = ui.config.key_mapping.clone();
        state.lock().unwrap().push_error_message(error);
    }
    *ui.config = config;
    *ui.themes = themes;
    sync_live_config(ui.config, state, ui.input, ui.theme);
    let mut state = state.lock().unwrap();
    let language = state.config.language;
    state.push_system_message(tr(language, "controller.reload"));
}

pub(super) fn apply_effect_result(
    result: EffectResult,
    state: &Mutex<RuntimeState>,
    now: Instant,
) -> bool {
    match result {
        EffectResult::TempPasteSaved(result) => {
            let mut app = state.lock().unwrap();
            match result {
                Ok(path) => app.interaction.input.paste_temp_path(&path),
                Err(error) => {
                    let language = app.config.language;
                    app.push_error_message(tr_args(
                        language,
                        "composer.temp_paste_failed",
                        &[("error", error)],
                    ));
                }
            }
            true
        }
        EffectResult::PastePreviewed {
            chip,
            request,
            result,
        } => {
            let mut app = state.lock().unwrap();
            app.interaction.input.has_paste_chip(chip)
                && app.preview.complete_uncached(
                    request.request_id,
                    request.key,
                    request.revision,
                    result.map(|text| {
                        crate::PreviewContent::PlainText(crate::input::paste_preview_text(&text))
                    }),
                )
        }
        EffectResult::PasteChecked { submission, result } => {
            let mut app = state.lock().unwrap();
            if !app.interaction.input.owns_paste_submission(&submission) {
                return false;
            }
            let language = app.config.language;
            let message = match result {
                Ok(()) => tr_args(
                    language,
                    "composer.file_native_block",
                    &[("backend", app.frontend.label().to_string())],
                ),
                Err(error) => tr_args(language, "composer.file_read_error", &[("error", error)]),
            };
            app.push_error_message(message);
            true
        }
        EffectResult::ShellFinished { id, result } => {
            state.lock().unwrap().finish_shell(id, result)
        }
        EffectResult::LinksValidated {
            request,
            validations,
        } => {
            let mut app = state.lock().unwrap();
            if app.session.new_conversation.is_some()
                || app.session.session_cwd.as_deref().unwrap_or("") != request.cwd
            {
                return false;
            }
            if !app.link_copy.complete(&request, &validations) {
                return false;
            }
            if let Some(id) = app.link_copy.owner.clone() {
                app.render.markdown_layout.invalidate(&id);
            }
            app.render.transcript_cache.invalidate();
            true
        }
        EffectResult::PathsCompleted {
            request,
            candidates,
        } => {
            let mut app = state.lock().unwrap();
            if app.session.session_cwd.as_deref() != Some(request.cwd.as_str())
                || app.reading.is_some()
                || app.interaction.input_page.is_some()
                || app.interaction.approval.is_some()
                || app.interaction.help_visible
            {
                return false;
            }
            app.interaction.input.complete_paths(request, candidates)
        }
        EffectResult::ConfigPersisted(Ok(())) | EffectResult::ConfigReloaded { .. } => false,
        EffectResult::ClipboardRead(Ok(content)) => {
            let mut app = state.lock().unwrap();
            if app.reading.is_some()
                || app.history_page.is_some()
                || (app.interaction.approval.is_some() && !app.is_new_conversation())
                || app.interaction.help_visible
            {
                return false;
            }
            if let Some(menu) = &mut app.mcp {
                return match content {
                    ClipboardPaste::Text(text) | ClipboardPaste::ImagePath(text) => {
                        menu.paste(&crate::input::normalize_paste_text(&text))
                    }
                    ClipboardPaste::Image(_) => false,
                };
            }
            let threshold = app.config.paste_file_bytes;
            let interaction = &mut app.interaction;
            match content {
                ClipboardPaste::Text(text) => paste_text(
                    &mut interaction.input,
                    &mut interaction.input_page,
                    text,
                    threshold,
                ),
                ClipboardPaste::ImagePath(path) => {
                    let path = crate::input::normalize_paste_text(&path);
                    if let Some(page) = &mut interaction.input_page {
                        page.paste(&path)
                    } else {
                        interaction.input.paste(&path);
                        true
                    }
                }
                ClipboardPaste::Image(image) => {
                    if interaction.input_page.is_some() {
                        false
                    } else {
                        interaction.input.paste_image(image);
                        true
                    }
                }
            }
        }
        EffectResult::ClipboardRead(Err(error)) => {
            let mut app = state.lock().unwrap();
            let language = app.config.language;
            app.push_error_message(tr_args(
                language,
                "controller.clipboard_read_failed",
                &[("error", error)],
            ));
            true
        }
        EffectResult::ClipboardWritten {
            lines,
            preview,
            truncated,
        } => {
            let mut app = state.lock().unwrap();
            let language = app.config.language;
            app.interaction
                .notice
                .show_clipboard(language, lines, &preview, truncated, now);
            true
        }
        EffectResult::ConfigPersisted(Err(error)) => {
            let mut app = state.lock().unwrap();
            if !app.config.prompt_macros.entries().is_empty() {
                app.push_error_message(
                    "Live prompt macro definitions may be unsaved; reload discards unsaved changes",
                );
            }
            let language = app.config.language;
            app.push_error_message(tr_args(
                language,
                "controller.config_save_failed",
                &[("error", error)],
            ));
            true
        }
        EffectResult::ConfigReloadFailed(error) => {
            let mut app = state.lock().unwrap();
            let language = app.config.language;
            app.push_error_message(tr_args(
                language,
                "controller.config_reload_failed",
                &[("error", error)],
            ));
            true
        }
        EffectResult::ClipboardFailed(error) => {
            let mut app = state.lock().unwrap();
            let language = app.config.language;
            app.push_error_message(tr_args(
                language,
                "controller.clipboard_write_failed",
                &[("error", error)],
            ));
            if app.reading.is_some() {
                let placeholder = InputState::new(&app.config);
                let mut input = std::mem::replace(&mut app.interaction.input, placeholder);
                app.exit_reading(&mut input);
                app.interaction.input = input;
            }
            true
        }
        EffectResult::HistoryQueried { request, result } => {
            let mut app = state.lock().unwrap();
            if app.session.session_id.as_deref() != Some(request.identity.session_id.as_str())
                || app.session.session_cwd.as_deref() != Some(request.identity.cwd.as_str())
            {
                return false;
            }
            match (request.kind, result) {
                (crate::execution_history::HistoryQueryKind::Longest50, Ok(result)) => app
                    .history_page
                    .as_mut()
                    .is_some_and(|page| page.complete(request.request_id, result)),
                (crate::execution_history::HistoryQueryKind::Longest50, Err(error)) => app
                    .history_page
                    .as_mut()
                    .is_some_and(|page| page.fail(request.request_id, error)),
                (crate::execution_history::HistoryQueryKind::Path, Ok(result)) => {
                    let unchanged = request.input_guard.as_ref().is_some_and(|guard| {
                        app.interaction.input.buf == guard.text
                            && app.interaction.input.cursor == guard.cursor
                    });
                    if unchanged
                        && app.history_page.is_none()
                        && app.reading.is_none()
                        && app.interaction.input_page.is_none()
                        && app.interaction.approval.is_none()
                        && !app.interaction.help_visible
                    {
                        app.interaction.input.paste(&result.path);
                        true
                    } else {
                        false
                    }
                }
                (_, Err(error)) => {
                    let language = app.config.language;
                    app.push_error_message(tr_args(
                        language,
                        "command.history.query_failed",
                        &[("error", error)],
                    ));
                    true
                }
                (_, Ok(_)) => false,
            }
        }
        EffectResult::PreviewResolved {
            request_id,
            key,
            revision,
            result,
        } => {
            let mut app = state.lock().unwrap();
            if crate::runtime::state::parse_tool_snapshot_preview_key(&key).is_some() {
                app.preview
                    .complete_uncached(request_id, key, revision, result)
            } else {
                app.preview.complete(request_id, key, revision, result)
            }
        }
    }
}

pub(super) fn dispatch_next_queued(state: &Mutex<RuntimeState>) -> Vec<UiAction> {
    let mut state = state.lock().unwrap();
    if state.session.interrupt_pending {
        return Vec::new();
    }
    if let Some(effects) = super::record::dispatch(&mut state) {
        return effects;
    }
    if super::model::blocked(&state) {
        return Vec::new();
    }
    let was_idle = state.is_agent_idle();
    let drafting = state.is_new_conversation();
    let asap_only = !drafting && !state.is_fully_idle();
    let next = state
        .interaction
        .queue
        .peek_next(asap_only)
        .filter(|pending| !drafting || pending.new_mode.is_some());
    if super::model::should_restore(&state, next) {
        if drafting && next.is_none_or(|pending| pending.new_mode.is_none()) {
            state.restore_new_conversation_input();
        }
        return super::model::restore(&mut state)
            .map(agent_action)
            .into_iter()
            .collect();
    }
    let Some(next) = next else { return Vec::new() };
    if next.new_mode.is_some() && next.model.is_none() && state.session.temporary_model.is_some() {
        return Vec::new();
    }
    if next.new_mode.is_none() && !was_idle && state.session.status != crate::SessionStatus::Running
    {
        return Vec::new();
    }
    let target = next.model.clone();
    if let Some(target) = &target {
        match super::model::select(&mut state, target) {
            Ok(Some(request)) => return vec![agent_action(request)],
            Ok(None) => {}
            Err(key) => {
                let language = state.config.language;
                state.push_error_message(tr(language, key));
                if let Some(pending) = state.interaction.queue.fail_model(target) {
                    if pending.new_mode.is_some() {
                        state.restore_new_conversation_input();
                    }
                    if state.interaction.input.buf.is_empty() {
                        state
                            .interaction
                            .input
                            .restore_prompt(pending.recovery_input());
                    } else {
                        state.interaction.queue.retain_failed(pending);
                    }
                }
                return Vec::new();
            }
        }
    }
    let Some(mut pending) = state.interaction.queue.take_next(asap_only) else {
        return Vec::new();
    };
    if pending.model.is_some() {
        pending.prompt = super::model::stripped_prompt(&pending.prompt);
        if let Some(model) = state.session.temporary_model.as_mut() {
            model.phase = crate::app::TemporaryModelPhase::Active;
        }
    }
    let steering = pending.delivery == crate::interaction::PromptDelivery::Asap
        && (!was_idle || state.interaction.queue.has_backend());
    let original = pending.macro_input.clone();
    let admissions = state.pending_submissions.len();
    let request = if let Some(mode) = pending.new_mode {
        if let Some(model) = state.session.temporary_model.as_mut() {
            model.materializing = true;
        }
        AgentRequest::NewInput {
            mode,
            prompt: pending.prompt,
        }
    } else if pending.command {
        crate::runtime::command::backend_command(&mut state, &pending.prompt)
    } else if steering {
        state.interaction.queue.begin_submission(pending.clone());
        AgentRequest::Steer {
            prompt: pending.prompt,
        }
    } else {
        state.admit_submission(&pending.prompt, was_idle);
        AgentRequest::Input {
            prompt: pending.prompt,
        }
    };
    if let Some(original) = original {
        if state.is_new_conversation() {
            state.session.macro_draft_input = Some(original);
        } else if !steering {
            if let Some(id) = state.pending_submissions.get(admissions).cloned() {
                state.session.macro_admissions.push((id, original));
            }
        }
    }
    vec![agent_action(request)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{display::DisplayItem, Language};

    fn last_block_text(state: &Mutex<RuntimeState>) -> String {
        let state = state.lock().unwrap();
        let Some(DisplayItem::Block(block)) =
            state.transcript.nodes().last().map(|node| &node.item)
        else {
            panic!("expected an error block");
        };
        block.content.clone()
    }

    #[test]
    fn path_results_require_current_workspace_and_composer_context() {
        let state = Mutex::new(RuntimeState::default());
        let request = {
            let mut app = state.lock().unwrap();
            app.session.session_cwd = Some("root".into());
            app.interaction.input.restore_text("@".into());
            app.interaction.input.next_path_request("root").unwrap()
        };
        let result = EffectResult::PathsCompleted {
            request,
            candidates: vec![crate::path_completion::PathCandidate {
                path: "foo/".into(),
                label: "foo/".into(),
            }],
        };
        state.lock().unwrap().session.session_cwd = Some("other".into());
        assert!(!apply_effect_result(result.clone(), &state, Instant::now()));
        state.lock().unwrap().session.session_cwd = Some("root".into());
        state.lock().unwrap().interaction.help_visible = true;
        assert!(!apply_effect_result(result.clone(), &state, Instant::now()));
        state.lock().unwrap().interaction.help_visible = false;
        assert!(apply_effect_result(result, &state, Instant::now()));
        assert_eq!(
            state
                .lock()
                .unwrap()
                .interaction
                .input
                .suggest
                .as_ref()
                .unwrap()
                .matches,
            ["@foo/"]
        );
    }

    #[test]
    fn history_path_insertion_is_guarded_and_session_scoped() {
        let state = Mutex::new(RuntimeState::default());
        let request = {
            let mut app = state.lock().unwrap();
            app.session.session_id = Some("session".into());
            app.session.session_cwd = Some("项目 root".into());
            app.interaction.input.restore_text("prefix ".into());
            crate::execution_history::HistoryQueryRequest {
                request_id: 1,
                identity: crate::execution_history::TraceIdentity {
                    frontend: "e-pi".into(),
                    session_id: "session".into(),
                    cwd: "项目 root".into(),
                },
                kind: crate::execution_history::HistoryQueryKind::Path,
                input_guard: Some(crate::execution_history::HistoryInputGuard {
                    text: app.interaction.input.buf.clone(),
                    cursor: app.interaction.input.cursor,
                }),
                after_offset: 0,
                watermark: None,
            }
        };
        let result = crate::execution_history::HistoryQueryResult {
            path: "C:/项目 root/.e/e-pi/execution-history/x.jsonl".into(),
            records: Vec::new(),
            ranked_calls: Vec::new(),
            warnings: Vec::new(),
            watermark: 0,
            next_offset: 0,
            has_more: false,
        };
        assert!(apply_effect_result(
            EffectResult::HistoryQueried {
                request: request.clone(),
                result: Ok(result.clone()),
            },
            &state,
            Instant::now(),
        ));
        assert!(state
            .lock()
            .unwrap()
            .interaction
            .input
            .buf
            .ends_with("x.jsonl"));

        state
            .lock()
            .unwrap()
            .interaction
            .input
            .restore_text("edited".into());
        assert!(!apply_effect_result(
            EffectResult::HistoryQueried {
                request,
                result: Ok(result),
            },
            &state,
            Instant::now(),
        ));
        assert_eq!(state.lock().unwrap().interaction.input.buf, "edited");
    }

    #[test]
    fn config_failures_use_operation_specific_messages() {
        let save_state = Mutex::new(RuntimeState::default());
        assert!(apply_effect_result(
            EffectResult::ConfigPersisted(Err("write failed".into())),
            &save_state,
            Instant::now(),
        ));
        assert_eq!(
            last_block_text(&save_state),
            "Settings save failed: write failed"
        );

        let reload_state = Mutex::new(RuntimeState::default());
        reload_state.lock().unwrap().config.language = Language::SimplifiedChinese;
        assert!(apply_effect_result(
            EffectResult::ConfigReloadFailed("read failed".into()),
            &reload_state,
            Instant::now(),
        ));
        assert_eq!(last_block_text(&reload_state), "配置重载失败：read failed");
    }
}
