use super::*;
use crate::{
    attachments::Draft,
    desktop::{Chat, Takeover},
};
use e_frontend::composer::HistoryNavigation;
use std::{collections::VecDeque, ops::Range};
use yummy_gpui::kit::component::input::{InputContent, TextDecoration, TextareaState};

pub(crate) fn token_editor(w: &mut Window, cx: &mut Context<TextareaState>) -> TextareaState {
    // gpui-base 0.11 indexes undecorated IME runs from byte zero even after scrolling.
    // A neutral span makes it clip runs to the visible lines before shaping inline tokens.
    cx.observe_self(|field, cx| {
        if field.tokens().is_empty() {
            if !field.decorations().is_empty() {
                field.set_decorations(Vec::new(), cx);
            }
        } else {
            let range = 0..field.text().len();
            if !matches!(field.decorations(), [span] if span.range == range) {
                field.set_decorations(vec![TextDecoration::new(range, Default::default())], cx);
            }
        }
    })
    .detach();
    TextareaState::new(w, cx)
}

pub(crate) mod activity;

#[derive(Clone)]
pub(super) struct Snapshot {
    pub content: InputContent,
    pub selection: Range<usize>,
    pub attachments: Draft,
}

impl Snapshot {
    pub(super) fn capture(editor: &TextareaState, attachments: &Draft) -> Self {
        let mut attachments = attachments.clone();
        attachments.hover = None;
        Self {
            content: editor.content(),
            selection: editor.selected_range(),
            attachments,
        }
    }

    pub(super) fn restore(self, chat: &mut Chat, w: &mut Window, cx: &mut Cx) {
        chat.composer.attachments = self.attachments;
        if let Some(editor) = &chat.composer.editor {
            editor.update(cx, |field, cx| {
                field.set_value(self.content, w, cx);
                field.set_selected_range(self.selection, cx);
            });
        }
    }
}

#[derive(Default)]
pub(crate) struct InputHistory {
    entries: VecDeque<Snapshot>,
    draft: Option<(usize, Snapshot)>,
    pub navigation: HistoryNavigation,
}

impl InputHistory {
    pub(super) fn snapshots(&mut self) -> impl Iterator<Item = &mut Snapshot> {
        self.entries
            .iter_mut()
            .chain(self.draft.iter_mut().map(|(_, draft)| draft))
    }

    pub(crate) fn record(&mut self, editor: &TextareaState, attachments: &Draft) {
        const LIMIT: usize = 1000;
        if self.entries.len() == LIMIT {
            self.entries.pop_front();
        }
        let mut entry = Snapshot::capture(editor, attachments);
        entry.selection = editor.cursor()..editor.cursor();
        self.entries.push_back(entry);
        if attachments
            .files
            .values()
            .flatten()
            .any(|file| file.clipboard.is_some())
        {
            let mut budget = 32 * 1024 * 1024_u64;
            let keep = self
                .entries
                .iter()
                .rev()
                .take_while(|entry| {
                    let size = entry
                        .attachments
                        .files
                        .values()
                        .flatten()
                        .filter(|file| file.clipboard.is_some())
                        .map(|file| file.bytes)
                        .sum();
                    let Some(left) = budget.checked_sub(size) else {
                        return false;
                    };
                    budget = left;
                    true
                })
                .count();
            self.entries.drain(..self.entries.len() - keep);
        }
        self.draft = None;
        self.navigation = Default::default();
    }

    fn step(&mut self, up: bool, field: &TextareaState, attachments: &Draft) -> Option<Snapshot> {
        let index = self.draft.as_ref().map_or(self.entries.len(), |(i, _)| *i);
        if up && index == 0 {
            return None;
        }
        if !up && index + 1 >= self.entries.len() {
            self.navigation = Default::default();
            return self.draft.take().map(|(_, draft)| draft);
        }
        let next = if up { index - 1 } else { index + 1 };
        self.draft
            .get_or_insert_with(|| (next, Snapshot::capture(field, attachments)))
            .0 = next;
        Some(self.entries[next].clone())
    }
}

impl Chat {
    pub(crate) fn restore_unsent(&mut self, text: &str, w: &mut Window, cx: &mut Cx) {
        if self.composer.pending.is_none()
            && self.composer.attachments.files.is_empty()
            && self
                .composer
                .editor
                .as_ref()
                .is_some_and(|e| e.read(cx).value().is_empty())
            && let Some(sent) = self.composer.input_history.entries.back()
            && super::citations::submitted(&sent.content, &self.session.info.id)
                .and_then(|body| sent.attachments.message(&body))
                .as_deref()
                == Some(text)
        {
            sent.clone().restore(self, w, cx);
        }
    }
}

impl Desktop {
    pub(super) fn take_control(&mut self, k: Key, w: &mut Window, cx: &mut Cx) {
        let Some(chat) = self.chats.get(&k) else {
            return;
        };
        if chat.session.observing()
            && !matches!(chat.session.takeover, Takeover::Pending)
            && self.dispatch(Command::TakeControl(k))
        {
            self.chats.get_mut(&k).unwrap().session.takeover = Takeover::Pending;
            w.focus(&self.focus, cx);
        }
    }

    pub(crate) fn update_control(&mut self, k: Key, controller: bool, w: &mut Window, cx: &mut Cx) {
        let Some(chat) = self.chats.get_mut(&k) else {
            return;
        };
        if !controller {
            chat.session.assignment_input = None;
        }
        chat.session.controller = controller;
        let previous = std::mem::take(&mut chat.session.takeover);
        if chat.session.observing() {
            if chat
                .composer
                .editor
                .as_ref()
                .is_some_and(|e| e.read(cx).focus_handle(cx).is_focused(w))
            {
                w.focus(&self.focus, cx);
            }
            if self.menu.and_then(|(menu, _)| menu.picker_key()) == Some(k) {
                self.menu = None;
            }
            self.dismiss_completion(k, cx);
            self.voice.leave_chat(k);
            self.cancel_voice(k);
        } else if controller
            && matches!(previous, Takeover::Pending)
            && self.current == k
            && self.focus.is_focused(w)
            && self.active_menu().is_none()
            && self.viewer.is_none()
            && self.preview_focus.is_none()
        {
            self.focus_active_surface(w, cx);
        }
    }

    pub(super) fn clear_composer(
        &mut self,
        k: Key,
        held: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        if base::TextSelection::has_selection(w, cx) {
            return false;
        }
        let chat = self.chats.get_mut(&k).unwrap();
        let editor = chat.composer.editor.as_ref().unwrap();
        let field = editor.read(cx);
        if !field.selected_range().is_empty() || !field.is_editable() {
            return false;
        }
        if !held && (!field.value().is_empty() || !chat.composer.attachments.files.is_empty()) {
            chat.composer
                .input_history
                .record(field, &chat.composer.attachments);
            chat.composer.attachments = Default::default();
            editor.update(cx, |field, cx| field.set_value("", w, cx));
            self.dismiss_completion(k, cx);
        }
        true
    }

    pub(super) fn history_key(
        &mut self,
        k: Key,
        up: bool,
        held: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let chat = self.chats.get_mut(&k).unwrap();
        let field = chat.composer.editor.as_ref().unwrap().read(cx);
        let history = &mut chat.composer.input_history;
        if !field.is_editable() || !field.selected_range().is_empty() || history.entries.is_empty()
        {
            history.navigation = Default::default();
            return false;
        }
        let len = field.value().len();
        if !history.navigation.browsing() {
            let edge = if up { 0 } else { len };
            let cursor = field.cursor();
            // Use the textarea's own shaped lines, not logical newlines or estimated widths.
            if cursor != edge
                && !field
                    .range_to_bounds(&(cursor..cursor))
                    .zip(field.range_to_bounds(&(edge..edge)))
                    .is_some_and(|(a, b)| a.origin.y == b.origin.y)
            {
                history.navigation = Default::default();
                return false;
            }
        }
        if history.navigation.step(
            up,
            len == 0 && chat.composer.attachments.files.is_empty(),
            held,
        ) && let Some(snapshot) = history.step(up, field, &chat.composer.attachments)
        {
            snapshot.restore(chat, w, cx);
            self.dismiss_completion(k, cx);
        }
        true
    }
}
