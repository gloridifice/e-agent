use super::*;
use e_client::directory::WorkspaceKey;
use e_runtime::host_catalog::{ConversationCursor, ConversationPage, Models};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CatalogRead {
    Reset,
    More,
    Merge,
}

#[derive(Default)]
pub(crate) struct RemoteProject {
    pub expanded: bool,
    pub loading: Option<(u64, CatalogRead)>,
    generation: u64,
    pub next: Option<ConversationCursor>,
    pub models: Option<Models>,
    pub error: Option<String>,
    pub keys: Vec<Key>,
    pub(super) unverified: HashSet<Key>,
    pub(super) hidden: HashSet<Key>,
    refresh_pending: Option<CatalogRead>,
    create_pending: bool,
    pub(super) refresh_attached: HashSet<Key>,
    held: Vec<(Key, Chat)>,
}

impl RemoteProject {
    pub(super) fn held_chat(&mut self, key: Key) -> Option<&mut Chat> {
        self.held
            .iter_mut()
            .find_map(|(k, chat)| (*k == key).then_some(chat))
    }

    pub fn route(&self) -> Option<&Route> {
        let models = self.models.as_ref()?;
        models
            .startup
            .as_ref()
            .or_else(|| models.choices.first().map(|c| &c.route))
    }
}

impl Desktop {
    pub(crate) fn remote_workspace(&self, key: Key) -> Option<&WorkspaceKey> {
        self.chats.get(&key)?.remote.as_ref()
    }

    pub(crate) fn attachment_owner(&mut self, key: Key) -> Option<&mut Chat> {
        // A local import may finish while its draft is hidden for reconnect.
        self.chats
            .get_mut(&key)
            .or_else(|| self.remote.values_mut().find_map(|p| p.held_chat(key)))
    }

    pub(super) fn publish_visibility(&mut self) {
        if self.demo || !self.loaded {
            return;
        }
        let hidden = self
            .chats
            .values()
            .filter(|c| {
                c.remote.is_none()
                    && !c.session.info.temporary
                    && c.session.settled.is_some()
                    && !c.session.info.id.is_empty()
            })
            .map(|c| c.session.info.id.clone())
            .collect();
        self.dispatch(Command::Device(
            e_client::devices::DeviceCommand::Visibility(hidden),
        ));
    }

    pub(crate) fn forget_remote_preferences(&mut self, server: &e_client::directory::ServerId) {
        self.remote_visibility.forget(server);
        self.reminders.forget(server);
        if let Some(saved) = &mut self.initial {
            saved.remote_visibility.forget(server);
            saved.reminders.forget(server);
        }
    }

    pub(super) fn restore_remote_result(&mut self, key: Key) {
        let chat = &self.chats[&key];
        let Some(ws) = &chat.remote else {
            return;
        };
        let Some(page) = self.remote.get_mut(ws) else {
            return;
        };
        page.expanded = true;
        if page.hidden.remove(&key) {
            self.remote_visibility.set(ws, &chat.session.info.id, false);
        }
    }

    pub(super) fn hide_remote(&mut self, key: Key) {
        let chat = &self.chats[&key];
        let Some(ws) = chat.remote.clone() else {
            return;
        };
        let Some(page) = self.remote.get_mut(&ws) else {
            return;
        };
        self.remote_visibility.set(&ws, &chat.session.info.id, true);
        page.hidden.insert(key);
        if page.expanded && page.next.is_some() && page.keys.iter().all(|k| page.hidden.contains(k))
        {
            self.load_remote(ws, true);
        }
    }

    pub(crate) fn remote_online(&self, workspace: &WorkspaceKey) -> bool {
        self.devices
            .data
            .projects
            .iter()
            .any(|p| &p.key == workspace && self.online(p))
    }

    pub(crate) fn open_remote_project(&mut self, workspace: WorkspaceKey, cx: &mut Context<Self>) {
        if !self.loaded || !self.remote_online(&workspace) {
            return;
        }
        let page = self.remote.entry(workspace.clone()).or_default();
        page.expanded = !page.expanded;
        if page.expanded {
            self.load_remote(workspace, false);
        } else {
            page.create_pending = false;
        }
        cx.notify();
    }

    pub(crate) fn refresh_remote(&mut self, cx: &App) {
        let searching = !self.search.read(cx).value().trim().is_empty();
        let targets: Vec<_> = self
            .remote
            .iter()
            .filter(|(_, p)| p.expanded || searching)
            .map(|(ws, _)| ws.clone())
            .collect();
        for ws in targets {
            self.load_remote(ws, false);
        }
    }

    pub(super) fn search_remote(&mut self, cx: &App) {
        if !self.loaded || self.search.read(cx).value().trim().is_empty() {
            return;
        }
        let active = self.remote.values().filter(|p| p.loading.is_some()).count();
        let pending: Vec<_> = self
            .devices
            .data
            .projects
            .iter()
            .filter(|p| self.online(p))
            .filter_map(|p| {
                let page = self.remote.get(&p.key);
                if page.is_some_and(|page| {
                    page.loading.is_some()
                        || page.error.is_some()
                        || (page.models.is_some() && page.next.is_none())
                }) {
                    return None;
                }
                Some((p.key.clone(), page.is_some_and(|page| page.next.is_some())))
            })
            .take(4_usize.saturating_sub(active))
            .collect();
        for (workspace, append) in pending {
            self.remote.entry(workspace.clone()).or_default();
            self.load_remote(workspace, append);
        }
    }

    pub(crate) fn load_remote(&mut self, workspace: WorkspaceKey, append: bool) {
        self.read_catalog(
            workspace,
            if append {
                CatalogRead::More
            } else {
                CatalogRead::Reset
            },
        );
    }

    fn read_catalog(&mut self, workspace: WorkspaceKey, mode: CatalogRead) {
        let Some(project) = self
            .devices
            .data
            .projects
            .iter()
            .find(|p| p.key == workspace && self.online(p))
        else {
            return;
        };
        let Some(page) = self.remote.get_mut(&workspace) else {
            return;
        };
        if mode != CatalogRead::More {
            page.generation = project.catalog_generation;
        }
        if page.loading.is_some() {
            if mode == CatalogRead::Reset
                || (mode == CatalogRead::Merge && page.refresh_pending.is_none())
            {
                page.refresh_pending = Some(mode);
            }
            return;
        }
        let append = mode == CatalogRead::More;
        if append && page.next.is_none() {
            return;
        }
        let cursor = if append { page.next.clone() } else { None };
        let request = self.alloc();
        if self.dispatch(Command::RemoteList(workspace.clone(), cursor, request)) {
            let page = self.remote.get_mut(&workspace).unwrap();
            page.loading = Some((request, mode));
            page.error = None;
        }
    }

    pub(super) fn remote_list(
        &mut self,
        workspace: WorkspaceKey,
        request: u64,
        result: Result<(ConversationPage, Models), String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.remote_online(&workspace) {
            return;
        }
        let Some(page) = self.remote.get_mut(&workspace) else {
            return;
        };
        let Some((pending, mode)) = page.loading else {
            return;
        };
        if pending != request {
            return;
        }
        page.loading = None;
        let follow = page.refresh_pending.take();
        if follow == Some(CatalogRead::Reset) {
            self.load_remote(workspace, false);
            return;
        }
        let append = mode == CatalogRead::More;
        let create = std::mem::take(&mut page.create_pending);
        let (rows, models) = match result {
            Ok(data) => data,
            Err(error) => {
                page.error = Some(error);
                return;
            }
        };
        page.models = Some(models);
        // Session needs a display route before attachment. Observe sends only the
        // conversation ID; Attached replaces this value with the host's route.
        let route = page.route().cloned().unwrap_or(Route {
            backend: e_runtime::BackendId::Pi,
            model: None,
        });
        if append
            && let (Some(before), Some(next)) = (&page.next, &rows.next)
            && (next.activity_unix_ms, &next.id) >= (before.activity_unix_ms, &before.id)
        {
            page.error = Some(tr("无法读取远程会话", "Cannot read remote sessions").into());
            return;
        }
        if mode != CatalogRead::Merge {
            page.next = rows.next;
        }
        if mode == CatalogRead::Reset {
            let listed: HashSet<_> = rows.conversations.iter().map(|row| &row.id).collect();
            page.refresh_attached.clear();
            page.keys.retain(|key| {
                let chat = &self.chats[key];
                if chat.composer.editor.is_some() && !chat.session.info.id.is_empty() {
                    page.refresh_attached.insert(*key);
                }
                if chat.composer.editor.is_some() || listed.contains(&chat.session.info.id) {
                    return true;
                }
                self.chats.remove(key);
                page.hidden.remove(key);
                page.unverified.remove(key);
                false
            });
        }
        let mut known: HashMap<_, _> = page
            .keys
            .iter()
            .map(|&k| (self.chats[&k].session.info.id.clone(), k))
            .collect();
        let mut any_visible = false;
        for row in rows.conversations {
            if row.id.len() != 32 || !row.id.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let hidden = self
                .remote_visibility
                .hidden(&workspace, &row.id, row.hidden);
            let key = if let Some(&key) = known.get(&row.id) {
                let session = &mut self.chats.get_mut(&key).unwrap().session;
                session.info.title = row.title;
                #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                {
                    session.recoverable = true;
                }
                key
            } else {
                let key = self.remote_chat(&workspace, row.id.clone(), row.title, route.clone());
                known.insert(row.id, key);
                key
            };
            let page = self.remote.get_mut(&workspace).unwrap();
            page.unverified.remove(&key);
            page.refresh_attached.remove(&key);
            if hidden {
                page.hidden.insert(key);
            } else {
                page.hidden.remove(&key);
                any_visible = true;
            }
        }
        let page = &self.remote[&workspace];
        if let Some(mode) = follow {
            self.read_catalog(workspace.clone(), mode);
        } else if page.expanded
            && page.next.is_some()
            && (!any_visible || !page.refresh_attached.is_empty())
        {
            self.load_remote(workspace.clone(), true);
        }
        if create {
            self.new_remote(&workspace, None, w, cx);
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn open_remote_alert(
        &mut self,
        ws: &WorkspaceKey,
        id: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = self.remote.entry(ws.clone()).or_default();
        let route = page.route().cloned().unwrap_or(Route {
            backend: e_runtime::BackendId::Pi,
            model: None,
        });
        let key = self.remote_chat(ws, id, String::new(), route);
        self.open_sidebar_session(key, w, cx);
    }

    fn remote_chat(
        &mut self,
        workspace: &WorkspaceKey,
        id: String,
        title: String,
        route: Route,
    ) -> Key {
        let key = self.alloc();
        let mut chat = Chat::new(
            Session {
                id,
                title,
                route,
                cwd: PathBuf::new(),
                temporary: false,
                bot_created_ms: None,
                worktree_count: 0,
            },
            Status::Idle,
            Preview::default(),
        );
        chat.remote = Some(workspace.clone());
        self.chats.insert(key, chat);
        self.remote.get_mut(workspace).unwrap().keys.push(key);
        key
    }

    pub(crate) fn start_remote_project(
        &mut self,
        workspace: &WorkspaceKey,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.loaded || !self.remote_online(workspace) {
            return;
        }
        let page = self.remote.entry(workspace.clone()).or_default();
        if page.models.is_some() {
            self.new_remote(workspace, None, w, cx);
        } else {
            page.expanded = true;
            page.create_pending = true;
            if page.loading.is_none() {
                self.load_remote(workspace.clone(), false);
            }
        }
    }

    pub(crate) fn new_remote(
        &mut self,
        workspace: &WorkspaceKey,
        dock: Option<Id>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.remote_online(workspace) {
            return false;
        }
        let Some(route) = self
            .remote
            .get(workspace)
            .and_then(RemoteProject::route)
            .cloned()
        else {
            self.local_error(tr("主机没有可用的 Agent", "No agents available on host"));
            return false;
        };
        if !self.can_open(cx) {
            return false;
        }
        self.remote.get_mut(workspace).unwrap().expanded = true;
        let key = self.remote_chat(workspace, String::new(), String::new(), route);
        self.activate(key, dock, w, cx);
        true
    }

    pub(super) fn reconcile_remote(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let mut lost = false;
        for workspace in self.remote.keys().cloned().collect::<Vec<_>>() {
            if let Some(project) = self
                .devices
                .data
                .projects
                .iter()
                .find(|p| p.key == workspace && self.online(p))
            {
                let page = self.remote.get_mut(&workspace).unwrap();
                if !page.held.is_empty()
                    || (page.expanded
                        && page.loading.is_none()
                        && page.models.is_none()
                        && page.error.is_none())
                {
                    for (key, chat) in page.held.drain(..) {
                        self.chats.insert(key, chat);
                    }
                    self.load_remote(workspace, false);
                } else if page.generation != project.catalog_generation
                    && (page.expanded || !self.search.read(cx).value().trim().is_empty())
                {
                    self.read_catalog(workspace, CatalogRead::Merge);
                }
                continue;
            }
            self.heights
                .remove(&crate::ui::ProjectKey::Remote(workspace.clone()));
            let mut page = self.remote.remove(&workspace).unwrap();
            let reconnecting = self
                .devices
                .data
                .projects
                .iter()
                .any(|p| p.key == workspace && p.reconnecting);
            for &key in &page.keys {
                if !self.chats.contains_key(&key) {
                    continue;
                }
                lost = true;
                self.dismiss_completion(key, cx);
                if self.is_open_chat(key) {
                    self.remove_tab(key);
                }
                self.history.retain(|k| *k != key);
                self.recent_chats.retain(|k| *k != key);
                let chat = self.chats.remove(&key).unwrap();
                if reconnecting && chat.composer.editor.is_some() {
                    // Only the visitor's input survives. A live worker will supply a full snapshot;
                    // a terminated worker must remain retryable when its row is reopened.
                    let mut draft = Chat::new(chat.session.info, Status::Idle, chat.preview.prefs);
                    draft.session.info.title.clear();
                    draft.remote = chat.remote;
                    draft.reminder_before_attach = chat.reminder_before_attach;
                    if !chat.session.connected {
                        draft.session.connection_error = chat.session.connection_error;
                    }
                    draft.session.decision_warning = chat.session.decision_warning;
                    draft.composer = chat.composer;
                    draft.composer.outbox.leave_controller();
                    draft.composer.queue_edit = None;
                    page.held.push((key, draft));
                }
            }
            if reconnecting {
                self.remote.insert(
                    workspace,
                    RemoteProject {
                        expanded: page.expanded,
                        hidden: page
                            .held
                            .iter()
                            .filter_map(|(k, _)| page.hidden.contains(k).then_some(*k))
                            .collect(),
                        keys: page.held.iter().map(|(k, _)| *k).collect(),
                        unverified: page
                            .held
                            .iter()
                            .filter(|(_, c)| !c.session.info.id.is_empty())
                            .map(|(k, _)| *k)
                            .collect(),
                        held: page.held,
                        ..Default::default()
                    },
                );
            }
        }
        if lost {
            self.position = self.position.min(self.history.len().saturating_sub(1));
            self.navigation = None;
            self.paging = None;
            self.menu = None;
            self.context_menu = None;
            self.context_origin = None;
            self.drag = None;
            self.tab_motion = Default::default();
            self.selection_owner = None;
            self.selecting_text = false;
            if !self.devices.open() {
                self.focus_active_surface(w, cx);
            }
        }
    }
}
