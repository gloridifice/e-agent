use super::*;
use crate::client::workspace::{Chat, Op, Open, Signal, Target};
use e_client::{
    conversation::{Applied, Index, Item, Source, transcript::Anchor},
    devices::ProjectView,
};
use e_native_ui::{Glyph, components::glyph, content::rich};
use e_runtime::{
    BackendId,
    host_catalog::{ConversationPage, Models},
    prompt_queue::PromptDelivery,
    remote_resources::ResourceKind,
    session_client::Intent,
    shared_session::{Action, Route},
};
use std::collections::HashMap;
use yummy_gpui::kit::component::input::TextareaState;

#[derive(Default)]
struct Draft {
    files: Vec<crate::picker::File>,
    text: String,
    uncertain: bool,
}

mod actions;
mod chat;
pub(super) mod controls;
mod motion;
mod sidebar;
mod thumbnails;
mod workspace;
use controls::*;
pub(super) use sidebar::Sidebar;

fn merge_page(catalog: &mut ConversationPage, page: ConversationPage) {
    let mut positions: HashMap<_, _> = catalog
        .conversations
        .iter()
        .enumerate()
        .map(|(i, row)| (row.id.clone(), i))
        .collect();
    for row in page.conversations {
        if let Some(&i) = positions.get(&row.id) {
            catalog.conversations[i] = row;
        } else {
            positions.insert(row.id.clone(), catalog.conversations.len());
            catalog.conversations.push(row);
        }
    }
}

fn at_bottom(scroll: &ScrollHandle) -> bool {
    scroll.max_offset().y + scroll.offset().y < px(28.)
}

fn task_name(kind: &str, id: &str) -> String {
    format!("{kind} · {:.8}", id)
}

fn has_work(chat: &Chat) -> bool {
    chat.busy
        || chat.mode.working_keys()
        || chat.review.is_some()
        || !chat.children.is_empty()
        || chat.tasks.iter().any(|t| !t.returning())
}

struct ReadingPosition {
    index: Index,
    anchor: Anchor,
    offset: Pixels,
}

pub(super) struct Reader {
    actions: actions::Panel,
    image: Option<std::sync::Arc<Image>>,
    zoom: f32,
    image_scroll: ScrollHandle,
    pub project: Option<ProjectView>,
    listener: Option<Task<()>>,
    reconnect: Option<Task<()>>,
    position: Option<ReadingPosition>,
    catalog_changes: Option<tokio::sync::watch::Sender<()>>,
    ops: Option<mpsc::Sender<Op>>,
    catalog: Option<ConversationPage>,
    row_menu: Option<(String, Point<Pixels>)>,
    history: bool,
    history_search: Entity<InputState>,
    history_scroll: ScrollHandle,
    branch: Option<String>,
    models: Option<Models>,
    route: Option<Route>,
    choosing: Option<workspace::ModelPicker>,
    search: Entity<InputState>,
    chat: Option<Chat>,
    motion: motion::Motion,
    chat_page: bool,
    catalog_scroll: ScrollHandle,
    index: Index,
    items: Vec<Item>,
    expanded_work: std::collections::HashSet<usize>,
    chat_id: Option<String>,
    composer: Entity<TextareaState>,
    drafts: HashMap<(WorkspaceKey, String), Draft>,
    // Absent inherits the host hint; None explicitly restores a row.
    visibility: HashMap<(WorkspaceKey, String), Option<chrono::DateTime<chrono::Local>>>,
    todos: std::collections::HashSet<(WorkspaceKey, String)>,
    resource: Option<Source>,
    copying: Option<Source>,
    copied: Option<(Source, Task<()>)>,
    thumbnails: thumbnails::Thumbnails,
    pending: Option<Option<String>>,
    uncertain: bool,
    preview: Option<String>,
    scroll: ScrollHandle,
    markdown: rich::Markdown<()>,
}

impl Reader {
    pub fn new(w: &mut Window, cx: &mut Context<Mobile>) -> Self {
        let search = cx.new(|cx| InputState::new(w, cx));
        let history_search = cx.new(|cx| InputState::new(w, cx));
        for field in [&search, &history_search] {
            cx.observe(field, |this, _, cx| {
                this.reader
                    .list_scroll(this.reader.history)
                    .scroll_to_bottom();
                cx.notify();
            })
            .detach();
        }
        let composer = Self::new_composer(w, cx);
        Self {
            project: None,
            actions: actions::Panel::default(),
            image: None,
            zoom: 1.0,
            image_scroll: ScrollHandle::new(),
            listener: None,
            reconnect: None,
            position: None,
            catalog_changes: None,
            ops: None,
            catalog: None,
            row_menu: None,
            history: false,
            history_scroll: ScrollHandle::new(),
            history_search,
            branch: None,
            models: None,
            route: None,
            choosing: None,
            search,
            chat: None,
            motion: Default::default(),
            chat_page: false,
            catalog_scroll: ScrollHandle::new(),
            index: Index::default(),
            items: vec![],
            expanded_work: Default::default(),
            chat_id: None,
            composer,
            drafts: HashMap::new(),
            visibility: HashMap::new(),
            todos: Default::default(),
            resource: None,
            copying: None,
            copied: None,
            thumbnails: Default::default(),
            pending: None,
            uncertain: false,
            preview: None,
            scroll: ScrollHandle::new(),
            markdown: rich::Markdown::new(()),
        }
    }

    fn new_composer(w: &mut Window, cx: &mut Context<Mobile>) -> Entity<TextareaState> {
        let editor = cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(1, 4)
                .submit_on_enter(false)
        });
        cx.observe_in(&editor, w, Mobile::composer_changed).detach();
        editor
    }

    pub fn page(&self) -> Page {
        if self.preview.is_some() || self.image.is_some() {
            Page::Preview
        } else if self.chat_page {
            Page::Chat
        } else if self.history {
            Page::History
        } else {
            Page::Catalog
        }
    }

    fn list_scroll(&self, history: bool) -> &ScrollHandle {
        if history {
            &self.history_scroll
        } else {
            &self.catalog_scroll
        }
    }

    fn visible(&self, key: &(WorkspaceKey, String), hidden: bool) -> bool {
        self.visibility.get(key).map_or(!hidden, Option::is_none)
    }

    pub fn stop_motion(&mut self) {
        self.motion = Default::default();
    }

    pub fn sheet_open(&self) -> bool {
        self.row_menu.is_some()
            || self.choosing.is_some()
            || self.actions.visible
            || self.actions.send_menu.is_some()
    }

    pub fn update_catalog(&mut self, projects: &[ProjectView]) {
        if let Some(active) = &mut self.project
            && let Some(current) = projects
                .iter()
                .find(|p| p.key == active.key && p.path.is_some())
            && active.catalog_generation != current.catalog_generation
        {
            active.catalog_generation = current.catalog_generation;
            self.refresh_titles();
        }
    }

    pub fn refresh_titles(&self) {
        // The session and heartbeat keep running independently of window activation.
        if let Some(changes) = &self.catalog_changes {
            changes.send_replace(());
        }
    }

    fn following(&self) -> bool {
        at_bottom(&self.scroll)
    }

    fn remember_position(&mut self) {
        let Some(chat) = &self.chat else { return };
        if !self.following() {
            let (top, offset) = self.scroll.logical_scroll_top();
            let anchor = self
                .index
                .anchor(top.saturating_sub(usize::from(chat.older)));
            self.position = Some(ReadingPosition {
                index: std::mem::take(&mut self.index),
                anchor,
                offset,
            });
        }
    }

    fn close(&mut self, w: &mut Window, cx: &mut Context<Mobile>) {
        if let (Some(project), Some(id)) = (&self.project, self.chat_id.take()) {
            let draft = Draft {
                files: std::mem::take(&mut self.actions.files),
                text: self.composer.read(cx).text().to_string(),
                uncertain: self.uncertain || self.pending.is_some(),
            };
            if !draft.text.is_empty() || draft.uncertain || !draft.files.is_empty() {
                self.drafts.insert((project.key.clone(), id), draft);
            }
        }
        w.blur(cx);
        w.dismiss_virtual_keyboard();
        self.resource = None;
        self.copying = None;
        self.copied = None;
        self.thumbnails = Default::default();
        self.composer = Self::new_composer(w, cx);
        self.listener = None;
        self.catalog_changes = None;
        self.reconnect = None;
        self.position = None;
        self.project = None;
        self.chat = None;
        self.motion = Default::default();
        self.chat_page = false;
        self.index = Index::default();
        self.items.clear();
        self.expanded_work.clear();
        self.ops = None;
        self.catalog = None;
        self.row_menu = None;
        self.history = false;
        self.branch = None;
        self.pending = None;
        self.uncertain = false;
        self.choosing = None;
        self.preview = None;
        self.actions = actions::Panel::default();
        self.image = None;
        self.scroll = ScrollHandle::new();
        cx.notify();
    }
}

fn effort_label(backend: BackendId, effort: &str) -> &str {
    if backend == BackendId::Codex && effort == "persistent" {
        "∞ Long task"
    } else {
        effort
    }
}

fn same_model(a: &Route, b: &Route) -> bool {
    a.backend == b.backend
        && match (&a.model, &b.model) {
            (Some(a), Some(b)) => a.provider == b.provider && a.model == b.model,
            (None, None) => true,
            _ => false,
        }
}

fn restored_route(models: &Models, route: Route) -> Option<Route> {
    let choice = models
        .choices
        .iter()
        .find(|choice| same_model(&choice.route, &route))?;
    let mut selected = choice.route.clone();
    if let Some(model) = &mut selected.model
        && let Some(effort) = route.model.and_then(|m| m.reasoning_effort)
        && choice.efforts.contains(&effort)
    {
        model.reasoning_effort = Some(effort);
    }
    Some(selected)
}

fn model_name(route: &Route) -> String {
    match &route.model {
        Some(model) => format!(
            "{}/{}{}",
            model.provider,
            model.model,
            model
                .reasoning_effort
                .as_ref()
                .map(|s| format!(" · {}", effort_label(route.backend, s)))
                .unwrap_or_default()
        ),
        None => "Default".into(),
    }
}

impl Mobile {
    fn chat_title(&self, chat: &Chat) -> String {
        self.sidebar
            .recent
            .as_ref()
            .and_then(|page| page.conversations.iter().find(|item| item.id == chat.id))
            .map_or_else(|| chat.title.clone(), |item| item.title.clone())
    }

    pub(super) fn needs_clock(&self, wide: bool) -> bool {
        let r = &self.reader;
        let Some(project) = &r.project else {
            return false;
        };
        let timed = |id: &str| {
            self.activity
                .get(Some(&project.key), id)
                .is_some_and(|a| a.state().timed())
        };
        if r.image.is_none()
            && r.preview.is_none()
            && r.chat.as_ref().is_some_and(|chat| {
                timed(&chat.id)
                    || chat.tasks.iter().any(|t| !t.returning())
                    || chat.busy && chat.review.is_none()
            })
        {
            return true;
        }
        let page = if wide {
            r.catalog.as_ref().or(self.sidebar.recent.as_ref())
        } else {
            r.catalog.as_ref()
        };
        page.is_some_and(|page| page.conversations.iter().any(|row| timed(&row.id)))
    }

    pub(super) fn browse(&mut self, project: ProjectView, w: &mut Window, cx: &mut Context<Self>) {
        self.sidebar = Sidebar::default();
        self.reader.catalog_scroll = ScrollHandle::new();
        self.reader.models = None;
        self.reader.route = None;
        self.reader
            .search
            .update(cx, |s, cx| s.set_value("", w, cx));
        self.open(project, Target::Browse, w, cx);
    }

    fn retry_workspace(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = self.mounted_project().cloned() {
            self.reopen(project, w, cx);
            return;
        }
        let Some(project) = &self.reader.project else {
            return;
        };
        let server = project.key.server.clone();
        if !self.try_send(Command::Device(Device::Retry(server)), cx)
            || self.reader.listener.is_some()
            || self.reader.reconnect.is_some()
        {
            return;
        }
        self.reader.reconnect = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(15))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.reader.reconnect = None;
                this.notice = Some("Project unavailable. Check access in Devices.");
                cx.notify();
            });
        }));
    }

    fn reopen(&mut self, project: ProjectView, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.reader.chat_id.clone() {
            self.reader.project = Some(project);
            self.enter(Some(id), w, cx);
            self.reader.refresh_titles();
        } else {
            self.browse(project, w, cx);
        }
    }

    fn mounted_project(&self) -> Option<&ProjectView> {
        let key = &self.reader.project.as_ref()?.key;
        self.devices
            .projects
            .iter()
            .find(|p| &p.key == key && p.path.is_some() && !p.reconnecting)
    }

    pub(super) fn finish_reconnect(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.reader.reconnect.is_none() {
            return;
        }
        if let Some(project) = self.mounted_project().cloned() {
            self.reopen(project, w, cx);
        } else if let Some(project) = &self.reader.project
            && !self.devices.outgoing.iter().any(|host| {
                host.server == project.key.server && (host.reconnecting || host.connected)
            })
        {
            self.reader.reconnect = None;
        }
    }

    fn open(
        &mut self,
        project: ProjectView,
        target: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(target, Target::Chat { .. })
            && let Some(page) = self.reader.catalog.take()
        {
            self.sidebar.recent = Some(page);
        }
        self.reader.close(w, cx);
        self.reader.chat_page = matches!(target, Target::Chat { .. });
        let (ui, mut rx) = mpsc::channel(8);
        let (changes, catalog_changes) = tokio::sync::watch::channel(());
        self.reader.catalog_changes = Some(changes);
        let sent = self.try_send(
            Command::Open(Box::new(Open {
                palette: (
                    e_native_ui::theme::is_light(cx),
                    e_native_ui::theme::colors(cx),
                ),
                key: project.key.clone(),
                catalog_changes,
                target,
                ui,
            })),
            cx,
        );
        self.reader.project = Some(project);
        if !sent {
            self.reader.catalog_changes = None;
            return;
        }
        self.reader.listener = Some(cx.spawn_in(w, async move |this, cx| {
            while let Some(signal) = rx.recv().await {
                if this
                    .update_in(cx, |this, w, cx| this.receive(signal, w, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn receive(&mut self, signal: Signal, w: &mut Window, cx: &mut Context<Self>) {
        let r = &mut self.reader;
        match signal {
            Signal::Catalog(page, models, tx) => {
                self.sidebar.recent = None;
                let scroll = r.list_scroll(r.history);
                if r.catalog.is_none() || at_bottom(scroll) {
                    scroll.scroll_to_bottom();
                }
                r.row_menu = None;
                r.catalog = Some(page);
                r.ops = Some(tx);
                r.route = models.as_ref().and_then(|m| {
                    m.startup
                        .clone()
                        .or_else(|| m.choices.first().map(|v| v.route.clone()))
                });
                r.choosing = None;
                r.models = models;
            }
            Signal::Recent(page) => {
                if let Some(catalog) = r.catalog.as_mut().or(self.sidebar.recent.as_mut()) {
                    let scroll = &r.catalog_scroll;
                    if at_bottom(scroll) {
                        scroll.scroll_to_bottom();
                    }
                    merge_page(catalog, page);
                } else {
                    self.sidebar.recent = Some(page);
                }
            }
            Signal::More(page) => {
                if let Some(catalog) = &mut r.catalog {
                    catalog.next.clone_from(&page.next);
                    merge_page(catalog, page);
                }
            }
            Signal::Branch(branch) => r.branch = Some(branch),
            Signal::Session(tx, initial_route) => {
                r.ops = Some(tx);
                if let (Some(route), Some(models)) = (initial_route, &r.models)
                    && let Some(selected) = restored_route(models, route)
                {
                    r.route = Some(selected);
                }
            }
            Signal::Chat(chat, batch) => {
                let (top, offset) = r.scroll.logical_scroll_top();
                let restoring = r.position.is_some();
                let (anchor, offset) =
                    if let Some(position) = r.position.take() {
                        r.index = position.index;
                        (position.anchor, position.offset)
                    } else {
                        (
                            r.index.anchor(top.saturating_sub(usize::from(
                                r.chat.as_ref().is_some_and(|c| c.older),
                            ))),
                            offset,
                        )
                    };
                let live = batch.origin == e_client::conversation::TranscriptOrigin::Live
                    && !batch.reset()
                    && w.is_window_active()
                    && !cx.reduce_motion()
                    && r.preview.is_none()
                    && r.image.is_none();
                let first_token = r.index.next_token();
                match r.index.apply(&mut r.items, batch) {
                    Applied::Ignore => return,
                    Applied::Resync(_) => {
                        self.op(Op::Resync, cx);
                        return;
                    }
                    _ => {}
                }
                if live && let Some(previous) = &r.chat {
                    r.motion
                        .update(first_token..r.index.next_token(), previous, &chat);
                } else {
                    r.motion = Default::default();
                }
                if r.chat_id.is_none() {
                    r.chat_id = Some(chat.id.clone());
                    if let Some(p) = &r.project
                        && let Some(draft) = r.drafts.remove(&(p.key.clone(), chat.id.clone()))
                    {
                        r.uncertain = draft.uncertain;
                        r.actions.files = draft.files;
                        r.composer
                            .update(cx, |state, cx| state.set_value(draft.text, w, cx));
                    }
                }
                r.expanded_work
                    .retain(|token| r.index.resolve(*token).is_some());
                r.thumbnails.retain(&r.index);
                if r.resource.is_some_and(|src| r.index.current(src).is_none()) {
                    r.image = None;
                    r.preview = None;
                    r.resource = None;
                }
                if !restoring && (r.chat.is_none() || r.following()) {
                    r.scroll.scroll_to_bottom();
                } else if let Some(row) = anchor.restore(&r.index) {
                    let at = row + usize::from(chat.older);
                    if restoring || at != top {
                        let scroll = r.scroll.clone();
                        w.on_next_frame(move |w, _| {
                            if let Some(bounds) = scroll.bounds_for_item(at) {
                                scroll.set_offset(point(
                                    px(0.),
                                    scroll.bounds().top() - bounds.top() + offset,
                                ));
                                w.refresh();
                            }
                        });
                    }
                } else if restoring {
                    r.scroll.scroll_to_bottom();
                }
                r.actions.reconcile(r.chat.as_ref(), &chat);
                r.chat = Some(*chat);
            }
            Signal::Withdraw(review) => {
                r.pending = None;
                if r.chat.as_ref().is_some_and(|chat| {
                    chat.controller && chat.queue.iter().any(|q| q.id == review.submission)
                }) {
                    if review.count == 1 {
                        self.confirm_withdrawal(review, cx);
                    } else {
                        r.actions.withdrawal = Some(review);
                    }
                }
            }
            Signal::Receipt(success) => {
                if let Some(Some(text)) = r.pending.take()
                    && success
                {
                    if let (Some(project), Some(id)) = (&r.project, &r.chat_id) {
                        r.todos.remove(&(project.key.clone(), id.clone()));
                    }
                    if *r.composer.read(cx).text() == text {
                        r.composer
                            .update(cx, |state, cx| state.set_value("", w, cx));
                        r.actions.files.clear();
                    }
                }
                if !success {
                    self.notice = Some("Not accepted. Check control, model and host state.");
                }
            }
            Signal::Lost | Signal::Retired => {
                if matches!(signal, Signal::Lost) {
                    r.remember_position();
                } else {
                    r.position = None;
                    r.listener = None;
                    r.catalog_changes = None;
                }
                self.sidebar.recent = None;
                if r.pending.take().is_some() {
                    r.uncertain = true;
                }
                r.chat = None;
                r.motion = Default::default();
                r.index = Index::default();
                r.items.clear();
                r.expanded_work.clear();
                r.catalog = None;
                r.row_menu = None;
                r.branch = None;
                r.preview = None;
                r.actions.retire();
                r.copying = None;
                r.copied = None;
                r.thumbnails = Default::default();
                r.resource = None;
                r.image = None;
                r.ops = None;
                r.choosing = None;
            }
            Signal::Error(error) => self.notice = Some(error),
            Signal::Thumbnail(source, bytes) => r.thumbnails.receive(&r.index, source, bytes),
            Signal::Image(source, bytes) => {
                if r.index.current(source).is_some() {
                    r.resource = Some(source);
                    r.preview = None;
                    r.zoom = 1.0;
                    r.image_scroll = ScrollHandle::new();
                    r.image = Some(std::sync::Arc::new(Image::from_bytes(
                        ImageFormat::Png,
                        bytes,
                    )));
                }
            }
            Signal::Suggestions(id, rows) => r.actions.mentions.receive(id, rows),
            Signal::Preview(source, text) => {
                if r.index.current(source).is_some() {
                    r.resource = Some(source);
                    r.image = None;
                    r.preview = Some(text)
                }
            }
        }
        cx.notify();
    }

    fn op(&mut self, op: Op, cx: &mut Context<Self>) -> bool {
        let ok = self
            .reader
            .ops
            .as_ref()
            .is_some_and(|tx| tx.try_send(op).is_ok());
        self.notice = if ok {
            None
        } else {
            Some("Not sent. Workspace unavailable or busy.")
        };
        cx.notify();
        ok
    }

    fn write(&mut self, intent: Intent, draft: Option<String>, cx: &mut Context<Self>) {
        let files = if draft.is_some() {
            self.reader.actions.files.clone()
        } else {
            vec![]
        };
        if self.reader.pending.is_none() && self.op(Op::Write(Box::new(intent), files), cx) {
            self.reader.actions.mentions.close();
            self.reader.pending = Some(draft);
        }
    }

    fn enter(&mut self, id: Option<String>, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.reader.project.clone() {
            // The route parameter is ignored by RemoteWorkspace for Observe.
            let route = self.reader.route.clone().unwrap_or(Route {
                backend: BackendId::Pi,
                model: None,
            });
            if id.is_some() || self.reader.route.is_some() {
                self.open(
                    p,
                    Target::Chat {
                        existing: id,
                        route,
                    },
                    w,
                    cx,
                );
            }
        }
    }

    pub(super) fn workspace_back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        w.blur(cx);
        w.dismiss_virtual_keyboard();
        let r = &mut self.reader;
        r.resource = None;
        self.notice = None;
        if r.row_menu.is_some() {
            r.row_menu = None;
        } else if r.choosing.is_some() {
            r.choosing = None;
        } else if r.preview.is_some() || r.image.is_some() {
            r.preview = None;
            r.image = None;
        } else if r.actions.visible {
            r.actions.visible = false;
        } else if r.history {
            r.history = false;
        } else if r.chat_page
            && let Some(project) = r.project.clone()
        {
            let recent = self.sidebar.recent.take();
            self.open(project, Target::Browse, w, cx);
            if self.reader.listener.is_some() && self.mounted_project().is_some() {
                self.reader.catalog = recent;
                self.reader.catalog_scroll.scroll_to_bottom();
            }
        } else {
            r.close(w, cx);
        }
        cx.notify();
    }
}
