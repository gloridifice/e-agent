//! Terminal, pointer, selection, Reading, and ordinary-key controller behavior.

use super::{
    agent_action, paste_text, runtime_command, scroll_lines, scroll_page, transcript_view_height,
    AgentRequest, Arc, InputPageSession, InputPageUiState, Instant, KeyEvent, LocalCommandContext,
    Mutex, PointerEvent, Rect, RuntimeState, ScrollState, SelectionFrame, TerminalRoute,
    TerminalSize, TerminalUiState, UiAction,
};
use crate::i18n::tr;
use crate::key_mapping::{Action, Scope};

pub(super) fn apply_terminal_route(
    route: TerminalRoute,
    size: TerminalSize,
    now: Instant,
    state: &Arc<Mutex<RuntimeState>>,
    selection_frame: &SelectionFrame,
    ui: &mut TerminalUiState<'_>,
) -> Vec<UiAction> {
    if matches!(
        route,
        TerminalRoute::Pointer(
            PointerEvent::PrimaryPress { .. }
                | PointerEvent::MiddlePress { .. }
                | PointerEvent::FocusLost
        ) | TerminalRoute::OpenHelp
            | TerminalRoute::Paste { .. }
    ) {
        ui.input.navigation = Default::default();
    }
    if matches!(
        route,
        TerminalRoute::Pointer(PointerEvent::FocusLost | PointerEvent::Wheel { .. })
            | TerminalRoute::TranscriptPage { .. }
    ) {
        state.lock().unwrap().file_link_gesture.cancel();
    }
    if !*ui.help_visible && !matches!(route, TerminalRoute::OpenHelp) {
        let mut app = state.lock().unwrap();
        if app.mcp.is_some() {
            app.file_link_gesture.cancel();
        }
        if let Some(menu) = &mut app.mcp {
            ui.mouse_selection.clear();
            ui.pane_resize.cancel();
            let (close, effects) = match route {
                TerminalRoute::Paste { text } => {
                    menu.paste(&crate::input::normalize_paste_text(&text));
                    (false, vec![])
                }
                TerminalRoute::ReadClipboard if menu.editor.is_some() => {
                    (false, vec![UiAction::ReadClipboard])
                }
                TerminalRoute::Ordinary(key)
                | TerminalRoute::InputPage(key)
                | TerminalRoute::Reading(key)
                | TerminalRoute::History(key)
                | TerminalRoute::Approval(key) => {
                    let input = if matches!(menu.view, crate::mcp::McpView::Login) {
                        crate::login::input(&ui.config.key_mapping, &key, menu.key_scope())
                    } else {
                        ui.config.key_mapping.input(menu.key_scope(), &key)
                    };
                    if input == crate::key_mapping::MappedKey::Command(Action::Paste) {
                        (false, vec![UiAction::ReadClipboard])
                    } else {
                        menu.handle_input(input)
                    }
                }
                TerminalRoute::TranscriptPage { up } if menu.editor.is_none() => {
                    menu.handle_input(crate::key_mapping::MappedKey::Command(if up {
                        Action::MoveUpFast
                    } else {
                        Action::MoveDownFast
                    }))
                }
                TerminalRoute::Pointer(PointerEvent::Wheel { up, .. }) if menu.editor.is_none() => {
                    menu.handle_input(crate::key_mapping::MappedKey::Command(if up {
                        Action::MoveUp
                    } else {
                        Action::MoveDown
                    }))
                }
                _ => (false, vec![]),
            };
            if close {
                app.mcp = None;
            }
            return effects;
        }
    }
    {
        let mut app = state.lock().unwrap();
        let armed = app.link_copy.armed;
        if !matches!(route, TerminalRoute::Ignore) {
            app.link_copy.armed = false;
        }
        if armed && app.session.new_conversation.is_none() {
            if let TerminalRoute::Ordinary(key) = &route {
                if key.modifiers.is_empty() {
                    if let crossterm::event::KeyCode::Char(tag) = key.code {
                        return app
                            .link_copy
                            .target(tag)
                            .map(UiAction::WriteClipboard)
                            .into_iter()
                            .collect();
                    }
                }
                return Vec::new();
            }
        }
    }
    if *ui.help_visible {
        if let TerminalRoute::Pointer(PointerEvent::Wheel { up, .. }) = &route {
            ui.mouse_selection.clear();
            ui.help_scroll.scroll_lines(*up, 3);
            return vec![UiAction::RequestDraw(crate::DrawPriority::Interactive)];
        }
    }
    if !*ui.help_visible {
        if let (Some(card), TerminalRoute::Pointer(pointer)) = (
            ui.approval.as_mut().filter(|card| card.review.is_some()),
            &route,
        ) {
            ui.mouse_selection.clear();
            ui.pane_resize.cancel();
            if let PointerEvent::Wheel { up, .. } = pointer {
                return scroll_approval(card, size, *up, 3);
            }
            return Vec::new();
        }
    }
    if let TerminalRoute::Pointer(PointerEvent::Wheel { up, column, row }) = &route {
        ui.mouse_selection.clear();
        if ui.pane_resize.is_active() || *column >= size.width || *row >= size.height {
            return Vec::new();
        }
        let mut app = state.lock().unwrap();
        let layout =
            crate::ui::screen::resolved_layout(Rect::new(0, 0, size.width, size.height), &app);
        let over_preview = match layout {
            crate::ui::screen::ScreenLayout::Split { preview, .. } => {
                if preview.width > 0 && *column == preview.x {
                    return Vec::new();
                }
                preview.contains((*column, *row).into())
            }
            crate::ui::screen::ScreenLayout::PreviewOnly(_) => true,
            crate::ui::screen::ScreenLayout::MainOnly(_) => false,
        };
        if over_preview {
            app.preview.scroll_lines(*up, 3);
            return vec![UiAction::RequestDraw(crate::DrawPriority::Interactive)];
        }
    }
    if state.lock().unwrap().history_page.is_some() {
        if let TerminalRoute::Pointer(pointer) = &route {
            if !matches!(pointer, PointerEvent::Wheel { .. }) {
                let context = {
                    let app = state.lock().unwrap();
                    crate::ui::selection_context(
                        &app,
                        ui.input_page.as_ref(),
                        ui.approval.as_ref(),
                        *ui.help_visible,
                    )
                };
                if !selection_frame.matches_viewport(size.width, size.height)
                    || selection_frame.context() != context
                {
                    ui.mouse_selection.clear();
                    return Vec::new();
                }
                let update = ui.mouse_selection.handle(*pointer, selection_frame);
                return update
                    .copy
                    .map(UiAction::WriteClipboard)
                    .into_iter()
                    .collect();
            }
        }
        ui.mouse_selection.clear();
        let mut app = state.lock().unwrap();
        let Some(page) = app.history_page.as_mut() else {
            return Vec::new();
        };
        let mut changed = false;
        let mut close = false;
        match route {
            TerminalRoute::History(key) => {
                let current = page.offset();
                let half = page.body_height.max(1).div_ceil(2);
                let full = page.body_height.max(1);
                match ui.config.key_mapping.resolve(Scope::History, &key) {
                    Some(Action::Exit) => {
                        close = true;
                        changed = true;
                    }
                    Some(Action::ToggleView) => {
                        page.toggle_view();
                        changed = true;
                    }
                    Some(Action::MoveDown) => {
                        page.set_offset(current.saturating_add(1));
                        changed = true;
                    }
                    Some(Action::MoveUp) => {
                        page.set_offset(current.saturating_sub(1));
                        changed = true;
                    }
                    Some(Action::MoveDownHalf) => {
                        page.set_offset(current.saturating_add(half));
                        changed = true;
                    }
                    Some(Action::MoveUpHalf) => {
                        page.set_offset(current.saturating_sub(half));
                        changed = true;
                    }
                    Some(Action::MoveDownFast) => {
                        page.set_offset(current.saturating_add(full));
                        changed = true;
                    }
                    Some(Action::MoveUpFast) => {
                        page.set_offset(current.saturating_sub(full));
                        changed = true;
                    }
                    _ => {}
                }
            }
            TerminalRoute::Pointer(PointerEvent::Wheel { up, .. }) => {
                let current = page.offset();
                page.set_offset(if up {
                    current.saturating_sub(3)
                } else {
                    current.saturating_add(3)
                });
                changed = true;
            }
            _ => {}
        }
        if close {
            app.history_page = None;
        }
        return changed
            .then_some(UiAction::RequestDraw(crate::DrawPriority::Interactive))
            .into_iter()
            .collect();
    }
    let mut effects = Vec::new();
    match route {
        route @ (TerminalRoute::Pointer(PointerEvent::Wheel { up, .. })
        | TerminalRoute::TranscriptPage { up }) => {
            ui.mouse_selection.clear();
            let page = matches!(route, TerminalRoute::TranscriptPage { .. });
            let before = {
                let mut app = state.lock().unwrap();
                if app.reading_terminal_owner().is_some() {
                    app.clear_reading_layout_anchor();
                }
                let height = transcript_view_height(
                    size,
                    &app,
                    ui.input,
                    ui.input_page.as_ref(),
                    ui.approval.as_ref(),
                    ui.queue.entries(),
                );
                if page {
                    scroll_page(
                        ui.scroll,
                        height,
                        app.render.transcript_cache.display_len(),
                        up,
                    );
                } else {
                    scroll_lines(
                        ui.scroll,
                        height,
                        app.render.transcript_cache.display_len(),
                        up,
                        3,
                    );
                }
                if up
                    && ui.scroll.offset == 0
                    && !ui.scroll.follow
                    && !app.session.history_exhausted
                    && !app.session.history_loading
                {
                    if let Some(seq) = app
                        .session
                        .min_seq
                        .or(app.application_conversation.then_some(0))
                    {
                        app.session.history_loading = true;
                        Some(seq)
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(before_seq) = before {
                effects.push(agent_action(AgentRequest::History {
                    before_sequence: before_seq,
                    limit: 400,
                }));
            }
        }
        TerminalRoute::Pointer(pointer) => {
            let area = Rect::new(0, 0, size.width, size.height);
            let (pane_percent, preview_fullscreen) = {
                let app = state.lock().unwrap();
                (app.message_pane_percent(), app.preview_fullscreen())
            };
            let separator_hit = matches!(
                pointer,
                PointerEvent::PrimaryPress { column, .. } | PointerEvent::MiddlePress { column, .. }
                    if !*ui.help_visible
                        && crate::ui::screen::separator_hit(
                            area,
                            pane_percent,
                            preview_fullscreen,
                            column,
                        )
            );

            if separator_hit {
                state.lock().unwrap().file_link_gesture.cancel();
                if matches!(pointer, PointerEvent::MiddlePress { .. }) {
                    return effects;
                }
                ui.mouse_selection.clear();
                let collapsed = matches!(
                    crate::ui::screen::layout(area, pane_percent, preview_fullscreen),
                    crate::ui::screen::ScreenLayout::MainOnly(_)
                );
                ui.pane_resize.begin(
                    match pointer {
                        PointerEvent::PrimaryPress { column, .. } => column,
                        _ => unreachable!("separator hit only matches primary press"),
                    },
                    pane_percent,
                    collapsed,
                );
                return effects;
            }

            if ui.pane_resize.is_active() {
                match pointer {
                    PointerEvent::PrimaryDrag { column, .. } => {
                        ui.pane_resize.update(column, size.width);
                        ui.mouse_selection.clear();
                    }
                    PointerEvent::PrimaryRelease { .. } => {
                        if let Some(drag) = ui.pane_resize.finish() {
                            let mut app = state.lock().unwrap();
                            if let Some(reading) = &mut app.reading {
                                reading.preview_collapsed = drag.pending_collapsed;
                                if !drag.pending_collapsed {
                                    ui.config.reading_message_pane_percent = drag.pending_percent;
                                    app.config.reading_message_pane_percent = drag.pending_percent;
                                    effects.push(UiAction::PersistConfig(ui.config.clone()));
                                }
                            } else if let Some(width) = &mut app.parallel_preview_width {
                                *width = drag.pending_percent;
                            } else {
                                ui.config.message_pane_percent = drag.pending_percent;
                                app.config.message_pane_percent = drag.pending_percent;
                                effects.push(UiAction::PersistConfig(ui.config.clone()));
                            }
                        }
                        ui.mouse_selection.clear();
                    }
                    PointerEvent::FocusLost => {
                        ui.pane_resize.cancel();
                        ui.mouse_selection.clear();
                    }
                    _ => {}
                }
                return effects;
            }

            let context = {
                let app = state.lock().unwrap();
                crate::ui::selection_context(
                    &app,
                    ui.input_page.as_ref(),
                    ui.approval.as_ref(),
                    *ui.help_visible,
                )
            };
            if !selection_frame.matches_viewport(size.width, size.height)
                || selection_frame.context() != context
            {
                state.lock().unwrap().file_link_gesture.cancel();
                ui.mouse_selection.clear();
                return effects;
            }
            if !*ui.help_visible && ui.input_page.is_none() && ui.approval.is_none() {
                let mut app = state.lock().unwrap();
                let cwd = app.session.session_cwd.clone().unwrap_or_default();
                let context = app.file_link_context(
                    ui.input_page.as_ref(),
                    ui.approval.as_ref(),
                    *ui.help_visible,
                );
                effects.extend(app.file_link_gesture.pointer(
                    pointer,
                    selection_frame,
                    context,
                    &cwd,
                    now,
                ));
            }
            let update = ui.mouse_selection.handle(pointer, selection_frame);
            if let Some(text) = update.copy {
                effects.push(UiAction::WriteClipboard(text));
            }
        }
        TerminalRoute::Paste { text } => {
            ui.mouse_selection.clear();
            paste_text(ui.input, ui.input_page, text, ui.config.paste_file_bytes);
        }
        TerminalRoute::ReadClipboard => {
            ui.mouse_selection.clear();
            effects.push(UiAction::ReadClipboard);
        }
        TerminalRoute::Help { action } => {
            ui.mouse_selection.clear();
            let viewport = ui.help_scroll.viewport_rows().max(1);
            let changed = match action {
                Some(Action::Close | Action::Exit) => {
                    *ui.help_visible = false;
                    true
                }
                Some(Action::MoveUp) => {
                    ui.help_scroll.scroll_lines(true, 1);
                    true
                }
                Some(Action::MoveDown) => {
                    ui.help_scroll.scroll_lines(false, 1);
                    true
                }
                Some(Action::MoveUpHalf) => {
                    ui.help_scroll.scroll_lines(true, viewport.div_ceil(2));
                    true
                }
                Some(Action::MoveDownHalf) => {
                    ui.help_scroll.scroll_lines(false, viewport.div_ceil(2));
                    true
                }
                Some(Action::MoveUpFast) => {
                    ui.help_scroll.scroll_lines(true, viewport);
                    true
                }
                Some(Action::MoveDownFast) => {
                    ui.help_scroll.scroll_lines(false, viewport);
                    true
                }
                _ => false,
            };
            if changed {
                effects.push(UiAction::RequestDraw(crate::DrawPriority::Interactive));
            }
        }
        TerminalRoute::OpenHelp => open_help(ui),
        TerminalRoute::Global(action) => {
            let macro_blocks = {
                let app = state.lock().unwrap();
                app.session.macro_execution.is_some()
                    && (matches!(action, Action::ChooseEffort | Action::OpenMcp)
                        || (matches!(action, Action::ChooseModel | Action::ResumeSession)
                            && !app.application_conversation))
            };
            if macro_blocks {
                state
                    .lock()
                    .unwrap()
                    .push_error_message("Wait for the prompt macro route to be restored");
                return effects;
            }
            ui.mouse_selection.clear();
            match action {
                Action::QuitConversation => effects.push(UiAction::Quit),
                Action::CopyLink => {
                    let mut app = state.lock().unwrap();
                    app.link_copy.armed =
                        app.session.new_conversation.is_none() && !app.link_copy.links.is_empty();
                }
                Action::EnterReadMode => effects.extend(enter_reading(size, now, state, ui)),
                Action::TogglePreview => {
                    ui.pane_resize.cancel();
                    state.lock().unwrap().toggle_preview_fullscreen();
                }
                Action::ChooseModel => {
                    let app = state.lock().unwrap();
                    if app.application_conversation {
                        *ui.input_page = Some(app.open_model_picker());
                    } else {
                        *ui.input_page = Some(if app.frontend.has_legacy_controls() {
                            InputPageSession::model().for_model_backend(app.frontend.backend())
                        } else {
                            InputPageSession::model_catalog()
                        });
                        effects.push(agent_action(AgentRequest::ModelGet));
                    }
                }
                Action::ChooseEffort | Action::ResumeSession => {
                    let (application, detached) = {
                        let app = state.lock().unwrap();
                        (app.application_conversation, app.pending_backend.is_some())
                    };
                    if application && action == Action::ResumeSession {
                        *ui.input_page = Some(InputPageSession::application_resume());
                    } else if application && action == Action::ChooseEffort {
                        *ui.input_page = state.lock().unwrap().open_effort_picker();
                    } else if detached {
                        state.lock().unwrap().push_error_message(
                            "Send a message before opening native model controls",
                        );
                    } else if !state.lock().unwrap().frontend.has_legacy_controls() {
                        state.lock().unwrap().push_error_message(
                            "This control is unavailable on the active backend",
                        );
                    } else if action == Action::ChooseEffort {
                        *ui.input_page = Some(InputPageSession::effort());
                        effects.push(agent_action(AgentRequest::ModelGet));
                    } else {
                        *ui.input_page = Some(InputPageSession::resume());
                        effects.push(agent_action(AgentRequest::ListSessions));
                    }
                }
                Action::OpenMcp => {
                    let mut app = state.lock().unwrap();
                    if app.application_conversation {
                        effects.extend(
                            runtime_command::open_shared_mcp(&mut app, "").map(agent_action),
                        );
                    } else if app.mcp_available {
                        app.next_mcp_page_id += 1;
                        let (menu, request) = crate::mcp::McpState::open(app.next_mcp_page_id);
                        app.mcp = Some(menu);
                        app.reading = None;
                        app.history_page = None;
                        effects.push(agent_action(request));
                    }
                }
                Action::OpenSettings => {
                    let app = state.lock().unwrap();
                    *ui.input_page = Some(app.open_settings(&app.catalogs.new_modes, ui.themes));
                }
                _ => {}
            }
        }
        TerminalRoute::InputPage(key) => {
            ui.mouse_selection.clear();
            effects.extend(super::input::apply_input_page_key(
                &key,
                state,
                &mut InputPageUiState {
                    input_page: ui.input_page,
                    input: ui.input,
                    config: ui.config,
                    themes: ui.themes,
                    theme: ui.theme,
                    question: ui.question,
                },
            ));
        }
        TerminalRoute::Approval(key) => {
            ui.mouse_selection.clear();
            ui.pane_resize.cancel();
            let action = ui.config.key_mapping.resolve(Scope::Approval, &key);
            match action {
                Some(
                    Action::MoveUp | Action::MoveDown | Action::MoveUpFast | Action::MoveDownFast,
                ) => {
                    if let Some(card) = ui.approval.as_mut().filter(|card| card.review.is_some()) {
                        let (_, height) = crate::interaction::ApprovalCard::review_viewport(
                            size.width,
                            size.height,
                        );
                        let step =
                            if matches!(action, Some(Action::MoveUpFast | Action::MoveDownFast)) {
                                height.max(1)
                            } else {
                                1
                            };
                        effects.extend(scroll_approval(
                            card,
                            size,
                            matches!(action, Some(Action::MoveUp | Action::MoveUpFast)),
                            step,
                        ));
                    }
                }
                Some(Action::Allow)
                    if ui
                        .approval
                        .as_ref()
                        .is_some_and(|card| card.review.is_some())
                        && (size.width < 4 || size.height < 4) => {}
                _ if key.kind == crossterm::event::KeyEventKind::Press => {
                    effects.extend(super::input::answer_approval(action, ui.approval))
                }
                _ => {}
            }
        }
        TerminalRoute::Reading(key) => {
            ui.mouse_selection.clear();
            effects.extend(apply_reading_key(&key, size, state, ui));
        }
        TerminalRoute::Ordinary(key) => {
            ui.mouse_selection.clear();
            effects.extend(apply_ordinary_key(key, size, now, state, ui));
        }
        TerminalRoute::History(_) | TerminalRoute::Ignore => {}
    }
    effects
}

fn open_help(ui: &mut TerminalUiState<'_>) {
    ui.pane_resize.cancel();
    ui.mouse_selection.clear();
    ui.help_scroll.reset();
    *ui.help_visible = true;
}

fn scroll_approval(
    card: &mut crate::interaction::ApprovalCard,
    size: TerminalSize,
    up: bool,
    step: usize,
) -> Vec<UiAction> {
    let (width, height) =
        crate::interaction::ApprovalCard::review_viewport(size.width, size.height);
    let max = card.review_rows(width).len().saturating_sub(height.max(1));
    let offset = card.review_offset.min(max);
    card.review_offset = if up {
        offset.saturating_sub(step)
    } else {
        offset.saturating_add(step).min(max)
    };
    vec![UiAction::RequestDraw(crate::DrawPriority::Interactive)]
}

fn enter_reading(
    size: TerminalSize,
    now: Instant,
    state: &Arc<Mutex<RuntimeState>>,
    ui: &mut TerminalUiState<'_>,
) -> Vec<UiAction> {
    let viewport_height = {
        let app = state.lock().unwrap();
        transcript_view_height(
            size,
            &app,
            ui.input,
            None,
            ui.approval.as_ref(),
            ui.queue.entries(),
        )
    };
    let (entered, actions) = {
        let mut app = state.lock().unwrap();
        let entered = app.enter_reading(ui.input, ui.scroll, viewport_height);
        (entered, app.take_actions())
    };
    if entered {
        ui.pane_resize.cancel();
    } else {
        ui.notice
            .show(tr(ui.config.language, "terminal.no_readable_content"), now);
    }
    actions
}

pub(super) fn apply_reading_key(
    key: &KeyEvent,
    size: TerminalSize,
    state: &Arc<Mutex<RuntimeState>>,
    ui: &mut TerminalUiState<'_>,
) -> Vec<UiAction> {
    let viewport_height = {
        let app = state.lock().unwrap();
        transcript_view_height(
            size,
            &app,
            ui.input,
            ui.input_page.as_ref(),
            ui.approval.as_ref(),
            ui.queue.entries(),
        )
    };
    let item_mode = state
        .lock()
        .unwrap()
        .reading
        .as_ref()
        .is_some_and(|reading| reading.item_cursor.is_some());
    let scope = if item_mode {
        Scope::ReadModeItem
    } else {
        Scope::ReadMode
    };
    match ui.config.key_mapping.resolve(scope, key) {
        Some(Action::Exit) => {
            ui.pane_resize.cancel();
            let mut app = state.lock().unwrap();
            app.exit_reading(ui.input);
            app.take_actions()
        }
        Some(Action::BackToBlocks) => {
            let mut app = state.lock().unwrap();
            app.leave_reading_items();
            app.take_actions()
        }
        Some(
            action
            @ (Action::MoveDown | Action::MoveUp | Action::MoveDownFast | Action::MoveUpFast),
        ) => {
            let up = matches!(action, Action::MoveUp | Action::MoveUpFast);
            let steps = if matches!(action, Action::MoveUpFast | Action::MoveDownFast) {
                15
            } else {
                1
            };
            let mut app = state.lock().unwrap();
            if steps > 1 && app.reading_terminal_owner().is_some() {
                app.clear_reading_layout_anchor();
                scroll_page(
                    ui.scroll,
                    viewport_height,
                    app.render.transcript_cache.layout.total_rows(),
                    up,
                );
                return app.take_actions();
            }
            for _ in 0..steps {
                let in_items = app
                    .reading
                    .as_ref()
                    .is_some_and(|reading| reading.item_cursor.is_some());
                let moved = if in_items {
                    let direction = if up {
                        crate::ReadingDirection::Up
                    } else {
                        crate::ReadingDirection::Down
                    };
                    app.move_reading_item(direction, ui.scroll, viewport_height)
                } else {
                    app.move_reading_block(if up { -1 } else { 1 }, ui.scroll, viewport_height)
                };
                if !moved {
                    break;
                }
            }
            app.take_actions()
        }
        Some(Action::MoveLeft) if item_mode => {
            let mut app = state.lock().unwrap();
            app.move_reading_item(crate::ReadingDirection::Left, ui.scroll, viewport_height);
            app.take_actions()
        }
        Some(Action::MoveRight | Action::EnterItems) => {
            let mut app = state.lock().unwrap();
            if item_mode {
                app.move_reading_item(crate::ReadingDirection::Right, ui.scroll, viewport_height);
            } else {
                app.enter_reading_items();
            }
            app.take_actions()
        }
        Some(Action::CopyBlock) => state
            .lock()
            .unwrap()
            .reading_copy_text()
            .map(|text| vec![UiAction::WriteClipboard(text)])
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn preview_paste_file(
    size: TerminalSize,
    now: Instant,
    state: &Mutex<RuntimeState>,
    ui: &mut TerminalUiState<'_>,
) -> Vec<UiAction> {
    use crate::{PreviewRef, PreviewRevealIntent, PreviewRevision, PreviewTarget};
    let Some((chip, reference)) = ui.input.paste_preview() else {
        ui.notice
            .show(tr(ui.config.language, "composer.file_no_chip"), now);
        return Vec::new();
    };
    let mut app = state.lock().unwrap();
    let key = chip.preview_key();
    let target = PreviewTarget {
        id: key.0.clone(),
        reference: PreviewRef::Deferred {
            key,
            revision: PreviewRevision(0),
        },
    };
    // Reread and verify on every explicit Preview request.
    app.preview
        .select_with_intent(None, PreviewRevealIntent::Page);
    let request = app
        .preview
        .select_with_intent(Some(target), PreviewRevealIntent::Page);
    app.preview.scroll_to_start();
    if matches!(
        crate::ui::screen::layout(
            Rect::new(0, 0, size.width, size.height),
            app.message_pane_percent(),
            app.preview_fullscreen()
        ),
        crate::ui::screen::ScreenLayout::MainOnly(_)
    ) {
        app.toggle_preview_fullscreen();
    }
    request
        .map(|request| {
            UiAction::PasteFile(crate::action::PasteEffect::Preview {
                chip,
                reference,
                request,
            })
        })
        .into_iter()
        .collect()
}

pub(super) fn apply_ordinary_key(
    key: KeyEvent,
    size: TerminalSize,
    now: Instant,
    state: &Arc<Mutex<RuntimeState>>,
    ui: &mut TerminalUiState<'_>,
) -> Vec<UiAction> {
    ui.input.key_mapping = ui.config.key_mapping.clone();
    if ui
        .config
        .key_mapping
        .resolve(ui.input.key_scope(false), &key)
        == Some(Action::CancelOrInterrupt)
        && !ui.queue.is_empty()
        && state.lock().unwrap().shell.active.is_none()
    {
        if ui.queue.has_asap() {
            ui.queue.cancel_asap();
            return ui
                .queue
                .take_clear_request()
                .then_some(UiAction::Agent(crate::AgentRequest::ClearAsap))
                .into_iter()
                .collect();
        }
        ui.queue.cancel_latest();
        return Vec::new();
    }

    let (idle, catalogs, input_width) = {
        let app = state.lock().unwrap();
        (
            app.shell.active.is_none()
                && app.session.macro_execution.is_none()
                && (app.is_new_conversation()
                    || (app.session.status == crate::SessionStatus::Idle
                        && !app.has_active_command()
                        && !app.is_compacting())),
            app.catalogs.clone(),
            crate::input::layout::text_width(
                crate::ui::input_bar_width(size.width, &app),
                app.config.user_input_padding as u16,
            ),
        )
    };
    if ui.input.search.is_none()
        && ui
            .config
            .key_mapping
            .resolve(ui.input.key_scope(idle), &key)
            == Some(Action::PreviewPasteFile)
    {
        return preview_paste_file(size, now, state, ui);
    }
    let defer_send = {
        let app = state.lock().unwrap();
        !(app.side_session_opening || app.side_session_failed)
            && (app.application_conversation
                || app.pending_backend.is_some()
                || app.awaiting_first_admission)
    };
    let scope = ui.input.key_scope(idle);
    let can_submit = match ui.config.key_mapping.resolve(scope, &key) {
        Some(Action::Send | Action::SendAsap | Action::SendAfterTurn) => true,
        Some(Action::Accept) => scope == Scope::MessageSuggest,
        _ => false,
    };
    let saved = (defer_send && can_submit).then(|| ui.input.clone());
    let model_hint = ui.input.model_hint(ui.config, &catalogs);
    let action = ui.input.handle_key_with_macros(
        &key,
        idle,
        &catalogs,
        input_width,
        model_hint,
        &ui.config.prompt_macros,
    );
    if let Some(saved) = saved {
        use super::InputAction;
        match action {
            InputAction::Send(prompt) | InputAction::SendAfterTurn(prompt) => {
                *ui.input = saved;
                let mut app = state.lock().unwrap();
                if app.awaiting_first_admission {
                    app.push_error_message("Wait for the first input to be acknowledged");
                } else if app.application_conversation
                    && prompt
                        .plain_text()
                        .is_some_and(|text| text.starts_with("//"))
                {
                    let target = super::model::prefixed_prompt(&app, &prompt);
                    match target {
                        Ok(Some(target))
                            if app.frontend == crate::FrontendKind::Pi
                                && app.session.session_id.is_some() =>
                        {
                            let mut record = crate::interaction::PendingPrompt::new(
                                super::model::stripped_prompt(&prompt),
                                crate::interaction::PromptDelivery::Asap,
                            );
                            record.macro_input = Some(prompt);
                            record.prompt_state.effort = target.reasoning_effort.clone();
                            record.prompt_state.model = Some(target);
                            app.first_record = Some(record);
                        }
                        Err(key) => {
                            let message = tr(ui.config.language, key);
                            app.push_error_message(message);
                        }
                        _ => app
                            .push_error_message("Temporary routes require an attached Pi binding"),
                    }
                } else if app.first_send.is_none()
                    && (!app.starting_backend
                        || (app.application_conversation
                            && app.frontend != crate::FrontendKind::Dsh))
                {
                    app.first_send = Some(prompt);
                }
                return Vec::new();
            }
            InputAction::Macro {
                ref entry,
                ref original,
                after_turn,
            } if runtime_command::temporary_route_compatible(&entry.prompt)
                || (entry.model.is_none()
                    && entry.effort.is_none()
                    && entry.prompt.starts_with("//")) =>
            {
                *ui.input = saved;
                let mut app = state.lock().unwrap();
                if app.application_conversation
                    && app.frontend == crate::FrontendKind::Pi
                    && app.session.session_id.is_some()
                {
                    let mut prompt = crate::PromptInput::text(entry.prompt.clone());
                    let target = if entry.prompt.starts_with("//") {
                        let target = super::model::prefixed_prompt(&app, &prompt)
                            .map(|model| crate::interaction::PromptState {
                                effort: model
                                    .as_ref()
                                    .and_then(|model| model.reasoning_effort.clone()),
                                model,
                            })
                            .map_err(|key| tr(ui.config.language, key));
                        prompt = super::model::stripped_prompt(&prompt);
                        target
                    } else {
                        runtime_command::macro_state(entry, ui.config, &catalogs.model_providers)
                    };
                    match target {
                        Ok(prompt_state) => {
                            let delivery = if after_turn || app.is_compacting() {
                                crate::interaction::PromptDelivery::AfterTurn
                            } else {
                                crate::interaction::PromptDelivery::Asap
                            };
                            let mut record =
                                crate::interaction::PendingPrompt::new(prompt, delivery);
                            record.macro_input = Some(original.clone());
                            record.prompt_state = prompt_state;
                            app.first_record = Some(record);
                        }
                        Err(error) => app.push_error_message(error),
                    }
                } else {
                    app.push_error_message("Native prompt macros require an attached Pi binding");
                }
                return Vec::new();
            }
            _ => {}
        }
    }
    if matches!(
        action,
        super::InputAction::Send(_)
            | super::InputAction::SendAfterTurn(_)
            | super::InputAction::Shell { .. }
    ) || matches!(&action, super::InputAction::Macro { entry, .. }
        if !entry.prompt.starts_with('/') || entry.prompt.starts_with("//"))
    {
        *ui.scroll = ScrollState::default();
        ui.mouse_selection.clear();
    }
    let mut outcome = super::input::apply_input_action(action, state, ui.queue);
    if let Some(prompt) = outcome.restore_prompt.take() {
        ui.input.restore_prompt(prompt);
    }
    if outcome.activate_reading {
        outcome.effects.extend(enter_reading(size, now, state, ui));
    }
    if let Some(pending) = outcome.command {
        let application = state.lock().unwrap().application_conversation;
        if runtime_command::command_mutates_backend(&pending.line, application) {
            let mut app = state.lock().unwrap();
            let blocked = if app.side_session_opening || app.side_session_failed {
                Some("This command requires a ready side session")
            } else if app.session.macro_execution.is_some() {
                Some("Wait for the prompt macro route to be restored")
            } else {
                None
            };
            if let Some(reason) = blocked {
                ui.input.restore_prompt(pending.original);
                app.push_error_message(reason);
                return outcome.effects;
            }
        }
        let command_name = pending
            .line
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .trim_start_matches('/');
        let is_builtin = crate::command_catalog::BUILTIN_COMMANDS
            .iter()
            .any(|command| command.name == command_name);
        let is_skill_injection = command_name.eq_ignore_ascii_case("skill")
            || command_name.split_once(':').is_some_and(|(prefix, skill)| {
                prefix.eq_ignore_ascii_case("skill") && !skill.is_empty()
            });
        if (is_builtin || is_skill_injection) && !pending.images.is_empty() {
            ui.input.restore_prompt(pending.original);
            ui.notice
                .show(tr(ui.config.language, "terminal.command_no_images"), now);
            return outcome.effects;
        }
        let macro_original = pending
            .original
            .plain_text()
            .is_some_and(|raw| crate::prompt_macros::valid_id(raw.trim_end_matches(' ')))
            .then(|| pending.original.clone());
        let admissions = state.lock().unwrap().pending_submissions.len();
        let command = runtime_command::handle_local_command(
            pending.line,
            LocalCommandContext {
                language: ui.config.language,
                input_page: ui.input_page,
                integrated_commands: &catalogs.integrated_commands,
                config: ui.config,
                themes: ui.themes,
                new_modes: &catalogs.new_modes,
                model_providers: &catalogs.model_providers,
                current_model: catalogs.current_model.as_ref(),
                input_paste_placeholder_chars: &mut ui.input.paste_placeholder_chars,
                input_history_limit: &mut ui.input.history_limit,
                theme: ui.theme,
                question_open: ui.question.is_some(),
                approval_open: ui.approval.is_some(),
                state,
            },
        );
        if let Some((_, original)) = state.lock().unwrap().btw_question.as_mut() {
            *original = pending.original.clone();
        }
        if let Some(record) = state.lock().unwrap().first_record.as_mut() {
            record.macro_input = Some(pending.original.clone());
        }
        if let Some(original) = macro_original {
            if !command.outbound.is_empty() && is_skill_injection {
                let mut app = state.lock().unwrap();
                if app.is_new_conversation() {
                    app.session.macro_draft_input = Some(original);
                } else if let Some(id) = app.pending_submissions.get(admissions).cloned() {
                    app.session.macro_admissions.push((id, original));
                }
            }
        }
        if command.starts_interruptible_command && !application {
            state.lock().unwrap().begin_command_execution();
        }
        if command.open_help {
            open_help(ui);
        }
        if is_skill_injection && !command.outbound.is_empty() {
            *ui.scroll = ScrollState::default();
            ui.mouse_selection.clear();
        }
        outcome
            .effects
            .extend(command.outbound.into_iter().map(|request| {
                let request = match request {
                    AgentRequest::Command { line, .. } => AgentRequest::Command {
                        line,
                        images: pending.images.clone(),
                    },
                    other => other,
                };
                agent_action(request)
            }));
        if let Some(prompt) = command.custom_prompt {
            outcome.effects.push(UiAction::SavePrompt(prompt));
        }
        if let Some(markdown) = command.copy_markdown {
            outcome.effects.push(UiAction::WriteClipboard(markdown));
        }
        if let Some(history_action) = command.history {
            let request = {
                let mut app = state.lock().unwrap();
                let identity = app
                    .session
                    .session_id
                    .clone()
                    .zip(app.session.session_cwd.clone())
                    .map(
                        |(session_id, cwd)| crate::execution_history::TraceIdentity {
                            frontend: match app.frontend {
                                crate::FrontendKind::Dsh => "e-dsh",
                                crate::FrontendKind::Pi => "e-pi",
                                crate::FrontendKind::Codex => "e-codex",
                                crate::FrontendKind::Antigravity => "e-antigravity",
                                crate::FrontendKind::Claude => "e-claude",
                                crate::FrontendKind::Cursor => "e-cursor",
                            }
                            .into(),
                            session_id,
                            cwd,
                        },
                    );
                identity.map(|identity| {
                    app.next_history_request_id = app.next_history_request_id.saturating_add(1);
                    let request_id = app.next_history_request_id;
                    let kind = match history_action {
                        crate::command_catalog::FixedSubcommandAction::HistoryShow => {
                            crate::execution_history::HistoryQueryKind::Longest50
                        }
                        crate::command_catalog::FixedSubcommandAction::HistoryPath => {
                            crate::execution_history::HistoryQueryKind::Path
                        }
                        crate::command_catalog::FixedSubcommandAction::HistoryCopy => {
                            crate::execution_history::HistoryQueryKind::Copy
                        }
                        crate::command_catalog::FixedSubcommandAction::HistoryCopy10 => {
                            crate::execution_history::HistoryQueryKind::CopyLongest10
                        }
                    };
                    if kind == crate::execution_history::HistoryQueryKind::Longest50 {
                        app.history_page = Some(crate::history_page::HistoryPage::loading(
                            request_id,
                            identity.session_id.clone(),
                            identity.cwd.clone(),
                        ));
                    }
                    crate::execution_history::HistoryQueryRequest {
                        request_id,
                        identity,
                        kind,
                        input_guard: (kind == crate::execution_history::HistoryQueryKind::Path)
                            .then(|| crate::execution_history::HistoryInputGuard {
                                text: ui.input.buf.clone(),
                                cursor: ui.input.cursor,
                            }),
                        after_offset: 0,
                        watermark: None,
                    }
                })
            };
            if let Some(request) = request {
                ui.mouse_selection.clear();
                outcome.effects.push(UiAction::QueryHistory(request));
            } else {
                state.lock().unwrap().push_error_message(crate::i18n::tr(
                    ui.config.language,
                    "command.history.unavailable",
                ));
            }
        }
        if command.activate_reading {
            outcome.effects.extend(enter_reading(size, now, state, ui));
        }
        if command.new_conversation {
            *ui.scroll = ScrollState::default();
            *ui.input_page = None;
            ui.mouse_selection.clear();
        }
        if command.restore_input {
            ui.input.restore_prompt(pending.original);
        }
        if command.config_changed {
            super::effect::sync_live_config(ui.config, state, ui.input, ui.theme);
            outcome
                .effects
                .push(UiAction::PersistConfig(ui.config.clone()));
        }
        if command.reload_config {
            outcome.effects.push(UiAction::ReloadConfig);
        }
        if command.quit {
            outcome.effects.push(UiAction::Quit);
        }
    }
    outcome.effects.extend(state.lock().unwrap().take_actions());
    outcome.effects
}
