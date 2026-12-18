use super::*;
use e_client::directory::WorkspaceKey;
use e_runtime::host_catalog::{ConversationCursor, ConversationPage, Models};

#[derive(Default)]
pub(crate) struct RemoteProject {
    pub expanded: bool,
    pub loading: Option<bool>,
    pub next: Option<ConversationCursor>,
    pub models: Option<Models>,
    pub error: Option<String>,
    pub keys: Vec<Key>,
    held: Vec<(Key, Chat)>,
}

impl RemoteProject {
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
        self.chats.get_mut(&key).or_else(|| {
            self.remote
                .values_mut()
                .flat_map(|p| &mut p.held)
                .find(|(k, _)| *k == key)
                .map(|(_, chat)| chat)
        })
    }

    fn remote_online(&self, workspace: &WorkspaceKey) -> bool {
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
        }
        cx.notify();
    }

    pub(crate) fn load_remote(&mut self, workspace: WorkspaceKey, append: bool) {
        if !self.remote_online(&workspace) {
            return;
        }
        let Some(page) = self.remote.get(&workspace) else {
            return;
        };
        if page.loading.is_some() || (append && page.next.is_none()) {
            return;
        }
        let cursor = if append { page.next.clone() } else { None };
        if self.dispatch(Command::RemoteList(workspace.clone(), cursor)) {
            let page = self.remote.get_mut(&workspace).unwrap();
            page.loading = Some(append);
            page.error = None;
        }
    }

    pub(super) fn remote_list(
        &mut self,
        workspace: WorkspaceKey,
        append: bool,
        result: Result<(ConversationPage, Models), String>,
    ) {
        if !self.remote_online(&workspace) {
            return;
        }
        let Some(page) = self.remote.get_mut(&workspace) else {
            return;
        };
        if page.loading != Some(append) {
            return;
        }
        page.loading = None;
        let (rows, models) = match result {
            Ok(data) => data,
            Err(error) => {
                page.error = Some(error);
                return;
            }
        };
        page.models = Some(models);
        let Some(route) = page.route().cloned() else {
            page.error = Some(tr("主机没有可用的 Agent", "No agents available on host").into());
            return;
        };
        page.next = rows.next;
        if !append {
            page.keys.retain(|key| {
                if self.chats[key].composer.editor.is_some() {
                    return true;
                }
                self.chats.remove(key);
                false
            });
        }
        let mut known: HashSet<_> = page
            .keys
            .iter()
            .map(|k| self.chats[k].session.info.id.clone())
            .collect();
        for row in rows.conversations {
            if row.id.len() == 32
                && row.id.bytes().all(|b| b.is_ascii_hexdigit())
                && known.insert(row.id.clone())
            {
                self.remote_chat(&workspace, row.id, row.title, route.clone());
            }
        }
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

    pub(crate) fn new_remote(
        &mut self,
        workspace: &WorkspaceKey,
        dock: Option<Id>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.remote_online(workspace) || !self.can_open(cx) {
            return false;
        }
        let Some(route) = self
            .remote
            .get(workspace)
            .and_then(RemoteProject::route)
            .cloned()
        else {
            return false;
        };
        let key = self.remote_chat(workspace, String::new(), String::new(), route);
        self.activate(key, dock, w, cx);
        true
    }

    pub(super) fn reconcile_remote(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let mut lost = false;
        for workspace in self.remote.keys().cloned().collect::<Vec<_>>() {
            if self.remote_online(&workspace) {
                let page = self.remote.get_mut(&workspace).unwrap();
                if !page.held.is_empty()
                    || (page.expanded
                        && page.loading.is_none()
                        && page.models.is_none()
                        && page.error.is_none())
                {
                    for (key, mut chat) in page.held.drain(..) {
                        // The live driver resumes this subscription; activation must not attach twice.
                        chat.session.error = None;
                        self.chats.insert(key, chat);
                    }
                    self.load_remote(workspace, false);
                }
                continue;
            }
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
                let mut chat = self.chats.remove(&key).unwrap();
                if reconnecting && chat.composer.editor.is_some() {
                    chat.session
                        .disconnected(tr("正在重连…", "Reconnecting…").into());
                    chat.transcript.disconnected();
                    chat.composer.pending = None;
                    chat.composer.pending_upload = None;
                    chat.media = None;
                    chat.preview.selected = None;
                    chat.preview.manual_preview = false;
                    if let Some(edit) = &mut chat.composer.queue_edit {
                        edit.saving = false;
                    }
                    page.held.push((key, chat));
                }
            }
            if reconnecting {
                self.remote.insert(
                    workspace,
                    RemoteProject {
                        expanded: page.expanded,
                        keys: page.held.iter().map(|(k, _)| *k).collect(),
                        held: page.held,
                        ..Default::default()
                    },
                );
            }
        }
        if lost {
            if self.viewer.as_ref().is_some_and(|v| v.remote()) {
                self.viewer = None;
            }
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
