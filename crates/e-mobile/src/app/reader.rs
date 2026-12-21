use super::*;
use crate::client::workspace::{Chat, Op, Open, Signal, Target};
use e_client::{
    conversation::{Applied, Index, Item, Source},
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
mod controls;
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

fn has_work(chat: &Chat) -> bool {
    chat.busy || chat.review.is_some() || !chat.children.is_empty()
}

pub(super) struct Reader {
    actions: actions::Panel,
    image: Option<std::sync::Arc<Image>>,
    confirm: Option<e_runtime::session_client::RequestKey>,
    pub project: Option<ProjectView>,
    listener: Option<Task<()>>,
    catalog_changes: Option<tokio::sync::watch::Sender<()>>,
    ops: Option<mpsc::Sender<Op>>,
    catalog: Option<ConversationPage>,
    branch: Option<String>,
    models: Option<Models>,
    route: Option<Route>,
    choosing: Option<workspace::ModelPicker>,
    search: Entity<InputState>,
    chat: Option<Chat>,
    index: Index,
    items: Vec<Item>,
    chat_id: Option<String>,
    composer: Entity<TextareaState>,
    drafts: HashMap<(WorkspaceKey, String), Draft>,
    visibility: HashMap<(WorkspaceKey, String), bool>,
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
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        let composer = Self::new_composer(w, cx);
        Self {
            project: None,
            actions: actions::Panel::default(),
            image: None,
            confirm: None,
            listener: None,
            catalog_changes: None,
            ops: None,
            catalog: None,
            branch: None,
            models: None,
            route: None,
            choosing: None,
            search,
            chat: None,
            index: Index::default(),
            items: vec![],
            chat_id: None,
            composer,
            drafts: HashMap::new(),
            visibility: HashMap::new(),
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

    pub fn update_catalog(&mut self, projects: &[ProjectView]) {
        if let Some(active) = &mut self.project
            && let Some(current) = projects
                .iter()
                .find(|p| p.key == active.key && p.path.is_some())
            && active.catalog_generation != current.catalog_generation
        {
            active.catalog_generation = current.catalog_generation;
            if let Some(changes) = &self.catalog_changes {
                changes.send_replace(());
            }
        }
    }

    pub fn resume(&self) {
        if let Some(tx) = &self.ops {
            let _ = tx.try_send(Op::Refresh);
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
        self.project = None;
        self.chat = None;
        self.index = Index::default();
        self.items.clear();
        self.ops = None;
        self.catalog = None;
        self.branch = None;
        self.pending = None;
        self.uncertain = false;
        self.choosing = None;
        self.preview = None;
        self.actions = actions::Panel::default();
        self.image = None;
        self.confirm = None;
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
    pub(super) fn browse(&mut self, project: ProjectView, w: &mut Window, cx: &mut Context<Self>) {
        self.sidebar = Sidebar::default();
        self.reader.models = None;
        self.reader.route = None;
        self.reader
            .search
            .update(cx, |s, cx| s.set_value("", w, cx));
        self.open(project, Target::Browse, w, cx);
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
        let (ui, mut rx) = mpsc::channel(8);
        let (changes, catalog_changes) = tokio::sync::watch::channel(());
        self.reader.catalog_changes = Some(changes);
        self.send(
            Command::Open(Box::new(Open {
                key: project.key.clone(),
                catalog_changes,
                target,
                ui,
            })),
            cx,
        );
        self.reader.project = Some(project);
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
            Signal::Session(tx) => r.ops = Some(tx),
            Signal::Chat(chat, batch) => {
                let (top, offset) = r.scroll.logical_scroll_top();
                let anchor = r.index.anchor(
                    top.saturating_sub(usize::from(r.chat.as_ref().is_some_and(|c| c.older))),
                );
                if matches!(r.index.apply(&mut r.items, batch), Applied::Resync(_)) {
                    self.op(Op::Resync, cx);
                    return;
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
                r.thumbnails.retain(&r.index);
                if r.resource.is_some_and(|src| r.index.current(src).is_none()) {
                    r.image = None;
                    r.preview = None;
                    r.resource = None;
                }
                if r.chat.is_none() || r.scroll.max_offset().y + r.scroll.offset().y < px(28.) {
                    r.scroll.scroll_to_bottom();
                } else if let Some(row) = anchor.restore(&r.index) {
                    let at = row + usize::from(chat.older);
                    if at != top {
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
                }
                r.actions.reconcile(r.chat.as_ref(), &chat);
                r.chat = Some(*chat);
            }
            Signal::Receipt(success) => {
                if let Some(Some(text)) = r.pending.take()
                    && success
                    && *r.composer.read(cx).text() == text
                {
                    r.composer
                        .update(cx, |state, cx| state.set_value("", w, cx));
                    r.actions.files.clear();
                }
                if !success {
                    self.notice = Some("Not accepted. Check control, model and host state.");
                }
            }
            Signal::Lost | Signal::Retired => {
                self.sidebar.recent = None;
                if r.pending.take().is_some() {
                    r.uncertain = true;
                }
                r.chat = None;
                r.index = Index::default();
                r.items.clear();
                r.catalog = None;
                r.branch = None;
                r.preview = None;
                r.actions.retire();
                r.copying = None;
                r.copied = None;
                r.thumbnails = Default::default();
                r.resource = None;
                r.image = None;
                r.confirm = None;
                r.ops = None;
                r.choosing = None;
                if matches!(signal, Signal::Retired) && self.notice.is_none() {
                    self.notice = Some("Workspace unavailable. Return to Devices and reconnect.");
                }
            }
            Signal::Error(error) => self.notice = Some(error),
            Signal::Thumbnail(source, bytes) => r.thumbnails.receive(&r.index, source, bytes),
            Signal::Image(source, bytes) => {
                if r.index.current(source).is_some() {
                    r.resource = Some(source);
                    r.preview = None;
                    r.image = Some(std::sync::Arc::new(Image::from_bytes(
                        ImageFormat::Png,
                        bytes,
                    )));
                }
            }
            Signal::Suggestions(id, rows) => r.actions.mentions.receive(id, rows),
            Signal::Confirm(key) => r.confirm = Some(key),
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

    fn back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        w.blur(cx);
        w.dismiss_virtual_keyboard();
        let r = &mut self.reader;
        r.resource = None;
        self.notice = None;
        if r.choosing.is_some() {
            r.choosing = None;
        } else if r.preview.is_some() || r.image.is_some() {
            r.preview = None;
            r.image = None;
        } else if r.actions.visible {
            r.actions.visible = false;
        } else {
            if r.chat_id.is_some()
                && let Some(project) = r.project.clone()
            {
                self.browse(project, w, cx);
            } else {
                r.close(w, cx);
            }
        }
        cx.notify();
    }
}
