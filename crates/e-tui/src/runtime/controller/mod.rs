//! Testable runtime inputs, effects, and bridge-message controller.
//!
//! The Tokio loop in `main.rs` owns waiting and concrete I/O. This module
//! mutates typed client state and returns effects that the runner executes only
//! after state guards have been released.

use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

use crossterm::event::{Event, KeyEvent};
#[cfg(test)]
use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::layout::Rect;

use crate::{
    command_catalog::NewMode,
    input::{InputAction, InputState},
    input_page::{InputPageSession, PageEffect},
    interaction::{ApprovalCard, PendingPromptQueue},
    question::QuestionBatch,
    runtime::{
        command::{self as runtime_command, LocalCommandContext},
        input::TerminalRoute,
        state::RuntimeState,
    },
    ui::{scroll_lines, scroll_page, transcript_view_height, ScrollState, TerminalSize},
    AgentEvent, AgentRequest, ClipboardPaste, Config, MouseSelection, NoticeState, PaneResizeState,
    PointerEvent, PromptImage, PromptInput, SelectionFrame, Theme, ThemeFile,
};
pub use crate::{DrawPriority, EffectResult, UiAction};

mod agent;
mod effect;
mod input;
#[cfg(test)]
mod key_mapping_tests;
mod model;
#[cfg(test)]
mod model_tests;
mod record;
mod resume;
#[cfg(test)]
mod resume_tests;
#[cfg(test)]
mod selection_tests;
mod terminal;

pub enum RuntimeInput {
    Bridge(AgentEvent),
    Terminal(Event),
    EffectCompleted(EffectResult),
    AnimationDeadline,
    FrameDeadline,
}

/// UI-local page transitions consumed synchronously by the controller.
pub enum ControllerAction {
    OpenPage(InputPageSession),
    ClosePage,
}

fn paste_text(
    input: &mut InputState,
    input_page: &mut Option<InputPageSession>,
    text: String,
    threshold: usize,
) -> bool {
    if text.is_empty() {
        return false;
    }
    if let Some(page) = input_page {
        page.paste(&crate::input::normalize_paste_text(&text))
    } else {
        input.paste_composer(text, threshold);
        true
    }
}

fn agent_action(request: AgentRequest) -> UiAction {
    UiAction::Agent(request)
}

/// Mutable UI-local state affected by bridge frames. Keeping it separate from
/// RuntimeState makes session-switch behavior explicit without giving the bridge
/// handler ownership of terminal or transport infrastructure. The interaction
/// fields (approval/question/queue) are borrowed from the same InteractionModel
/// the terminal path uses, so bridge frames and key handling mutate the same
/// object — never a transient default.
pub struct RuntimeUiState<'a> {
    pub scroll: &'a mut ScrollState,
    pub input: &'a mut InputState,
    pub input_page: &'a mut Option<InputPageSession>,
    pub approval: &'a mut Option<ApprovalCard>,
    pub question: &'a mut Option<String>,
    pub queue: &'a mut PendingPromptQueue,
}

#[derive(Default)]
pub struct InputHandlerOutcome {
    pub restore_prompt: Option<PromptInput>,
    pub command: Option<PendingCommand>,
    pub activate_reading: bool,
    pub effects: Vec<UiAction>,
}

pub struct PendingCommand {
    pub line: String,
    pub images: Vec<PromptImage>,
    pub original: PromptInput,
}

pub struct InputPageUiState<'a> {
    pub input_page: &'a mut Option<InputPageSession>,
    pub input: &'a mut InputState,
    pub config: &'a mut Config,
    pub themes: &'a [ThemeFile],
    pub theme: &'a mut Theme,
    pub question: &'a mut Option<String>,
}

pub struct TerminalUiState<'a> {
    pub scroll: &'a mut ScrollState,
    pub input: &'a mut InputState,
    pub input_page: &'a mut Option<InputPageSession>,
    pub help_visible: &'a mut bool,
    pub help_scroll: &'a mut crate::interaction::HelpScrollState,
    pub notice: &'a mut NoticeState,
    pub mouse_selection: &'a mut MouseSelection,
    pub pane_resize: &'a mut PaneResizeState,
    pub approval: &'a mut Option<ApprovalCard>,
    pub question: &'a mut Option<String>,
    pub queue: &'a mut PendingPromptQueue,
    pub config: &'a mut Config,
    pub themes: &'a mut Vec<ThemeFile>,
    pub theme: &'a mut Theme,
}

pub struct RuntimeController;

fn normalized_session_status(status: &crate::agent::AgentStatus) -> crate::SessionStatus {
    match status {
        crate::agent::AgentStatus::Running | crate::agent::AgentStatus::Waiting => {
            crate::SessionStatus::Running
        }
        crate::agent::AgentStatus::Idle
        | crate::agent::AgentStatus::Error
        | crate::agent::AgentStatus::Custom(_) => crate::SessionStatus::Idle,
    }
}

impl RuntimeController {
    pub fn reconcile_tips(
        state: &Arc<Mutex<RuntimeState>>,
        size: TerminalSize,
        scheduler: &mut crate::runtime::scheduler::FrameScheduler,
        now: Instant,
    ) {
        let mut state = state.lock().unwrap();
        let budget = crate::ui::tips_budget(size, &state);
        let error_recovery_available = state.supports_error_recovery();
        if state.reconcile_tips(budget, now, error_recovery_available) {
            scheduler.request(crate::runtime::scheduler::DirtyReason::Content, now);
        }
    }

    pub fn reconcile_presentation(
        state: &Arc<Mutex<RuntimeState>>,
        committed: &crate::ui::Presentation,
        scheduler: &mut crate::runtime::scheduler::FrameScheduler,
        now: Instant,
    ) {
        scheduler.set_selection_held(Self::reconcile_selection(state, committed), now);
    }

    pub fn reconcile_selection(
        state: &Arc<Mutex<RuntimeState>>,
        committed: &crate::ui::Presentation,
    ) -> bool {
        let mut state = state.lock().unwrap();
        let context = crate::ui::selection_context(
            &state,
            state.interaction.input_page.as_ref(),
            state.interaction.approval.as_ref(),
            state.interaction.help_visible,
        );
        if context != committed.selection_frame().context() {
            state.interaction.mouse_selection.clear();
        }
        state.interaction.mouse_selection.is_dragging()
    }

    pub fn apply_terminal_route(
        route: TerminalRoute,
        size: TerminalSize,
        now: Instant,
        state: &Arc<Mutex<RuntimeState>>,
        selection_frame: &SelectionFrame,
        ui: &mut TerminalUiState<'_>,
    ) -> Vec<UiAction> {
        {
            let app = state.lock().unwrap();
            ui.input
                .sync_path_workspace(app.session.session_cwd.as_deref().unwrap_or(""));
        }
        let mut effects =
            terminal::apply_terminal_route(route, size, now, state, selection_frame, ui);
        let mut app = state.lock().unwrap();
        if app.preview.target.as_ref().is_some_and(|target| {
            target.id.starts_with("draft-paste:")
                && !ui.input.has_paste_preview(target.reference.key())
        }) {
            app.preview.select(None);
        }
        if let Some(text) = ui.input.temp_paste.take() {
            effects.push(UiAction::SaveTempPaste(text));
        } else if ui.input_page.is_none()
            && ui.approval.is_none()
            && !*ui.help_visible
            && app.reading.is_none()
            && app.history_page.is_none()
            && app.mcp.is_none()
        {
            if let Some(request) = ui
                .input
                .next_path_request(app.session.session_cwd.as_deref().unwrap_or(""))
            {
                effects.push(UiAction::CompletePaths(request));
            }
        }
        effects
    }

    /// Apply one normalized agent fact and return deferred external effects.
    pub fn apply_agent(
        event: AgentEvent,
        state: &Arc<Mutex<RuntimeState>>,
        ui: &mut RuntimeUiState<'_>,
    ) -> Vec<UiAction> {
        agent::apply_agent(event, state, ui)
    }

    pub fn apply_action(action: ControllerAction, input_page: &mut Option<InputPageSession>) {
        input::apply_action(action, input_page)
    }

    pub fn apply_input_action(
        action: InputAction,
        state: &Mutex<RuntimeState>,
        queue: &mut PendingPromptQueue,
    ) -> InputHandlerOutcome {
        input::apply_input_action(action, state, queue)
    }

    pub fn answer_approval(
        action: Option<crate::key_mapping::Action>,
        approval: &mut Option<ApprovalCard>,
    ) -> Vec<UiAction> {
        input::answer_approval(action, approval)
    }

    pub fn apply_input_page_key(
        key: &KeyEvent,
        state: &Mutex<RuntimeState>,
        ui: &mut InputPageUiState<'_>,
    ) -> Vec<UiAction> {
        input::apply_input_page_key(key, state, ui)
    }

    pub fn synchronize_config(
        config: &Config,
        state: &Mutex<RuntimeState>,
        input: &mut crate::input::InputState,
        theme: &mut Theme,
    ) {
        effect::sync_live_config(config, state, input, theme);
    }

    pub fn apply_reloaded_config(
        config: Config,
        themes: Vec<ThemeFile>,
        state: &Mutex<RuntimeState>,
        ui: &mut TerminalUiState<'_>,
    ) {
        effect::apply_reloaded_config(config, themes, state, ui)
    }

    pub fn apply_effect_result(
        result: EffectResult,
        state: &Mutex<RuntimeState>,
        now: Instant,
    ) -> bool {
        effect::apply_effect_result(result, state, now)
    }

    pub fn take_clipboard_paste_action(state: &Mutex<RuntimeState>) -> Option<UiAction> {
        state
            .lock()
            .unwrap()
            .interaction
            .input
            .temp_paste
            .take()
            .map(UiAction::SaveTempPaste)
    }

    pub fn dispatch_next_queued(state: &Mutex<RuntimeState>) -> Vec<UiAction> {
        effect::dispatch_next_queued(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::InteractionEvent,
        display::DisplayId,
        input::InputState,
        preview::{PreviewContent, PreviewLayoutKey, PreviewRef, PreviewState, PreviewTarget},
        render::RenderOptions,
        reveal::LineRevealTrack,
        Language,
    };
    use ratatui::text::Line;

    #[test]
    fn typing_at_requests_paths_from_the_session_workspace() {
        let state = Arc::new(Mutex::new(RuntimeState::default()));
        state.lock().unwrap().session.session_cwd = Some("project-root".into());
        let mut config = Config::default();
        let mut theme = config.theme();
        let mut themes = Vec::new();
        let mut interaction = crate::interaction::InteractionModel::default();
        let effects = RuntimeController::apply_terminal_route(
            TerminalRoute::Ordinary(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE)),
            TerminalSize {
                width: 80,
                height: 24,
            },
            Instant::now(),
            &state,
            &SelectionFrame::default(),
            &mut TerminalUiState {
                scroll: &mut interaction.scroll,
                input: &mut interaction.input,
                input_page: &mut interaction.input_page,
                help_visible: &mut interaction.help_visible,
                help_scroll: &mut interaction.help_scroll,
                notice: &mut interaction.notice,
                mouse_selection: &mut interaction.mouse_selection,
                pane_resize: &mut interaction.pane_resize,
                approval: &mut interaction.approval,
                question: &mut interaction.question,
                queue: &mut interaction.queue,
                config: &mut config,
                themes: &mut themes,
                theme: &mut theme,
            },
        );
        let [UiAction::CompletePaths(request)] = effects.as_slice() else {
            panic!("typing @ must request local path completion, not an agent command");
        };
        assert_eq!(request.cwd, "project-root");
        assert_eq!(request.buffer, "@");
        assert_eq!(request.query, "");
        assert!(state.try_lock().is_ok());
    }

    fn open_help_suggestion(input: &mut InputState, catalogs: &crate::CatalogModel) {
        input.handle_key_with_catalog(
            &KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
            true,
            catalogs,
        );
        let suggestion = input.suggest.as_mut().expect("slash opens suggestions");
        let selected = suggestion
            .matches
            .iter()
            .position(|line| line == "/help")
            .expect("help is a built-in command");
        suggestion.sel = selected;
    }

    fn seed_localized_presentation(
        state: &mut RuntimeState,
    ) -> (DisplayId, PreviewLayoutKey, usize) {
        let id = DisplayId::correlated("controller", "markdown");
        let theme = state.config.theme();
        let options = RenderOptions {
            language: state.config.language,
            content_width: Some(80),
            ..Default::default()
        };
        let source = "```rust\nx\n```";
        let render = &mut state.render;
        render.markdown_layout.materialize(
            &id,
            source,
            &theme,
            &mut render.next_unit,
            &options,
            &mut render.units,
        );
        render.transcript_cache.valid = true;

        let target = PreviewTarget {
            id: "preview-owner".into(),
            reference: PreviewRef::Inline {
                key: crate::PreviewKey("preview-owner".into()),
                revision: crate::PreviewRevision(1),
                content: PreviewContent::PlainText("semantic preview".into()),
            },
        };
        state.preview.select(Some(target));
        let mut reveal = LineRevealTrack::default();
        reveal.reconcile(
            &[Line::from("first"), Line::from("second")],
            Instant::now(),
            32,
        );
        let revealed = reveal.revealed();
        state.preview.reveal = Some(reveal);
        let layout_key = PreviewLayoutKey {
            owner: Some((
                crate::PreviewKey("preview-owner".into()),
                crate::PreviewRevision(1),
            )),
            content_signature: 0,
            width: 40,
            theme_signature: 7,
        };
        state
            .preview
            .store_layout(layout_key.clone(), vec![Line::from("cached")]);
        (id, layout_key, revealed)
    }

    fn terminal_ui<'a>(
        scroll: &'a mut ScrollState,
        input: &'a mut InputState,
        input_page: &'a mut Option<InputPageSession>,
        help_visible: &'a mut bool,
        help_scroll: &'a mut crate::interaction::HelpScrollState,
        notice: &'a mut NoticeState,
        mouse_selection: &'a mut MouseSelection,
        pane_resize: &'a mut PaneResizeState,
        approval: &'a mut Option<ApprovalCard>,
        question: &'a mut Option<String>,
        queue: &'a mut PendingPromptQueue,
        config: &'a mut Config,
        themes: &'a mut Vec<ThemeFile>,
        theme: &'a mut Theme,
    ) -> TerminalUiState<'a> {
        TerminalUiState {
            scroll,
            input,
            input_page,
            help_visible,
            help_scroll,
            notice,
            mouse_selection,
            pane_resize,
            approval,
            question,
            queue,
            config,
            themes,
            theme,
        }
    }

    fn runtime_ui<'a>(
        scroll: &'a mut ScrollState,
        input: &'a mut InputState,
        input_page: &'a mut Option<InputPageSession>,
        approval: &'a mut Option<ApprovalCard>,
        question: &'a mut Option<String>,
        queue: &'a mut PendingPromptQueue,
    ) -> RuntimeUiState<'a> {
        RuntimeUiState {
            scroll,
            input,
            input_page,
            approval,
            question,
            queue,
        }
    }

    #[test]
    fn settings_language_change_updates_live_state_and_invalidates_localized_caches() {
        let state = Arc::new(Mutex::new(RuntimeState::default()));
        let mut config = Config::default();
        let (markdown_id, layout_key, revealed) = {
            let mut app = state.lock().unwrap();
            seed_localized_presentation(&mut app)
        };
        let catalogs = state.lock().unwrap().catalogs.clone();
        let mut input = InputState::new(&config);
        open_help_suggestion(&mut input, &catalogs);

        let mut page = Some(InputPageSession::settings(crate::settings::SettingsState {
            category: 1,
            pos: [0, 0, 0, 0],
            ..Default::default()
        }));
        page.as_mut().unwrap().rebuild_focus();
        assert_eq!(
            page.as_ref()
                .unwrap()
                .focus
                .current
                .as_ref()
                .map(|id| id.0.as_str()),
            Some("settings:item:1:language")
        );
        let themes = Vec::new();
        let mut theme = config.theme();
        let mut question = None;

        let mut apply_key = |key| {
            RuntimeController::apply_input_page_key(
                &key,
                &state,
                &mut InputPageUiState {
                    input_page: &mut page,
                    input: &mut input,
                    config: &mut config,
                    themes: &themes,
                    theme: &mut theme,
                    question: &mut question,
                },
            )
        };
        assert!(apply_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).is_empty());
        assert!(apply_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE)).is_empty());
        let effects = apply_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        drop(apply_key);

        assert_eq!(config.language, Language::SimplifiedChinese);
        assert_eq!(
            state.lock().unwrap().config.language,
            Language::SimplifiedChinese
        );
        assert_eq!(input.language, Language::SimplifiedChinese);
        assert!(
            matches!(effects.as_slice(), [UiAction::PersistConfig(snapshot)] if snapshot.language == Language::SimplifiedChinese)
        );
        assert_eq!(
            page.as_ref()
                .unwrap()
                .focus
                .current
                .as_ref()
                .map(|id| id.0.as_str()),
            Some("settings:item:1:language")
        );

        let mut app = state.lock().unwrap();
        assert!(!app.render.transcript_cache.valid);
        assert!(app.render.markdown_layout.lines(&markdown_id).is_some());
        assert!(app.preview.cached_layout(&layout_key).is_none());
        assert_eq!(app.preview.target.as_ref().unwrap().id, "preview-owner");
        assert_eq!(
            app.preview.state,
            PreviewState::Ready(PreviewContent::PlainText("semantic preview".into()))
        );
        assert!(app
            .preview
            .cache
            .get(
                &crate::PreviewKey("preview-owner".into()),
                crate::PreviewRevision(1),
            )
            .is_none());
        assert_eq!(
            app.preview.reveal.as_ref().map(LineRevealTrack::revealed),
            Some(revealed)
        );
        let options = RenderOptions {
            language: app.config.language,
            content_width: Some(80),
            ..Default::default()
        };
        let theme = app.config.theme();
        let render = &mut app.render;
        let lines = render
            .markdown_layout
            .materialize(
                &markdown_id,
                "```rust\nx\n```",
                &theme,
                &mut render.next_unit,
                &options,
                &mut render.units,
            )
            .to_vec();
        let text = lines[0]
            .line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert!(
            text.contains("行"),
            "localized Markdown cache was rebuilt: {text:?}"
        );
        assert_eq!(input.suggest.as_ref().unwrap().query, "/");
        let suggestion = input.suggest.as_ref().unwrap();
        let selected = suggestion
            .matches
            .iter()
            .position(|line| line == "/help")
            .unwrap();
        assert_eq!(suggestion.sel, selected);
        assert_eq!(suggestion.descriptions[selected], "显示帮助");
    }

    #[test]
    fn reload_language_refreshes_suggestions_without_resetting_preview_semantics() {
        let state = Arc::new(Mutex::new(RuntimeState::default()));
        let mut old_config = Config::default();
        let (markdown_id, layout_key, revealed) = {
            let mut app = state.lock().unwrap();
            seed_localized_presentation(&mut app)
        };
        let catalogs = state.lock().unwrap().catalogs.clone();
        let mut input = InputState::new(&old_config);
        open_help_suggestion(&mut input, &catalogs);
        let selected_before = input.suggest.as_ref().unwrap().sel;

        let mut new_config = old_config.clone();
        new_config.language = Language::SimplifiedChinese;
        let mut page = None;
        let mut help_visible = false;
        let mut help_scroll = crate::interaction::HelpScrollState::default();
        let mut notice = NoticeState::default();
        let mut mouse_selection = MouseSelection::default();
        let mut pane_resize = PaneResizeState::default();
        let mut approval = None;
        let mut question = None;
        let mut queue = PendingPromptQueue::default();
        let mut themes = Vec::new();
        let mut theme = old_config.theme();
        RuntimeController::apply_reloaded_config(
            new_config,
            Vec::new(),
            &state,
            &mut terminal_ui(
                &mut ScrollState::default(),
                &mut input,
                &mut page,
                &mut help_visible,
                &mut help_scroll,
                &mut notice,
                &mut mouse_selection,
                &mut pane_resize,
                &mut approval,
                &mut question,
                &mut queue,
                &mut old_config,
                &mut themes,
                &mut theme,
            ),
        );

        assert_eq!(old_config.language, Language::SimplifiedChinese);
        assert_eq!(input.language, Language::SimplifiedChinese);
        let suggestion = input.suggest.as_ref().unwrap();
        assert_eq!(suggestion.query, "/");
        assert_eq!(suggestion.sel, selected_before);
        assert_eq!(suggestion.descriptions[suggestion.sel], "显示帮助");
        let app = state.lock().unwrap();
        assert!(!app.render.transcript_cache.valid);
        assert!(app.render.markdown_layout.lines(&markdown_id).is_some());
        assert!(app.preview.cached_layout(&layout_key).is_none());
        assert_eq!(app.preview.target.as_ref().unwrap().id, "preview-owner");
        assert_eq!(
            app.preview.reveal.as_ref().map(LineRevealTrack::revealed),
            Some(revealed)
        );
    }

    #[test]
    fn external_editor_text_only_targets_the_visible_composer() {
        let state = Arc::new(Mutex::new(RuntimeState::default()));
        let mut scroll = ScrollState::default();
        let mut input = InputState::new(&Config::default());
        let mut page = None;
        let mut approval = None;
        let mut question = None;
        let mut queue = PendingPromptQueue::default();
        let effects = RuntimeController::apply_agent(
            AgentEvent::Interaction(InteractionEvent::SetEditorText {
                text: "visible draft".into(),
            }),
            &state,
            &mut runtime_ui(
                &mut scroll,
                &mut input,
                &mut page,
                &mut approval,
                &mut question,
                &mut queue,
            ),
        );
        assert_eq!(input.buf, "visible draft");
        assert!(matches!(
            effects.as_slice(),
            [UiAction::RequestDraw(DrawPriority::Interactive)]
        ));

        page = Some(InputPageSession::settings(Default::default()));
        RuntimeController::apply_agent(
            AgentEvent::Interaction(InteractionEvent::SetEditorText {
                text: "hidden".into(),
            }),
            &state,
            &mut runtime_ui(
                &mut scroll,
                &mut input,
                &mut page,
                &mut approval,
                &mut question,
                &mut queue,
            ),
        );
        assert_eq!(input.buf, "visible draft");
    }

    #[test]
    fn clipboard_image_completion_targets_only_the_visible_composer() {
        let state = Mutex::new(RuntimeState::default());
        let image = PromptImage {
            media_type: "image/png".into(),
            data: vec![1, 2, 3],
            name: Some("clip.png".into()),
        };
        assert!(RuntimeController::apply_effect_result(
            EffectResult::ClipboardRead(Ok(ClipboardPaste::Image(image.clone()))),
            &state,
            Instant::now(),
        ));
        assert_eq!(
            state.lock().unwrap().interaction.input.display_text().text,
            "[Image clip.png]"
        );

        state.lock().unwrap().interaction.input_page =
            Some(InputPageSession::settings(Default::default()));
        assert!(!RuntimeController::apply_effect_result(
            EffectResult::ClipboardRead(Ok(ClipboardPaste::Image(image))),
            &state,
            Instant::now(),
        ));
        assert_eq!(
            state.lock().unwrap().interaction.input.display_text().text,
            "[Image clip.png]"
        );
    }

    #[test]
    fn queued_prompt_is_claimed_atomically_when_idle() {
        let state = Mutex::new(RuntimeState::default());
        state
            .lock()
            .unwrap()
            .interaction
            .queue
            .push("next".into(), crate::interaction::PromptDelivery::AfterTurn);
        let effects = RuntimeController::dispatch_next_queued(&state);
        let guard = state
            .try_lock()
            .expect("dispatch must release the state lock");
        assert!(guard.interaction.queue.is_empty());
        assert!(guard.session.working);
        assert!(matches!(
            effects.as_slice(),
            [UiAction::Agent(AgentRequest::Input { prompt })] if prompt.plain_text() == Some("next")
        ));
    }

    #[test]
    fn image_prompt_queues_and_dispatches_without_losing_bytes() {
        let state = Mutex::new(RuntimeState::default());
        state.lock().unwrap().session.status = crate::SessionStatus::Running;
        let image = PromptImage {
            media_type: "image/png".into(),
            data: vec![1, 2, 3],
            name: Some("clip.png".into()),
        };
        let prompt = PromptInput {
            parts: vec![crate::PromptPart::Image(image.clone())],
        };
        let mut queue = PendingPromptQueue::default();
        let outcome = RuntimeController::apply_input_action(
            InputAction::Send(prompt.clone()),
            &state,
            &mut queue,
        );
        assert!(outcome.effects.is_empty());
        assert_eq!(queue.entries()[0].prompt, prompt);
        assert_eq!(
            queue.entries()[0].delivery,
            crate::interaction::PromptDelivery::Asap
        );

        {
            let mut app = state.lock().unwrap();
            app.session.status = crate::SessionStatus::Idle;
            app.session.working = false;
            app.interaction.queue = queue;
        }
        let effects = RuntimeController::dispatch_next_queued(&state);
        assert!(matches!(
            effects.as_slice(),
            [UiAction::Agent(AgentRequest::Input { prompt: sent })] if sent == &prompt
        ));
    }

    #[test]
    fn asap_dispatches_during_a_turn_while_after_turn_waits_for_idle() {
        let state = Mutex::new(RuntimeState::default());
        {
            let mut app = state.lock().unwrap();
            app.session.status = crate::SessionStatus::Running;
            app.session.working = true;
        }
        let mut queue = PendingPromptQueue::default();

        let asap = RuntimeController::apply_input_action(
            InputAction::Send("asap".into()),
            &state,
            &mut queue,
        );
        let after = RuntimeController::apply_input_action(
            InputAction::SendAfterTurn("after".into()),
            &state,
            &mut queue,
        );
        assert!(asap.effects.is_empty() && after.effects.is_empty());
        state.lock().unwrap().interaction.queue = queue;

        let effects = RuntimeController::dispatch_next_queued(&state);
        assert!(matches!(
            effects.as_slice(),
            [UiAction::Agent(AgentRequest::Steer { prompt })] if prompt.plain_text() == Some("asap")
        ));
        assert!(RuntimeController::dispatch_next_queued(&state).is_empty());
        {
            let mut app = state.lock().unwrap();
            assert_eq!(app.interaction.queue.len(), 2);
            assert!(
                app.pending_submissions.is_empty(),
                "steering is not a transcript card before consumption"
            );
            app.interaction.queue.update_remote(vec!["asap".into()]);
            app.interaction.queue.complete_submission(false);
            assert!(
                app.interaction.queue.take_next(false).is_none(),
                "remote ASAP blocks after-turn dispatch"
            );
            app.interaction.queue.update_remote(Vec::new());
        }

        {
            let mut app = state.lock().unwrap();
            app.session.status = crate::SessionStatus::Idle;
            app.session.working = false;
        }
        let effects = RuntimeController::dispatch_next_queued(&state);
        assert!(matches!(
            effects.as_slice(),
            [UiAction::Agent(AgentRequest::Input { prompt })] if prompt.plain_text() == Some("after")
        ));
    }

    #[test]
    fn asap_dispatches_between_turns_before_status_settles() {
        let state = Mutex::new(RuntimeState::default());
        state.lock().unwrap().session.status = crate::SessionStatus::Running;
        let mut queue = PendingPromptQueue::default();

        let outcome = RuntimeController::apply_input_action(
            InputAction::Send("next turn".into()),
            &state,
            &mut queue,
        );
        assert!(outcome.effects.is_empty());
        state.lock().unwrap().interaction.queue = queue;

        let effects = RuntimeController::dispatch_next_queued(&state);
        assert!(matches!(
            effects.as_slice(),
            [UiAction::Agent(AgentRequest::Steer { prompt })]
                if prompt.plain_text() == Some("next turn")
        ));
    }

    #[test]
    fn idle_agent_accepts_enter_while_command_is_pending() {
        let state = Mutex::new(RuntimeState::default());
        state.lock().unwrap().begin_command_execution();
        let mut queue = PendingPromptQueue::default();
        let after = RuntimeController::apply_input_action(
            InputAction::SendAfterTurn("after".into()),
            &state,
            &mut queue,
        );
        assert!(after.effects.is_empty());
        let enter = RuntimeController::apply_input_action(
            InputAction::Send("confirmation".into()),
            &state,
            &mut queue,
        );
        assert!(enter.effects.is_empty());
        state.lock().unwrap().interaction.queue = queue;
        let effects = RuntimeController::dispatch_next_queued(&state);
        assert!(matches!(effects.as_slice(),
            [UiAction::Agent(AgentRequest::Input { prompt })]
                if prompt.plain_text() == Some("confirmation")));
        assert_eq!(state.lock().unwrap().interaction.queue.len(), 1);
    }

    #[test]
    fn idle_submission_joins_existing_queue_before_priority_dispatch() {
        use crate::interaction::PromptDelivery::{AfterTurn, Asap};

        for (older, newer, expected) in [
            (Asap, Asap, ["older", "newer"]),
            (AfterTurn, AfterTurn, ["older", "newer"]),
            (Asap, AfterTurn, ["older", "newer"]),
            (AfterTurn, Asap, ["newer", "older"]),
        ] {
            let state = Mutex::new(RuntimeState::default());
            let mut queue = PendingPromptQueue::default();
            queue.push("older".into(), older);
            let action = match newer {
                Asap => InputAction::Send("newer".into()),
                AfterTurn => InputAction::SendAfterTurn("newer".into()),
            };
            let outcome = RuntimeController::apply_input_action(action, &state, &mut queue);
            assert!(
                outcome.effects.is_empty(),
                "new input must not bypass the queue"
            );
            assert_eq!(queue.entries()[0].prompt, "older");
            assert_eq!(queue.entries()[1].prompt, "newer");
            state.lock().unwrap().interaction.queue = queue;

            for text in expected {
                let effects = RuntimeController::dispatch_next_queued(&state);
                assert!(matches!(effects.as_slice(),
                    [UiAction::Agent(AgentRequest::Input { prompt })]
                        if prompt.plain_text() == Some(text)));
                state.lock().unwrap().stop_thinking();
            }
            assert!(state.lock().unwrap().interaction.queue.is_empty());
        }
    }

    #[test]
    fn queued_asap_reaches_idle_agent_while_command_is_pending() {
        let state = Mutex::new(RuntimeState::default());
        {
            let mut app = state.lock().unwrap();
            app.begin_command_execution();
            app.interaction.queue.push(
                "after".into(),
                crate::interaction::PromptDelivery::AfterTurn,
            );
            app.interaction.queue.push(
                "confirmation".into(),
                crate::interaction::PromptDelivery::Asap,
            );
        }
        let effects = RuntimeController::dispatch_next_queued(&state);
        assert!(matches!(effects.as_slice(),
            [UiAction::Agent(AgentRequest::Input { prompt })]
                if prompt.plain_text() == Some("confirmation")));
        state.lock().unwrap().stop_thinking();
        assert!(RuntimeController::dispatch_next_queued(&state).is_empty());
        state.lock().unwrap().finish_command_execution();
        assert!(
            matches!(RuntimeController::dispatch_next_queued(&state).as_slice(),
            [UiAction::Agent(AgentRequest::Input { prompt })]
                if prompt.plain_text() == Some("after"))
        );
    }

    #[test]
    fn escape_cancels_all_asap_before_after_turn_candidates() {
        let state = Arc::new(Mutex::new(RuntimeState::default()));
        state.lock().unwrap().session.status = crate::SessionStatus::Running;
        let mut config = Config::default();
        let mut input = InputState::new(&config);
        let mut scroll = ScrollState::default();
        let mut page = None;
        let mut help_visible = false;
        let mut help_scroll = crate::interaction::HelpScrollState::default();
        let mut notice = NoticeState::default();
        let mut mouse_selection = MouseSelection::default();
        let mut pane_resize = PaneResizeState::default();
        let mut approval = None;
        let mut question = None;
        let mut queue = PendingPromptQueue::default();
        queue.push("a".into(), crate::interaction::PromptDelivery::Asap);
        queue.push("b".into(), crate::interaction::PromptDelivery::AfterTurn);
        let mut themes = Vec::new();
        let mut theme = config.theme();

        let effects = RuntimeController::apply_terminal_route(
            TerminalRoute::Ordinary(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            TerminalSize {
                width: 80,
                height: 30,
            },
            Instant::now(),
            &state,
            &SelectionFrame::default(),
            &mut terminal_ui(
                &mut scroll,
                &mut input,
                &mut page,
                &mut help_visible,
                &mut help_scroll,
                &mut notice,
                &mut mouse_selection,
                &mut pane_resize,
                &mut approval,
                &mut question,
                &mut queue,
                &mut config,
                &mut themes,
                &mut theme,
            ),
        );
        assert!(
            effects.is_empty(),
            "candidate cancellation must not interrupt"
        );
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.entries()[0].prompt, "b");
        state.lock().unwrap().interaction.queue = queue;
        assert!(RuntimeController::dispatch_next_queued(&state).is_empty());
    }

    #[test]
    fn queue_acknowledgments_are_session_scoped_and_drive_the_clear_barrier() {
        use crate::agent::AsapQueueOperation::{Clear, Submit};
        let state = Arc::new(Mutex::new(RuntimeState::default()));
        state.lock().unwrap().session.session_id = Some("current".into());
        let mut queue = PendingPromptQueue::default();
        queue.push("a".into(), crate::interaction::PromptDelivery::Asap);
        let sending = queue.take_next(true).unwrap();
        queue.begin_submission(sending);
        queue.cancel_asap();
        let mut scroll = ScrollState::default();
        let mut input = InputState::new(&Config::default());
        let mut page = None;
        let mut approval = None;
        let mut question = None;
        let mut deliver = |queue: &mut PendingPromptQueue,
                           session_id: &str,
                           operation,
                           prompts: Vec<String>,
                           error| {
            RuntimeController::apply_agent(
                AgentEvent::Interaction(InteractionEvent::AsapQueue {
                    session_id: session_id.into(),
                    prompts,
                    operation: Some(operation),
                    error,
                }),
                &state,
                &mut runtime_ui(
                    &mut scroll,
                    &mut input,
                    &mut page,
                    &mut approval,
                    &mut question,
                    queue,
                ),
            )
        };
        assert!(deliver(&mut queue, "old", Submit, Vec::new(), None).is_empty());
        assert_eq!(queue.entries()[0].prompt, "a");
        assert!(!queue.take_clear_request());
        let effects = deliver(
            &mut queue,
            "current",
            Submit,
            vec!["expanded a".into()],
            None,
        );
        assert!(matches!(
            effects.as_slice(),
            [UiAction::Agent(AgentRequest::ClearAsap)]
        ));
        assert!(!queue.take_clear_request());
        assert!(deliver(
            &mut queue,
            "current",
            Clear,
            vec!["expanded a".into()],
            Some("clear rejected".into())
        )
        .is_empty());
        assert!(queue.has_asap());
        queue.cancel_asap();
        assert!(queue.take_clear_request());
        assert!(deliver(&mut queue, "current", Clear, Vec::new(), None).is_empty());
        assert!(queue.is_empty());
    }

    #[test]
    fn session_cost_is_scoped_validated_and_does_not_invalidate_transcript() {
        let state = Arc::new(Mutex::new(RuntimeState::default()));
        {
            let mut app = state.lock().unwrap();
            app.session.session_id = Some("current".into());
            app.render.transcript_cache.valid = true;
        }
        let mut scroll = ScrollState::default();
        let mut input = InputState::new(&Config::default());
        let mut page = None;
        let mut approval = None;
        let mut question = None;
        let mut queue = PendingPromptQueue::default();
        let mut ui = runtime_ui(
            &mut scroll,
            &mut input,
            &mut page,
            &mut approval,
            &mut question,
            &mut queue,
        );
        for (session_id, usd, expected) in [
            ("current", Some(1.25), Some(1.25)),
            ("old", Some(9.0), Some(1.25)),
            ("current", Some(-1.0), None),
            ("current", Some(f64::NAN), None),
            ("current", Some(f64::INFINITY), None),
            ("current", Some(0.0), Some(0.0)),
            ("current", None, None),
            ("current", Some(2.5), Some(2.5)),
        ] {
            RuntimeController::apply_agent(
                AgentEvent::Session(crate::agent::SessionEvent::Cost {
                    session_id: session_id.into(),
                    usd,
                }),
                &state,
                &mut ui,
            );
            let app = state.lock().unwrap();
            assert_eq!(app.session.cost_usd, expected);
            assert!(app.render.transcript_cache.valid);
        }
        RuntimeController::apply_agent(
            AgentEvent::Session(crate::agent::SessionEvent::Attached(
                crate::agent::AttachedSession {
                    protocol_version: None,
                    max_frame_bytes: None,
                    id: "new".into(),
                    status: crate::agent::AgentStatus::Idle,
                    provider: None,
                    model: None,
                    mode: None,
                    title: None,
                    workspace: None,
                },
            )),
            &state,
            &mut ui,
        );
        assert_eq!(state.lock().unwrap().session.cost_usd, None);
    }

    #[test]
    fn rejected_submission_clears_pending_work() {
        for (prompt, code) in [
            ("hello", "input-failed"),
            ("/skill:review", "skill-unknown"),
            ("/skill:review", "pi-rpc-prompt"),
        ] {
            let state = Arc::new(Mutex::new(RuntimeState::default()));
            state
                .lock()
                .unwrap()
                .admit_submission(&PromptInput::text(prompt), true);
            let mut scroll = ScrollState::default();
            let mut input = InputState::new(&Config::default());
            let mut page = None;
            let mut approval = None;
            let mut question = None;
            let mut queue = PendingPromptQueue::default();
            agent::apply_agent_error(
                code,
                "rejected",
                &state,
                &mut runtime_ui(
                    &mut scroll,
                    &mut input,
                    &mut page,
                    &mut approval,
                    &mut question,
                    &mut queue,
                ),
            );
            let app = state.lock().unwrap();
            assert!(app.pending_submissions.is_empty());
            assert!(!app.session.working);
            assert!(
                matches!(&app.transcript.nodes().last().unwrap().item, crate::display::DisplayItem::Block(block)
                if block.content.contains("rejected"))
            );
        }
    }

    #[test]
    fn failed_image_draft_materialization_restores_the_atomic_block() {
        let state = Arc::new(Mutex::new(RuntimeState::default()));
        state.lock().unwrap().begin_new_conversation("standard");
        let image = PromptImage {
            media_type: "image/png".into(),
            data: vec![1, 2, 3],
            name: Some("clip.png".into()),
        };
        let prompt = PromptInput {
            parts: vec![crate::PromptPart::Image(image)],
        };
        let mut queue = PendingPromptQueue::default();
        let outcome = RuntimeController::apply_input_action(
            InputAction::Send(prompt.clone()),
            state.as_ref(),
            &mut queue,
        );
        assert!(matches!(
            outcome.effects.as_slice(),
            [UiAction::Agent(AgentRequest::NewInput { prompt: sent, .. })] if sent == &prompt
        ));

        let mut scroll = ScrollState::default();
        let mut input = InputState::new(&Config::default());
        let mut page = None;
        let mut approval = None;
        let mut question = None;
        RuntimeController::apply_agent(
            AgentEvent::Session(crate::agent::SessionEvent::Attached(
                crate::agent::AttachedSession {
                    protocol_version: Some(7),
                    max_frame_bytes: None,
                    id: "new-session".into(),
                    status: crate::agent::AgentStatus::Idle,
                    provider: None,
                    model: None,
                    mode: Some("standard".into()),
                    title: None,
                    workspace: None,
                },
            )),
            &state,
            &mut runtime_ui(
                &mut scroll,
                &mut input,
                &mut page,
                &mut approval,
                &mut question,
                &mut queue,
            ),
        );
        assert!(state.lock().unwrap().is_new_conversation());

        agent::apply_agent_error(
            "new-input-failed",
            "bad image",
            &state,
            &mut runtime_ui(
                &mut scroll,
                &mut input,
                &mut page,
                &mut approval,
                &mut question,
                &mut queue,
            ),
        );
        assert_eq!(input.display_text().text, "[Image clip.png]");
    }

    #[test]
    fn first_direct_user_message_commits_the_attached_new_conversation() {
        let state = Arc::new(Mutex::new(RuntimeState::default()));
        state.lock().unwrap().begin_new_conversation("standard");
        let _ = state
            .lock()
            .unwrap()
            .materialize_new_conversation(PromptInput::text("first"));
        let mut scroll = ScrollState::default();
        let mut input = InputState::new(&Config::default());
        let mut page = None;
        let mut approval = None;
        let mut question = None;
        let mut queue = PendingPromptQueue::default();
        let mut ui = runtime_ui(
            &mut scroll,
            &mut input,
            &mut page,
            &mut approval,
            &mut question,
            &mut queue,
        );
        let echo = AgentEvent::Timeline(crate::agent::TimelineEvent::Append(
            crate::agent::TimelineRecord {
                sequence: Some(1),
                time_ms: None,
                surface: Some(crate::agent::SurfaceOperation::Append),
                source_sequences: Vec::new(),
                fact: crate::agent::TimelineFact::UserMessage {
                    text: "first".into(),
                    source_kind: Some("user".into()),
                    content: vec![crate::agent::ContentBlock::Text("first".into())],
                    source: Default::default(),
                },
            },
        ));
        RuntimeController::apply_agent(echo.clone(), &state, &mut ui);
        assert!(
            state.lock().unwrap().is_new_conversation(),
            "old-session echo cannot commit the draft"
        );
        RuntimeController::apply_agent(
            AgentEvent::Session(crate::agent::SessionEvent::Attached(
                crate::agent::AttachedSession {
                    protocol_version: None,
                    max_frame_bytes: None,
                    id: "new".into(),
                    status: crate::agent::AgentStatus::Idle,
                    provider: None,
                    model: None,
                    mode: None,
                    title: None,
                    workspace: None,
                },
            )),
            &state,
            &mut ui,
        );
        RuntimeController::apply_agent(echo, &state, &mut ui);
        assert!(!state.lock().unwrap().is_new_conversation());
    }

    #[test]
    fn clipboard_read_failure_becomes_visible_without_reentrant_locking() {
        let state = Mutex::new(RuntimeState::default());
        assert!(RuntimeController::apply_effect_result(
            EffectResult::ClipboardRead(Err("denied".into())),
            &state,
            Instant::now(),
        ));
        assert!(!state.lock().unwrap().transcript.is_empty());
    }
}
