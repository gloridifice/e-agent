use super::*;
use e_frontend::key_mapping::{
    Action as AppKey, Chord, KeyCode, KeyModifiers as Mods, Platform, Scope,
};
use e_runtime::prompt_queue::PromptDelivery;

fn chord(key: &Keystroke) -> Option<Chord> {
    let m = key.modifiers;
    if m.function {
        return None;
    }
    let name = match key.key.as_str() {
        "escape" => "esc",
        "-" => "minus",
        other => other,
    };
    let mut result = Chord::parse(name, Platform::current()).ok()?;
    for (enabled, flag) in [
        (m.control, Mods::CONTROL),
        (m.alt, Mods::ALT),
        (m.shift, Mods::SHIFT),
        (m.platform, Mods::SUPER),
    ] {
        if enabled {
            result.modifiers.insert(flag);
        }
    }
    Some(result)
}

impl Desktop {
    pub(crate) fn refresh_key_hints(&mut self) {
        for chat in self
            .chats
            .values_mut()
            .filter(|c| c.composer.editor.is_some())
        {
            chat.composer.composer_hint = self
                .shortcuts
                .composer_hint(chat.session.status == Status::Working)
                .into();
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(in crate::ui) fn composing(&self, w: &mut Window, cx: &mut Cx) -> bool {
        use component::{WindowExt as _, input::AnyInputState};
        match w.focused_input(cx) {
            Some(AnyInputState::Input(field)) => {
                field.update(cx, |e, cx| e.marked_text_range(w, cx).is_some())
            }
            Some(AnyInputState::Textarea(field)) => {
                field.update(cx, |e, cx| e.marked_text_range(w, cx).is_some())
            }
            _ => self
                .focused_terminal(w, cx)
                .and_then(|key| self.panels[&key].as_terminal())
                .is_some_and(|tab| tab.composing(cx)),
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn option_key(
        &mut self,
        stroke: Keystroke,
        held: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        if self.devices.open() || self.composing(w, cx) {
            return false;
        }
        let Some(key) = chord(&stroke) else {
            return false;
        };
        let scope = self.message_scope();
        if self.shortcuts.capture.is_none()
            && self
                .shortcuts
                .active
                .resolve_stack(&[scope, Scope::Global], &key)
                .is_none()
        {
            return false;
        }
        let handled = self.route_key(&stroke, InputPreference::KeyBindings, held, w, cx);
        if handled {
            cx.notify();
        }
        handled
    }

    fn message_scope(&self) -> Scope {
        if self
            .chats
            .get(&self.current)
            .is_some_and(|chat| chat.session.status == Status::Working)
        {
            Scope::MessageWorking
        } else {
            Scope::MessageIdle
        }
    }

    pub(crate) fn shortcut_key(&mut self, event: &KeystrokeEvent, w: &mut Window, cx: &mut Cx) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.composing(w, cx) {
            return;
        }
        if self.devices.open() {
            return self.device_key(event, w, cx);
        }
        if event.keystroke.key == "escape" && self.navigation.take().is_some() {
            self.pressed.insert(event.keystroke.key.clone());
            if let Some(id) = self.reveal_navigation_tab(self.current) {
                self.scroll_to_tab(id, self.current);
            }
            w.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        // Interceptors have no is_held bit. Keep the latch through changes of input owner.
        if event.keystroke.key != "space" && self.voice.space_pending() {
            self.voice_space_up(w, cx);
        }
        let latch = if cfg!(target_os = "macos") && event.keystroke.modifiers.platform {
            format!("cmd-{}", event.keystroke.key)
        } else {
            event.keystroke.key.clone()
        };
        let held = !self.pressed.insert(latch);
        if (self.menu.is_none()
            && self.context_menu.is_none()
            && self.viewer.is_none()
            && event.input_preference != InputPreference::CharacterInput
            && self.citation_key(&event.keystroke, held, w, cx))
            || self.route_key(&event.keystroke, event.input_preference, held, w, cx)
        {
            cx.notify();
        } else if self.active_menu().is_none()
            && self.viewer.is_none()
            && self.drag.is_none()
            && self
                .focused_terminal(w, cx)
                .and_then(|key| self.panels[&key].as_terminal())
                .is_some_and(|tab| tab.key(event, cx))
        {
            self.pressed.remove(&event.keystroke.key);
        } else {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    fn route_key(
        &mut self,
        stroke: &Keystroke,
        preference: InputPreference,
        held: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        use AppKey::*;
        let navigation = self
            .chats
            .get_mut(&self.current)
            .map(|chat| std::mem::take(&mut chat.composer.input_history.navigation));
        if self.active_menu() == Some(Menu::Settings)
            && self.menu_index == 3
            && let Some(capture) = self.shortcuts.capture
        {
            if !held
                && !matches!(
                    stroke.key.as_str(),
                    "control" | "alt" | "shift" | "platform" | "function"
                )
            {
                let result = chord(stroke)
                    .ok_or_else(|| anyhow::anyhow!(tr("不支持该按键", "Unsupported key")))
                    .and_then(|key| self.shortcuts.record(capture, key));
                self.shortcuts.capture = None;
                self.shortcuts.error = result.err().map(|e| e.to_string());
            }
            return true;
        }
        if preference == InputPreference::CharacterInput
            || self.viewer.is_some()
            || self.active_menu().is_some()
        {
            return false;
        }
        let k = self.current;
        let terminal = self.focused_terminal(w, cx);
        if terminal
            .and_then(|key| self.panels[&key].as_terminal())
            .is_some_and(|tab| tab.composing(cx))
        {
            return false;
        }
        let editor = self
            .chats
            .get(&k)
            .and_then(|chat| chat.input_editor())
            .filter(|editor| editor.read(cx).focus_handle(cx).is_focused(w))
            .cloned();
        if let Some(editor) = &editor
            && editor.update(cx, |e, cx| e.marked_text_range(w, cx).is_some())
        {
            return false;
        }
        let Some(key) = chord(stroke) else {
            return false;
        };
        let escape = key.code == KeyCode::Esc && key.modifiers.is_empty();
        if self.drag.is_some() {
            if escape && !held {
                self.cancel();
            }
            return escape;
        }
        if k != 0 && self.shortcuts.active.resolve(Scope::Global, &key) == Some(CloseTab) {
            if !held {
                self.close_shortcut(k, w, cx);
            }
            return true;
        }
        if self.voice.active(k) && terminal.is_none() {
            if escape {
                if !held {
                    self.cancel_voice(k);
                }
                return true;
            }
            if self.shortcuts.active.resolve(Scope::Global, &key) == Some(ToggleVoice) {
                if !held {
                    self.toggle_voice(k, false, w, cx);
                }
                return true;
            }
        }
        if terminal.is_none()
            && let Some(chat) = self.chats.get(&k)
            && let Some((
                nonce,
                review @ (crate::port::DecisionReview::Standard(_)
                | crate::port::DecisionReview::Recovery(_)),
            )) = &chat.session.decision
        {
            if matches!(review, crate::port::DecisionReview::Recovery(_)) {
                let proceed = key.code == KeyCode::Enter && key.modifiers == Mods::SHIFT;
                if proceed
                    || (key.modifiers.is_empty()
                        && matches!(key.code, KeyCode::Esc | KeyCode::Enter))
                {
                    if !held {
                        self.dispatch(Command::Decide(k, *nonce, proceed));
                    }
                    return true;
                }
            }
            let scroll = &chat.session.review_scroll;
            if key.modifiers.is_empty() && matches!(key.code, KeyCode::Up | KeyCode::Down) {
                let mut offset = scroll.offset();
                let step = if key.code == KeyCode::Up { 24. } else { -24. };
                offset.y = (offset.y + px(step)).clamp(-scroll.max_offset().y, px(0.));
                scroll.set_offset(offset);
                return true;
            }
            match self
                .shortcuts
                .active
                .resolve_stack(&[Scope::MessageIdle, Scope::Global], &key)
            {
                Some(action @ (PageUp | PageDown | MoveStart | MoveEnd)) => {
                    self.navigate_page(PageTarget::Decision(k, *nonce), action, cx);
                    return true;
                }
                Some(PrintHelp | PreviousSession | NextSession | PreviousTab | NextTab) => (),
                _ => return true,
            }
        }
        if terminal.is_none()
            && key.modifiers.is_empty()
            && matches!(key.code, KeyCode::Esc | KeyCode::Enter)
            && let Some(chat) = self.chats.get(&k)
            && chat.session.controller
            && let Some((nonce, crate::port::DecisionReview::WorkspaceTrust { .. })) =
                &chat.session.decision
        {
            if !held {
                self.dispatch(Command::Decide(k, *nonce, false));
            }
            return true;
        }
        if terminal.is_none()
            && key.modifiers.is_empty()
            && self.context_menu.is_none()
            && self.question_key(&stroke.key, held, w, cx)
        {
            return true;
        }
        if editor.is_some() && stroke.key == "c" && key.modifiers == Mods::CONTROL {
            return self.clear_composer(k, held, w, cx);
        }
        #[cfg(target_os = "macos")]
        if editor.is_some()
            && key.modifiers == Mods::ALT
            && matches!(key.code, KeyCode::Left | KeyCode::Right)
        {
            return false;
        }
        if editor.is_some() && self.completion_key(&key, held, w, cx) {
            return true;
        }
        if editor.is_some()
            && key.modifiers.is_empty()
            && matches!(key.code, KeyCode::Up | KeyCode::Down)
        {
            self.chats
                .get_mut(&k)
                .unwrap()
                .composer
                .input_history
                .navigation = navigation.unwrap_or_default();
            return self.history_key(k, key.code == KeyCode::Up, held, w, cx);
        }
        let global = self.shortcuts.active.resolve(Scope::Global, &key);
        let terminal_place = match global {
            Some(NewTerminal) => self.panel_target().map(PanelPlace::Conversation),
            Some(NewDockTerminal) => Some(PanelPlace::Dock),
            _ => None,
        };
        if let Some(place) = terminal_place {
            if !held {
                self.new_terminal(place, w, cx);
            }
            return true;
        }
        if self.search.read(cx).focus_handle(cx).is_focused(w) {
            if escape
                && !held
                && !self
                    .search
                    .update(cx, |field, cx| field.marked_text_range(w, cx).is_some())
            {
                self.search
                    .update(cx, |field, cx| field.set_value("", w, cx));
                w.focus(&self.focus, cx);
                return true;
            }
            return false;
        }
        let child_focus = editor.is_none() && terminal.is_none() && !self.focus.is_focused(w);
        if escape && !child_focus && terminal.is_none() {
            if held {
                return true;
            }
            if let Some(chat) = self.chats.get_mut(&k)
                && chat.panels.full
            {
                chat.panels.full = false;
                return true;
            }
            if let Some(id) = self.layout.maximized() {
                self.layout.toggle_max(id);
                return true;
            }
        }
        let chat = self.chats.get(&k);
        let scope = self.message_scope();
        let working = scope == Scope::MessageWorking;
        let action = if terminal.is_some() {
            global
        } else {
            self.shortcuts
                .active
                .resolve_stack(&[scope, Scope::Global], &key)
        };
        let Some(action) = action else {
            // Enter variants belong to the application, even after removal/rebinding.
            return editor.is_some() && key.code == KeyCode::Enter;
        };
        if child_focus {
            if !matches!(action, PageUp | PageDown | MoveStart | MoveEnd) || chat.is_none() {
                return false;
            }
            // Selectable Markdown owns a child focus handle that can scroll out of the list.
            let contexts = w.context_stack();
            if contexts.iter().any(|c| c.contains("Preview")) {
                self.preview_focus = Some(k);
            } else if contexts.iter().any(|c| c.contains("Transcript")) {
                self.preview_focus = None;
            } else if w.focused(cx).is_some() {
                return false;
            }
            w.focus(&self.focus, cx);
        }
        if held && !action.repeatable() {
            return true;
        }
        match action {
            PreviousSession | NextSession | PreviousTab | NextTab => {
                self.step_conversation(action, w, cx);
                return true;
            }
            _ => self.navigation = None,
        }
        if chat.is_some_and(|c| c.blocks_shortcuts())
            && !matches!(action, PrintHelp | PageUp | PageDown | MoveStart | MoveEnd)
            && !(action == NewLine
                && chat.is_some_and(|c| c.has_questions() && c.session.decision.is_none()))
        {
            return false;
        }
        match action {
            NewConversation => self.execute(Op::New, w, cx),
            CloseTab if k != 0 => self.close_shortcut(k, w, cx),
            Search => self.execute(Op::Search, w, cx),
            ToggleVoice if chat.is_some() && terminal.is_none() => {
                self.toggle_voice(k, false, w, cx)
            }
            ToggleSidebar => self.execute(Op::Side, w, cx),
            TogglePreview if chat.is_some() => self.execute(Op::Preview(k), w, cx),
            OpenSettings => self.popup(Menu::Settings, w, cx),
            PrintHelp => self.popup_at(Menu::Help, point(px(12.), px(self.viewport.y)), w, cx),
            ZoomIn | ZoomOut | ResetZoom => self.zoom(
                match action {
                    ZoomIn => 1,
                    ZoomOut => -1,
                    _ => 0,
                },
                cx,
            ),
            Previous | Next => {
                let i = if action == Previous {
                    self.position.saturating_sub(1)
                } else {
                    self.position + 1
                };
                if let Some(&target) = self.history.get(i) {
                    self.position = i;
                    self.activate(target, None, w, cx);
                }
            }
            ChooseModel if chat.is_some() && terminal.is_none() => {
                self.open_picker(Menu::Models(k), w, cx)
            }
            ChooseEffort
                if terminal.is_none() && chat.is_some_and(|c| c.route().model.is_some()) =>
            {
                self.open_picker(Menu::Effort(k), w, cx)
            }
            Send | SendAsap | SendAfterTurn if editor.is_some() => {
                let delivery = if action == SendAfterTurn && working {
                    PromptDelivery::AfterTurn
                } else {
                    PromptDelivery::Asap
                };
                self.dismiss_completion(k, cx);
                self.send(k, delivery, w, cx);
            }
            NewLine if let Some(editor) = editor => {
                editor.update(cx, |e, cx| e.replace("\n", w, cx))
            }
            CancelOrInterrupt if terminal.is_none() && chat.is_some_and(|c| c.can_interrupt()) => {
                self.dispatch(Command::Interrupt(k));
            }
            PageUp | PageDown | MoveStart | MoveEnd if terminal.is_none() => {
                if editor.as_ref().is_some_and(|editor| {
                    let e = editor.read(cx);
                    let value = e.value();
                    !e.selected_range().is_empty()
                        || value.contains('\n')
                        || (!value.is_empty()
                            && e.line_height().is_some_and(|h| {
                                e.content_height_f64() > f64::from(f32::from(h)) * 1.5
                            }))
                }) {
                    return false;
                }
                let target = if k == 0 {
                    PageTarget::Projects
                } else if let Some(chat) = self.chats.get(&k) {
                    if chat.pages_preview(editor.is_none() && self.preview_focus == Some(k)) {
                        PageTarget::Preview(k, chat.preview.selected)
                    } else {
                        PageTarget::Transcript(k)
                    }
                } else {
                    return false;
                };
                self.navigate_page(target, action, cx);
            }
            _ => return false,
        }
        true
    }
}
