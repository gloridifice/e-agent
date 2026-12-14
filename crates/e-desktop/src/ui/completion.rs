use super::*;
use crate::port::{Directory, Suggestion};
use std::{path::PathBuf, sync::Arc};
use yummy_gpui::{
    OptionsPopup, PopupOption,
    kit::component::input::{InlineToken, TextareaState},
};

mod paths;
mod query;
#[cfg(test)]
mod tests;
use query::{Kind, Query};

pub(crate) struct Completion {
    active: Option<Session>,
    serial: u64,
    requests: async_channel::Sender<paths::Request>,
    _keys: Subscription,
}

struct Session {
    key: Key,
    editor: EntityId,
    cwd: PathBuf,
    directory: Option<Arc<Directory>>,
    query: Query,
    rows: Vec<Suggestion>,
    selected: usize,
    pending: bool,
    opened: Instant,
}

impl Completion {
    pub(crate) fn new(cx: &mut Cx) -> Self {
        let (requests, jobs) = async_channel::bounded::<paths::Request>(1);
        let (results, replies) = async_channel::bounded(1);
        cx.background_spawn(async move {
            let mut index = paths::Index::default();
            while let Ok(request) = jobs.recv().await {
                let rows = index.search(&request);
                if results.force_send((request.id, rows)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |view, cx| {
            while let Ok((id, rows)) = replies.recv().await {
                if view
                    .update(cx, |s, cx| {
                        if id == s.completion.serial
                            && let Some(session) = &mut s.completion.active
                        {
                            session.rows = rows;
                            session.pending = false;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        // GPUI resolves bound textarea actions before capture_key_down.
        let listener = cx.listener(Desktop::completion_key);
        Self {
            active: None,
            serial: 0,
            requests,
            _keys: cx.intercept_keystrokes(listener),
        }
    }
}

fn query_at(editor: &TextareaState) -> Option<Query> {
    if !editor.selected_range().is_empty() {
        return None;
    }
    let query = Query::parse(&editor.value(), editor.cursor())?;
    if editor.tokens().iter().any(|token| {
        let span = token.range();
        span.start < query.range.end && span.end > query.range.start
    }) {
        return None;
    }
    Some(query)
}

fn composing(editor: &Entity<TextareaState>, w: &mut Window, cx: &mut Cx) -> bool {
    editor.update(cx, |state, cx| state.marked_text_range(w, cx).is_some())
}

impl Desktop {
    pub(crate) fn composer_enter(
        &mut self,
        key: Key,
        editor: &Entity<TextareaState>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if composing(editor, w, cx) {
            return;
        }
        if let Some(session) = self
            .completion
            .active
            .as_ref()
            .filter(|s| s.editor == editor.entity_id())
        {
            if session.pending {
                return;
            }
            if !session.rows.is_empty() {
                self.accept_completion(session.selected, w, cx);
                return;
            }
        }
        self.send(key, w, cx);
    }

    pub(crate) fn dismiss_completion(&mut self, key: Key, cx: &mut Cx) {
        if self
            .completion
            .active
            .as_ref()
            .is_some_and(|s| s.key == key)
        {
            self.completion.active = None;
            cx.notify();
        }
    }

    pub(crate) fn refresh_completion(
        &mut self,
        key: Key,
        editor: &Entity<TextareaState>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(chat) = self.chats.get(&key) else {
            return;
        };
        if chat.editor.as_ref() != Some(editor) || !editor.read(cx).focus_handle(cx).is_focused(w) {
            return;
        }
        let Some(query) = query_at(editor.read(cx)).filter(|_| !composing(editor, w, cx)) else {
            self.dismiss_completion(key, cx);
            return;
        };
        let cwd = chat.info.cwd.clone();
        let active = self.completion.active.as_ref();
        if active
            .is_some_and(|s| s.editor == editor.entity_id() && s.query == query && s.cwd == cwd)
        {
            return;
        }
        self.completion.serial += 1;
        let pending = query.kind == Kind::Path;
        if pending {
            let _ = self.completion.requests.force_send(paths::Request {
                id: self.completion.serial,
                cwd: cwd.clone(),
                needle: query.needle.clone(),
            });
        }
        let rows = if pending {
            vec![]
        } else {
            query.commands(self.suggestions(key))
        };
        self.completion.active = Some(Session {
            key,
            editor: editor.entity_id(),
            cwd,
            directory: chat.directory.clone(),
            query,
            rows,
            selected: 0,
            pending,
            opened: active
                .filter(|s| s.key == key)
                .map_or_else(Instant::now, |s| s.opened),
        });
        cx.notify();
    }

    fn completion_editor(&self, w: &Window, cx: &Cx) -> Option<Entity<TextareaState>> {
        let session = self.completion.active.as_ref()?;
        if self.drag.is_some() || self.menu.is_some() || self.current != session.key {
            return None;
        }
        let chat = self.chats.get(&session.key)?;
        let editor = chat.editor.as_ref()?;
        (chat.info.cwd == session.cwd
            && editor.entity_id() == session.editor
            && editor.read(cx).focus_handle(cx).is_focused(w))
        .then(|| editor.clone())
    }

    fn completion_key(&mut self, event: &KeystrokeEvent, w: &mut Window, cx: &mut Cx) {
        let key = event.keystroke.key.as_str();
        if event.keystroke.modifiers != Modifiers::default()
            || !matches!(key, "up" | "down" | "escape" | "enter" | "tab")
        {
            return;
        }
        let Some(editor) = self.completion_editor(w, cx) else {
            return;
        };
        let session = self.completion.active.as_mut().unwrap();
        let count = session.rows.len();
        if (count == 0 && !session.pending) || composing(&editor, w, cx) {
            return;
        }
        match key {
            "escape" => self.completion.active = None,
            "up" if count > 0 => session.selected = (session.selected + count - 1) % count,
            "down" if count > 0 => session.selected = (session.selected + 1) % count,
            "tab" | "enter" if count > 0 => {
                let index = session.selected;
                self.accept_completion(index, w, cx);
            }
            _ => {}
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    fn accept_completion(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let Some(editor) = self.completion_editor(w, cx) else {
            return;
        };
        let session = self.completion.active.take().unwrap();
        let query = session.query;
        let Some(row) = session.rows.get(index) else {
            return;
        };
        editor.update(cx, |state, cx| {
            if state.marked_text_range(w, cx).is_some() || query_at(state).as_ref() != Some(&query)
            {
                return;
            }
            let edit = query.replacement(row, &state.value());
            if let Some(label) = edit.label {
                let token = InlineToken::new(row.value.clone(), edit.value).with_label(label);
                if state
                    .replace_range_with_token(query.range, token, w, cx)
                    .is_err()
                {
                    return;
                }
            } else {
                state.set_selected_range(query.range, cx);
                state.replace(edit.value, w, cx);
            }
            state.set_selected_range(edit.cursor..edit.cursor, cx);
            state.focus(w, cx);
        });
        self.refresh_completion(session.key, &editor, w, cx);
        cx.notify();
    }

    pub(super) fn completion_overlay(
        &mut self,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Option<OptionsPopup> {
        let editor = self.completion_editor(w, cx)?;
        let active = self.completion.active.as_ref()?;
        let directory = &self.chats.get(&active.key)?.directory;
        if active.query.kind != Kind::Path
            && active.directory.as_ref().map(Arc::as_ptr) != directory.as_ref().map(Arc::as_ptr)
        {
            let rows = active.query.commands(self.suggestions(active.key));
            self.completion.serial += 1;
            let session = self.completion.active.as_mut()?;
            session.directory = directory.clone();
            session.selected = 0;
            session.rows = rows;
        }
        let session = self.completion.active.as_ref()?;
        if session.rows.is_empty() {
            return None;
        }
        let bounds = editor.read(cx).input_bounds();
        let options = session
            .rows
            .iter()
            .map(|row| {
                let label = if session.query.kind == Kind::Skill {
                    row.value.trim_start_matches("/skill:")
                } else {
                    &row.value
                };
                PopupOption::new(label.to_owned())
                    .shortcut(row.description.chars().take(52).collect::<String>())
            })
            .collect();
        let id = self.completion.serial;
        Some(
            OptionsPopup::new("completion", options)
                .above(
                    bounds.origin - point(px(15.), px(12.)),
                    bounds.size.height + px(24.),
                )
                .opened_at(session.opened)
                .highlighted(session.selected)
                .on_select(cx.listener(move |s, i: &usize, w, cx| {
                    if id == s.completion.serial {
                        s.accept_completion(*i, w, cx);
                    }
                }))
                .on_dismiss(cx.listener(move |s, _, _, cx| {
                    if id == s.completion.serial {
                        s.completion.active = None;
                        cx.notify();
                    }
                })),
        )
    }
}
