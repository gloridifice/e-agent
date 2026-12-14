use super::*;
use crate::desktop::Chat;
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

fn scroll(handle: &ScrollHandle, action: AppKey) {
    let mut offset = handle.offset();
    let step = handle.bounds().size.height * 0.9;
    let bottom = -handle.max_offset().y;
    offset.y = match action {
        AppKey::MoveStart => px(0.),
        AppKey::MoveEnd => bottom,
        AppKey::PageUp => offset.y + step,
        _ => offset.y - step,
    }
    .clamp(bottom, px(0.));
    handle.set_offset(offset);
}

impl Chat {
    fn navigate(&mut self, action: AppKey) {
        self.manual_scroll = true;
        self.flight = None;
        self.return_to_bottom = None;
        if let Some(list) = &self.list {
            let step = list.viewport_bounds().size.height * 0.9;
            match action {
                AppKey::MoveStart => list.scroll_to(ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                }),
                AppKey::MoveEnd => list.set_follow_mode(FollowMode::Tail),
                AppKey::PageUp => {
                    let distance = if list.is_following_tail() {
                        step + list.viewport_bounds().size.height
                    } else {
                        step
                    };
                    list.scroll_by(-distance);
                }
                _ if self.bottom_gap() <= f32::from(step) => list.set_follow_mode(FollowMode::Tail),
                _ => list.scroll_by(step),
            }
        } else {
            scroll(&self.scroll, action);
        }
    }
}

impl Desktop {
    pub(crate) fn refresh_key_hints(&mut self) {
        for chat in self.chats.values_mut().filter(|c| c.editor.is_some()) {
            chat.composer_hint = self
                .shortcuts
                .composer_hint(chat.status == Status::Working)
                .into();
        }
    }

    pub(crate) fn shortcut_key(&mut self, event: &KeystrokeEvent, w: &mut Window, cx: &mut Cx) {
        // Interceptors have no is_held bit. Keep the latch through changes of input owner.
        if event.keystroke.key != "space" && self.voice.space_pending() {
            self.voice_space_up(w, cx);
        }
        if event.keystroke.key == "escape" && self.voice.active().is_some() {
            self.cancel_voice();
            w.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let held = !self.pressed.insert(event.keystroke.key.clone());
        if self.route_key(event, held, w, cx) {
            w.prevent_default();
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn route_key(
        &mut self,
        event: &KeystrokeEvent,
        held: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        use AppKey::*;
        let stroke = &event.keystroke;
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
        if event.input_preference == InputPreference::CharacterInput
            || self.viewer.is_some()
            || self.active_menu().is_some()
        {
            return false;
        }
        let k = self.current;
        let editor = self
            .chats
            .get(&k)
            .and_then(|chat| chat.editor.as_ref())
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
        if let Some(handled) = self.completion_key(event, held, w, cx)
            && (handled || self.shortcuts.active.resolve(Scope::Message, &key) != Some(NewLine))
        {
            return handled || key.code == KeyCode::Enter;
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
        if editor.is_none() && !self.focus.is_focused(w) {
            return false;
        }
        if escape {
            if held {
                return true;
            }
            if let Some(chat) = self.chats.get_mut(&k)
                && chat.full
            {
                chat.full = false;
                return true;
            }
            if let Some(id) = self.layout.maximized() {
                self.layout.toggle_max(id);
                return true;
            }
        }
        let chat = self.chats.get(&k);
        let working = chat.is_some_and(|chat| chat.status == Status::Working);
        let scope = if working {
            Scope::MessageWorking
        } else {
            Scope::MessageIdle
        };
        let Some(action) = self
            .shortcuts
            .active
            .resolve_stack(&[scope, Scope::Global], &key)
        else {
            // Enter variants belong to the application, even after removal/rebinding.
            return editor.is_some() && key.code == KeyCode::Enter;
        };
        if held && !action.repeatable() {
            return true;
        }
        if chat.is_some_and(|c| c.decision.is_some() || c.status == Status::Blocked)
            && !matches!(action, PrintHelp | PageUp | PageDown | MoveStart | MoveEnd)
        {
            return false;
        }
        match action {
            NewConversation => self.execute(Op::New, w, cx),
            CloseTab if k != 0 => self.execute(Op::Close(k), w, cx),
            Search => self.execute(Op::Search, w, cx),
            ToggleVoice if chat.is_some() => self.toggle_voice(k, false, w, cx),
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
            ChooseModel if chat.is_some() => self.open_picker(Menu::Models(k), w, cx),
            ChooseEffort if chat.is_some_and(|c| c.route().model.is_some()) => {
                self.open_picker(Menu::Effort(k), w, cx)
            }
            Send | SendAsap | SendAfterTurn if editor.is_some() => {
                let delivery = if action == SendAfterTurn && working {
                    PromptDelivery::AfterTurn
                } else {
                    PromptDelivery::Asap
                };
                self.send(k, delivery, w, cx);
            }
            NewLine if let Some(editor) = editor => {
                editor.update(cx, |e, cx| e.replace("\n", w, cx))
            }
            CancelOrInterrupt
                if chat.is_some_and(|c| {
                    working && c.connected && c.controller && c.pending.is_none()
                }) =>
            {
                self.dispatch(Command::Interrupt(k));
            }
            PageUp | PageDown | MoveStart | MoveEnd => {
                if editor.as_ref().is_some_and(|editor| {
                    let e = editor.read(cx);
                    !e.selected_range().is_empty()
                        || e.value().contains('\n')
                        || e.line_height()
                            .is_some_and(|h| e.content_height_f64() > f64::from(f32::from(h)) * 1.5)
                }) {
                    return false;
                }
                if k == 0 {
                    scroll(&self.project_scroll, action);
                } else if let Some(chat) = self.chats.get_mut(&k) {
                    if chat.full
                        || (!chat.prefs.hidden
                            && !chat.auto_hidden
                            && (chat.prefs.selected.is_some() || chat.show_empty)
                            && (chat.last_width < CHAT_MIN + PREVIEW_MIN
                                || (editor.is_none() && self.preview_focus == Some(k))))
                    {
                        scroll(&chat.detail, action);
                    } else {
                        chat.navigate(action);
                    }
                }
            }
            _ => return false,
        }
        true
    }
}
