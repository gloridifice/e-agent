use super::*;
use e_frontend::key_mapping::{Action, Chord, KeyCode, Scope};
use std::{
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use yummy_gpui::kit::component::input::{InlineToken, TextareaState};

mod overlay;
mod paths;
mod query;
mod suggestion;
#[cfg(test)]
mod tests;
use query::{Kind, Query};
pub(super) use suggestion::{Source, Suggestion};

pub(crate) struct Completion {
    active: Option<Session>,
    dismissed: Option<(EntityId, Query)>,
    generation: Arc<Generation>,
    requests: async_channel::Sender<paths::Request>,
}

#[derive(Default)]
struct Generation {
    query: AtomicU64,
    scan: AtomicU64,
}

impl Generation {
    fn next(&self, reuse_scan: bool) -> u64 {
        let id = self.query.fetch_add(1, Ordering::Relaxed) + 1;
        if !reuse_scan {
            self.scan.store(id, Ordering::Relaxed);
        }
        id
    }

    fn obsolete(&self, id: u64, work: paths::Work) -> bool {
        match work {
            paths::Work::Scan => id < self.scan.load(Ordering::Relaxed),
            paths::Work::Filter => id != self.query.load(Ordering::Relaxed),
        }
    }
}

struct Session {
    key: Key,
    editor: EntityId,
    cwd: PathBuf,
    query: Query,
    rows: Rc<[Suggestion]>,
    selected: usize,
    navigated: bool,
    phase: Phase,
    opened: Instant,
    scroll: UniformListScrollHandle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Accept {
    Complete,
    Execute,
}

enum Phase {
    Searching,
    Ready { total: usize, partial: bool },
    Failed(paths::Failure),
}

impl Session {
    fn can_accept(&self) -> bool {
        matches!(self.phase, Phase::Ready { .. }) && !self.rows.is_empty()
    }

    fn enter_action(&self, text: &str) -> Accept {
        let row = &self.rows[self.selected];
        let executable = match row.source {
            Source::Local => row.value != "/btw",
            Source::Extension | Source::Model => true,
            Source::Native => row.value != suggestion::SKILL_PREFIX,
            Source::Argument => row.value == "unset-model",
            Source::Skill | Source::Folder | Source::File => false,
        };
        if executable && self.query.cursor == text.len() {
            Accept::Execute
        } else {
            Accept::Complete
        }
    }

    fn publish(&mut self, rows: Vec<Suggestion>, total: usize, partial: bool, refresh: bool) {
        let retained = self
            .rows
            .get(self.selected)
            .filter(|_| self.navigated || refresh)
            .and_then(|old| {
                rows.iter()
                    .position(|new| new.source == old.source && new.value == old.value)
            });
        self.selected = retained.unwrap_or_default();
        self.navigated &= retained.is_some();
        self.rows = rows.into();
        self.phase = Phase::Ready { total, partial };
        self.reveal();
    }

    fn reveal(&self) {
        if self.can_accept() {
            self.scroll
                .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        }
    }
}

impl Completion {
    pub(crate) fn new(cx: &mut Cx) -> Self {
        let (requests, jobs) = async_channel::bounded::<paths::Request>(1);
        let (results, replies) = async_channel::bounded(1);
        let generation = Arc::new(Generation::default());
        let current = generation.clone();
        cx.background_spawn(async move {
            let mut index = paths::Index::default();
            while let Ok(request) = jobs.recv().await {
                let cancelled = |work| jobs.is_closed() || current.obsolete(request.id, work);
                let Some(result) = index.search(&request, cancelled).transpose() else {
                    continue;
                };
                if !cancelled(paths::Work::Filter)
                    && results.force_send((request.id, result)).is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |view, cx| {
            while let Ok((id, result)) = replies.recv().await {
                if view
                    .update(cx, |s, cx| {
                        if id == s.completion.id()
                            && let Some(session) = &mut s.completion.active
                        {
                            match result {
                                Ok(matches) => session.publish(
                                    matches.rows,
                                    matches.total,
                                    matches.partial,
                                    false,
                                ),
                                Err(error) => {
                                    session.rows = Rc::default();
                                    session.phase = Phase::Failed(error);
                                }
                            }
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
        Self {
            active: None,
            dismissed: None,
            generation,
            requests,
        }
    }

    fn id(&self) -> u64 {
        self.generation.query.load(Ordering::Relaxed)
    }

    fn close(&mut self) -> Option<Session> {
        let session = self.active.take()?;
        self.generation.next(false);
        Some(session)
    }

    fn dismiss(&mut self) {
        if let Some(session) = self.close() {
            // Selection and change notifications may still be queued for this edit.
            self.dismissed = Some((session.editor, session.query));
        }
    }
}

fn query_at(editor: &TextareaState) -> Option<Query> {
    if !editor.is_editable() || !editor.selected_range().is_empty() {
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

impl Desktop {
    pub(crate) fn dismiss_completion(&mut self, key: Key, cx: &mut Cx) {
        if self
            .completion
            .active
            .as_ref()
            .is_some_and(|s| s.key == key)
        {
            self.completion.dismiss();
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
        if chat.input_editor() != Some(editor) || !editor.read(cx).focus_handle(cx).is_focused(w) {
            return;
        }
        let Some(query) = query_at(editor.read(cx))
            .filter(|q| chat.remote.is_none() || (q.kind == Kind::Path && chat.media.is_some()))
            .filter(|_| editor.update(cx, |state, cx| state.marked_text_range(w, cx).is_none()))
        else {
            self.dismiss_completion(key, cx);
            self.completion.dismissed = None;
            return;
        };
        if self
            .completion
            .dismissed
            .as_ref()
            .is_some_and(|(id, q)| *id == editor.entity_id() && *q == query)
        {
            return;
        }
        self.completion.dismissed = None;
        let cwd = &chat.session.info.cwd;
        let active = self.completion.active.as_ref();
        if active
            .is_some_and(|s| s.editor == editor.entity_id() && s.query == query && &s.cwd == cwd)
        {
            return;
        }
        let reuse_scan = active.is_some_and(|s| {
            s.query.kind == Kind::Path
                && query.kind == Kind::Path
                && &s.cwd == cwd
                && paths::project_search(&s.query.needle)
                && paths::project_search(&query.needle)
        });
        let id = self.completion.generation.next(reuse_scan);
        let mut session = self
            .completion
            .active
            .take()
            .filter(|s| {
                s.editor == editor.entity_id()
                    && &s.cwd == cwd
                    && s.query.kind == query.kind
                    && s.query.range.start == query.range.start
            })
            .unwrap_or_else(|| Session {
                key,
                editor: editor.entity_id(),
                cwd: cwd.clone(),
                query: query.clone(),
                rows: Rc::default(),
                selected: 0,
                navigated: false,
                phase: Phase::Searching,
                opened: Instant::now(),
                scroll: UniformListScrollHandle::new(),
            });
        session.query = query;
        if let Some(media) = chat.media.clone().filter(|_| chat.remote.is_some()) {
            session.phase = Phase::Searching;
            let query = session.query.needle.clone();
            let generation = self.completion.generation.clone();
            cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                if generation.obsolete(id, paths::Work::Filter) {
                    return;
                }
                let result = media.complete(query).await;
                let _ = view.update(cx, |s, cx| {
                    if s.completion.id() != id
                        || !s
                            .chats
                            .get(&key)
                            .and_then(|chat| chat.media.as_ref())
                            .is_some_and(|m| m.0.same_channel(&media.0))
                    {
                        return;
                    }
                    let Some(session) = s.completion.active.as_mut().filter(|s| s.key == key)
                    else {
                        return;
                    };
                    if let Some(names) = result {
                        let rows: Vec<_> = names
                            .into_iter()
                            .take(100)
                            .filter(|name| {
                                name.len() <= 4096
                                    && !name.contains([':', '\\', '"'])
                                    && !name.chars().any(char::is_control)
                                    && name
                                        .trim_end_matches('/')
                                        .split('/')
                                        .all(|s| !matches!(s, "" | "." | ".."))
                            })
                            .map(|name| {
                                Suggestion::new(
                                    if name.ends_with('/') {
                                        Source::Folder
                                    } else {
                                        Source::File
                                    },
                                    name,
                                    "",
                                )
                            })
                            .collect();
                        let total = rows.len();
                        session.publish(rows, total, total == 100, false);
                    } else {
                        session.rows = Rc::default();
                        session.phase = Phase::Failed(paths::Failure::Unreadable);
                    }
                    cx.notify();
                });
            })
            .detach();
        } else if session.query.kind == Kind::Path && chat.remote.is_none() {
            session.phase = Phase::Searching;
            if self
                .completion
                .requests
                .force_send(paths::Request {
                    id,
                    cwd: cwd.clone(),
                    needle: session.query.needle.clone(),
                })
                .is_err()
            {
                session.rows = Rc::default();
                session.phase = Phase::Failed(paths::Failure::Unreadable);
            }
        } else {
            self.populate_commands(&mut session, false);
        }
        self.completion.active = Some(session);
        cx.notify();
    }

    fn populate_commands(&self, session: &mut Session, refresh: bool) {
        let rows = match session.query.kind {
            Kind::Compact | Kind::Model
                if self.chats[&session.key].session.directory.is_some()
                    && self.chats[&session.key].session.info.route.backend
                        == e_runtime::BackendId::Pi =>
            {
                session.query.arguments(&self.models)
            }
            Kind::Command | Kind::Skill => session.query.commands(self.suggestions(session.key)),
            _ => vec![],
        };
        let total = rows.len();
        session.publish(rows, total, false, refresh);
    }

    pub(crate) fn refresh_completion_catalog(
        &mut self,
        key: Key,
        models_only: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(session) = self.completion.active.as_ref().filter(|s| s.key == key) else {
            return;
        };
        let Some(chat) = self.chats.get(&key) else {
            self.completion.close();
            return;
        };
        if chat.session.info.cwd != session.cwd {
            self.completion.close();
            if let Some(editor) = chat.composer.editor.clone() {
                self.refresh_completion(key, &editor, w, cx);
            }
        } else if session.query.kind != Kind::Path
            && (!models_only || session.query.kind == Kind::Model)
        {
            let mut session = self.completion.close().unwrap();
            self.populate_commands(&mut session, true);
            self.completion.active = Some(session);
        }
    }

    fn completion_editor(&self, w: &Window, cx: &Cx) -> Option<Entity<TextareaState>> {
        let session = self.completion.active.as_ref()?;
        if self.drag.is_some()
            || self.active_menu().is_some()
            || self.viewer.is_some()
            || self.voice.active(session.key)
            || self.current != session.key
        {
            return None;
        }
        let chat = self.chats.get(&session.key)?;
        if chat.session.controller
            && matches!(
                chat.session.decision,
                Some((_, crate::port::DecisionReview::WorkspaceTrust { .. }))
            )
        {
            return None;
        }
        let editor = chat.input_editor()?;
        (chat.session.info.cwd == session.cwd
            && editor.entity_id() == session.editor
            && editor.read(cx).focus_handle(cx).is_focused(w))
        .then(|| editor.clone())
    }

    pub(super) fn completion_hint(
        &self,
        w: &Window,
        cx: &Cx,
    ) -> Option<(&'static str, Option<Accept>)> {
        let editor = self.completion_editor(w, cx)?;
        let session = self.completion.active.as_ref()?;
        let action = session
            .can_accept()
            .then(|| session.enter_action(&editor.read(cx).value()));
        Some((session.query.kind.title(), action))
    }

    pub(super) fn completion_key(
        &mut self,
        key: &Chord,
        held: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        use KeyCode::*;
        let Some(editor) = self.completion_editor(w, cx) else {
            return false;
        };
        let plain = key.modifiers.is_empty();
        let session = self.completion.active.as_mut().unwrap();
        match key.code {
            Up | Down if plain => {
                if session.can_accept() {
                    let count = session.rows.len();
                    let step = if key.code == Up { count - 1 } else { 1 };
                    session.selected = (session.selected + step) % count;
                    session.navigated = true;
                    session.reveal();
                }
            }
            Enter
                if plain
                    && !held
                    && !session.can_accept()
                    && matches!(session.query.kind, Kind::Command | Kind::Skill) =>
            {
                self.completion.dismiss();
                return false;
            }
            Enter | Tab if plain => {
                if !held && session.can_accept() {
                    let index = session.selected;
                    let action = if key.code == Enter {
                        session.enter_action(&editor.read(cx).value())
                    } else {
                        Accept::Complete
                    };
                    self.accept_completion(index, action, w, cx);
                }
            }
            _ if (plain && key.code == Esc)
                || self.shortcuts.active.resolve(Scope::Message, key)
                    == Some(Action::CancelOrInterrupt) =>
            {
                if !held {
                    self.completion.dismiss();
                }
            }
            _ => return false,
        }
        true
    }

    fn accept_completion(&mut self, index: usize, action: Accept, w: &mut Window, cx: &mut Cx) {
        let Some(editor) = self.completion_editor(w, cx) else {
            return;
        };
        let session = self.completion.active.as_ref().unwrap();
        if !session.can_accept() || index >= session.rows.len() {
            return;
        }
        let session = self.completion.close().unwrap();
        let query = session.query;
        let row = &session.rows[index];
        let execute = editor.update(cx, |state, cx| {
            if state.marked_text_range(w, cx).is_some() || query_at(state).as_ref() != Some(&query)
            {
                return false;
            }
            let text = state.value();
            if action == Accept::Execute {
                let expected = format!("{}{}", &text[..query.range.start], row.value);
                state.set_selected_range(query.range, cx);
                state.replace(row.value.clone(), w, cx);
                return state.value().as_str() == expected;
            }
            let edit = query.replacement(row, &text);
            if let Some(label) = edit.label {
                let id = if row.source == Source::File {
                    format!("file:{}", row.value)
                } else {
                    row.value.clone()
                };
                let token = InlineToken::new(id, edit.value).with_label(label);
                if state
                    .replace_range_with_token(query.range, token, w, cx)
                    .is_err()
                {
                    return false;
                }
            } else {
                state.set_selected_range(query.range, cx);
                state.replace(edit.value, w, cx);
            }
            state.set_selected_range(edit.cursor..edit.cursor, cx);
            state.focus(w, cx);
            false
        });
        if execute {
            self.send(
                session.key,
                e_runtime::prompt_queue::PromptDelivery::Asap,
                w,
                cx,
            );
        } else {
            self.refresh_completion(session.key, &editor, w, cx);
        }
        cx.notify();
    }
}
