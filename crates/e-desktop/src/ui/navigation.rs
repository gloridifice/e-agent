use super::*;
use e_frontend::key_mapping::Action;
use std::{collections::HashMap, path::PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Track {
    Sidebar,
    Tabs(Id),
}

pub(crate) struct Navigation {
    pub(super) track: Track,
    pub(super) key: Key,
    _timer: Task<()>,
}

impl Desktop {
    pub(super) fn session_groups(&self, query: &str) -> HashMap<PathBuf, Vec<Key>> {
        let mut groups = HashMap::<PathBuf, Vec<Key>>::new();
        for (&key, chat) in &self.chats {
            if chat.remote.is_none() && self.matches(key, query) {
                let path = self
                    .bot_profile(key)
                    .and_then(|p| self.bot_group(p))
                    .map_or(chat.session.info.group(), PathBuf::as_path);
                if let Some(group) = groups.get_mut(path) {
                    group.push(key);
                } else {
                    groups.insert(path.to_owned(), vec![key]);
                }
            }
        }
        for keys in groups.values_mut() {
            keys.sort_by_key(|key| {
                (
                    self.bot_profile(*key).is_none(),
                    self.chats[key].session.row_order.unwrap_or(*key),
                )
            });
        }
        groups
    }

    fn navigation_order(&self, track: Track, cx: &App) -> Vec<Key> {
        match track {
            Track::Sidebar => {
                let query = self.search.read(cx).value();
                let mut groups = self.session_groups(&query);
                std::iter::once(&PathBuf::new())
                    .chain(self.projects.iter())
                    .filter(|path| !query.is_empty() || !self.collapsed.contains(*path))
                    .filter_map(|path| groups.remove(path))
                    .flatten()
                    .chain(
                        self.devices
                            .data
                            .projects
                            .iter()
                            .flat_map(|p| self.remote_keys(p, &query)),
                    )
                    .collect()
            }
            Track::Tabs(id) => self
                .layout
                .dock(id)
                .into_iter()
                .flat_map(|dock| dock.tabs.iter().copied())
                .filter(|&key| key != 0)
                .collect(),
        }
    }

    pub(super) fn reveal_navigation_tab(&mut self, key: Key) -> Option<Id> {
        let dock = self
            .layout
            .docks()
            .into_iter()
            .find(|d| d.tabs.contains(&key))?;
        let id = dock.id;
        if dock.active != key
            || dock.folded.is_some()
            || !self
                .layout
                .geometry(self.viewport)
                .docks
                .iter()
                .any(|(id, _)| *id == dock.id)
        {
            self.layout.open(key, None);
        }
        Some(id)
    }

    pub(super) fn scroll_to_tab(&mut self, id: Id, key: Key) {
        if let Some(dock) = self.layout.dock(id)
            && let Some(i) = dock.tabs.iter().position(|&k| k == key)
        {
            self.tab_scroll.entry(id).or_default().scroll_to_item(i);
        }
    }

    pub(super) fn step_conversation(&mut self, action: Action, w: &mut Window, cx: &mut Cx) {
        use Action::*;
        let previous = matches!(action, PreviousSession | PreviousTab);
        let pending = self.navigation.take();
        let track = if matches!(action, PreviousSession | NextSession) {
            self.reveal_navigation_tab(0);
            Track::Sidebar
        } else {
            let Some(id) = self.reveal_navigation_tab(self.current) else {
                return;
            };
            Track::Tabs(id)
        };
        let origin = self.current;
        let from = pending
            .as_ref()
            .filter(|p| p.track == track)
            .map_or(origin, |p| p.key);
        let keys = self.navigation_order(track, cx);
        let target = match keys.iter().position(|&key| key == from) {
            Some(i) if previous => i.checked_sub(1).and_then(|i| keys.get(i)),
            Some(i) => keys.get(i + 1),
            None if previous => keys.last(),
            None => keys.first(),
        };
        let Some(&key) = target else {
            self.navigation = pending.filter(|p| p.track == track && keys.contains(&p.key));
            return;
        };
        if let Track::Tabs(id) = track {
            self.scroll_to_tab(id, key);
        }
        // Dropping the previous task cancels its activation, even when revisiting the same key.
        let delay = cx.background_executor().timer(Duration::from_millis(250));
        let timer = cx.spawn_in(w, async move |view, cx| {
            delay.await;
            let _ = view.update_in(cx, |s, w, cx| {
                s.navigation = None;
                if s.current == origin && s.navigation_order(track, cx).contains(&key) {
                    match track {
                        Track::Sidebar => s.open_sidebar_session(key, w, cx),
                        Track::Tabs(_) => s.activate(key, None, w, cx),
                    }
                }
                cx.notify();
            });
        });
        self.navigation = Some(Navigation {
            track,
            key,
            _timer: timer,
        });
    }
}
