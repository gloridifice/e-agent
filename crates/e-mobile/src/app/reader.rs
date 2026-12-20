use super::*;
use crate::client::workspace::{Chat, Op, Open, Signal, Target};
use e_client::{
    conversation::{Applied, Index, Item},
    devices::ProjectView,
};
use e_native_ui::content::rich;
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

pub(super) struct Reader {
    actions: actions::Panel,
    image: Option<std::sync::Arc<Image>>,
    confirm: Option<e_runtime::session_client::RequestKey>,
    pub project: Option<ProjectView>,
    listener: Option<Task<()>>,
    ops: Option<mpsc::Sender<Op>>,
    catalog: Option<ConversationPage>,
    branch: Option<String>,
    models: Option<Models>,
    route: Option<Route>,
    choosing: bool,
    search: Entity<InputState>,
    chat: Option<Chat>,
    index: Index,
    items: Vec<Item>,
    chat_id: Option<String>,
    composer: Entity<TextareaState>,
    drafts: HashMap<(WorkspaceKey, String), Draft>,
    visibility: HashMap<(WorkspaceKey, String), bool>,
    resource: Option<e_client::conversation::Source>,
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
        let composer = cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(1, 4)
                .submit_on_enter(false)
        });
        Self {
            project: None,
            actions: actions::Panel::new(w, cx),
            image: None,
            confirm: None,
            listener: None,
            ops: None,
            catalog: None,
            branch: None,
            models: None,
            route: None,
            choosing: false,
            search,
            chat: None,
            index: Index::default(),
            items: vec![],
            chat_id: None,
            composer,
            drafts: HashMap::new(),
            visibility: HashMap::new(),
            resource: None,
            pending: None,
            uncertain: false,
            preview: None,
            scroll: ScrollHandle::new(),
            markdown: rich::Markdown::new(()),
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
        self.composer = cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(1, 4)
                .submit_on_enter(false)
        });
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
        self.choosing = false;
        self.preview = None;
        self.actions = actions::Panel::new(w, cx);
        self.image = None;
        self.confirm = None;
        self.scroll = ScrollHandle::new();
        cx.notify();
    }
}

fn model_name(route: &Route) -> String {
    let backend = route.backend.display_name();
    match &route.model {
        Some(model) => format!(
            "{backend} · {}/{}{}",
            model.provider,
            model.model,
            model
                .reasoning_effort
                .as_ref()
                .map(
                    |s| if s == "persistent" && route.backend == BackendId::Codex {
                        " · ∞ Long task".into()
                    } else {
                        format!(" · {s}")
                    }
                )
                .unwrap_or_default()
        ),
        None => backend.to_string(),
    }
}

impl Mobile {
    pub(super) fn browse(&mut self, project: ProjectView, w: &mut Window, cx: &mut Context<Self>) {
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
        self.reader.close(w, cx);
        let (ui, mut rx) = mpsc::channel(8);
        self.send(
            Command::Open(Box::new(Open {
                key: project.key.clone(),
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
                r.catalog = Some(page);
                r.ops = Some(tx);
                r.route = models.as_ref().and_then(|m| {
                    m.startup
                        .clone()
                        .or_else(|| m.choices.first().map(|v| v.route.clone()))
                });
                r.models = models;
            }
            Signal::More(page) => {
                if let Some(catalog) = &mut r.catalog {
                    catalog.conversations.extend(page.conversations);
                    catalog.next = page.next;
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
                if !chat.controller {
                    r.actions.visible = false;
                }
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
                r.resource = None;
                r.image = None;
                r.confirm = None;
                r.ops = None;
                r.choosing = false;
                if matches!(signal, Signal::Retired) && self.notice.is_none() {
                    self.notice = Some("Workspace unavailable. Return to Devices and reconnect.");
                }
            }
            Signal::Error(error) => self.notice = Some(error),
            Signal::Image(source, bytes) => {
                if r.index.current(source).is_some() {
                    r.resource = Some(source);
                    r.image = Some(std::sync::Arc::new(Image::from_bytes(
                        ImageFormat::Png,
                        bytes,
                    )));
                }
            }
            Signal::Suggestions(query, rows) => {
                if r.actions.query.read(cx).value().as_str() == query {
                    r.actions.suggestions = rows;
                }
            }
            Signal::Confirm(key) => r.confirm = Some(key),
            Signal::Preview(source, text) => {
                if r.index.current(source).is_some() {
                    r.resource = Some(source);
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
        if r.choosing {
            r.choosing = false;
        } else if r.actions.visible {
            r.actions.visible = false;
            w.dismiss_virtual_keyboard();
        } else if r.preview.take().is_none() && r.image.take().is_none() {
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

    pub(super) fn workspace(&self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let r = &self.reader;
        let title = if r.choosing {
            "Choose a model".into()
        } else if r.actions.visible {
            "Session actions".into()
        } else if r.preview.is_some() || r.image.is_some() {
            "Preview".into()
        } else if let Some(chat) = &r.chat {
            chat.title.clone()
        } else {
            r.project.as_ref().unwrap().label.clone()
        };
        let header = row()
            .flex_shrink_0()
            .gap(px(8.))
            .p(px(8.))
            .child(
                button("back", "Back", cx).on_click(cx.listener(|this, _, w, cx| this.back(w, cx))),
            )
            .child(div().flex_1().min_w_0().truncate().child(title))
            .child(button("hide", "Done", cx).on_click(|_, w, cx| {
                w.blur(cx);
                w.dismiss_virtual_keyboard();
            }));
        let page = column().flex_1().child(header);
        if r.choosing {
            return page.child(self.models(cx));
        }
        if let Some(image) = &r.image {
            return page.child(
                img(image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        }
        if let Some(source) = &r.preview {
            return page.child(
                column()
                    .flex_1()
                    .id("preview")
                    .overflow_y_scroll()
                    .p(px(16.))
                    .gap(px(12.))
                    .child(copy("copy-preview", source.clone(), cx))
                    .child(div().font(typography::mono_font(cx)).child(source.clone())),
            );
        }
        if let Some(chat) = &r.chat {
            if r.actions.visible {
                return page.child(self.actions(chat, cx));
            }
            return page.child(self.chat(chat, w, cx));
        }
        if let Some(catalog) = &r.catalog {
            return page.child(self.catalog(catalog, cx));
        }
        page.child(
            div()
                .p(px(20.))
                .child(if r.listener.as_ref().is_some_and(|t| !t.is_ready()) {
                    "Connecting…"
                } else {
                    "Offline"
                }),
        )
    }

    fn model_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        button(
            "model",
            self.reader
                .route
                .as_ref()
                .map(model_name)
                .unwrap_or_else(|| "No models".into()),
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.reader.choosing = true;
            cx.notify();
        }))
    }

    fn models(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = column()
            .flex_1()
            .id("models")
            .overflow_y_scroll()
            .p(px(12.))
            .gap(px(8.));
        if let Some(models) = &self.reader.models {
            for (i, choice) in models.choices.iter().enumerate() {
                let mut routes = vec![choice.route.clone()];
                for effort in &choice.efforts {
                    let mut route = choice.route.clone();
                    if let Some(m) = &mut route.model {
                        m.reasoning_effort = Some(effort.clone());
                        if route != choice.route {
                            routes.push(route);
                        }
                    }
                }
                for (j, route) in routes.into_iter().enumerate() {
                    list = list.child(
                        button(
                            SharedString::from(format!("model-{i}-{j}")),
                            model_name(&route),
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reader.route = Some(route.clone());
                            this.reader.choosing = false;
                            cx.notify();
                        })),
                    );
                }
            }
        }
        list
    }

    fn catalog(&self, catalog: &ConversationPage, cx: &mut Context<Self>) -> impl IntoElement {
        let r = &self.reader;
        let query = r.search.read(cx).value().trim().to_lowercase();
        let mut page = column()
            .flex_1()
            .id("catalog")
            .overflow_y_scroll()
            .p(px(14.))
            .gap(px(10.))
            .when_some(r.branch.clone(), |p, b| p.child(b))
            .when(r.route.is_some(), |p| {
                p.child(self.model_button(cx)).child(
                    button("create", "New conversation", cx)
                        .on_click(cx.listener(|this, _, w, cx| this.enter(None, w, cx))),
                )
            })
            .child(row().justify_between().child("Search titles").child(
                button("refresh", "Refresh", cx).on_click(cx.listener(|this, _, _, cx| {
                    this.op(Op::Refresh, cx);
                })),
            ))
            .child(input::input(&r.search, cx).h(px(44.)));
        for (i, item) in catalog.conversations.iter().enumerate() {
            let key = (r.project.as_ref().unwrap().key.clone(), item.id.clone());
            let visible = r.visibility.get(&key).copied().unwrap_or(!item.hidden);
            if (query.is_empty() && !visible) || !item.title.to_lowercase().contains(&query) {
                continue;
            }
            let id = item.id.clone();
            let selected = key.clone();
            page = page.child(
                row()
                    .gap(px(6.))
                    .child(
                        button(("conversation", i), item.title.clone(), cx)
                            .min_w_0()
                            .flex_1()
                            .on_click(cx.listener(move |this, _, w, cx| {
                                if !visible {
                                    this.reader.visibility.insert(selected.clone(), true);
                                }
                                this.enter(Some(id.clone()), w, cx);
                            })),
                    )
                    .child(
                        button(("hide-row", i), if visible { "Hide" } else { "Show" }, cx)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.reader.visibility.insert(key.clone(), !visible);
                                cx.notify();
                            })),
                    ),
            );
        }
        page.when_some(catalog.next.clone(), |p, cursor| {
            p.child(
                button("more", "Load more", cx).on_click(cx.listener(move |this, _, _, cx| {
                    if this.op(Op::More(cursor.clone()), cx) {
                        this.reader.catalog.as_mut().unwrap().next = None;
                    }
                })),
            )
        })
    }

    fn chat(&self, chat: &Chat, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let r = &self.reader;
        let mut list = column()
            .id("transcript")
            .flex_1()
            .overflow_y_scroll()
            .track_scroll(&r.scroll)
            .p(px(12.))
            .gap(px(10.))
            .when(chat.older, |l| {
                l.child(button("older", "Older messages", cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.op(Op::Older, cx);
                    },
                )))
            });
        for (at, msg) in r.items.iter().enumerate() {
            let i = r.index.token(at);
            let source = r.index.source(at);
            let (role, body) = match msg {
                Item::User(text) | Item::Skill { original: text, .. } => ("You", text.clone()),
                Item::Answer(answer) => ("Assistant", answer.text.clone()),
                Item::Thinking(text) => ("Thinking", text.clone()),
                Item::Tool { label, .. } => ("Tool", label.clone()),
                Item::Notice(text) | Item::Progress(text) | Item::TurnOutcome(text) => {
                    ("Host", text.clone())
                }
                Item::Status(s) => ("Status", s.text(std::time::Instant::now(), |_, en| en).1),
                Item::ChildResult { summary, .. } => ("Task", summary.clone()),
                Item::Btw(exchange) => ("Side question", exchange.question.clone()),
            };
            let text = SharedString::from(body);
            let mut card = section(cx).child(row().justify_between().child(role).child(copy(
                ("copy", i),
                text.clone(),
                cx,
            )));
            if let Some(occ) = msg.remote_image().cloned() {
                card = card.child(button(("image", i), "View image", cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.op(
                            Op::Resource(source, occ.clone(), ResourceKind::ImagePng),
                            cx,
                        );
                    },
                )));
            }
            if let Item::Tool { detail, .. } = msg
                && let Some(occ) = detail.remote.clone()
            {
                card = card
                    .child(text)
                    .child(button(("inspect", i), "Preview", cx).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.op(Op::Resource(source, occ.clone(), ResourceKind::Preview), cx);
                        },
                    )));
            } else if role == "Assistant" {
                let prose = rich::prose(text, ("prose", i), w, cx);
                card = card.child(
                    r.markdown
                        .clone()
                        .view(base::TextView::markdown(("body", i), prose), cx),
                );
            } else {
                card = card.child(text);
            }
            list = list.child(card);
        }
        let mut page = column().flex_1().child(list);
        if r.uncertain {
            page = page.child(
                button("ack", "Delivery unknown. Review history, then dismiss.", cx).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.reader.uncertain = false;
                        cx.notify();
                    }),
                ),
            );
        }
        if let Some(key) = &r.confirm {
            let mut confirmation = section(cx).child(
                "Host requires session recovery. Continue without the original native session?",
            );
            for proceed in [false, true] {
                let original = key.clone();
                confirmation = confirmation.child(
                    button(
                        if proceed { "proceed" } else { "cancel" },
                        if proceed { "Continue" } else { "Cancel" },
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.op(
                            Op::Write(
                                Box::new(Intent::Confirm {
                                    original: original.clone(),
                                    proceed,
                                }),
                                vec![],
                            ),
                            cx,
                        ) {
                            this.reader.confirm = None;
                        }
                    })),
                );
            }
            return page.child(confirmation);
        }
        if r.pending.is_some() {
            return page.child(div().p(px(14.)).child("Waiting for host…"));
        }
        if !chat.controller {
            return page.child(button("take", "Observing · Take control", cx).on_click(
                cx.listener(|this, _, _, cx| this.write(Intent::TakeControl, None, cx)),
            ));
        }
        let mut bar = row()
            .gap(px(8.))
            .flex_wrap()
            .child(button("stop", "Stop", cx).on_click(
                cx.listener(|this, _, _, cx| this.write(Intent::Act(Action::StopAll), None, cx)),
            ));
        if r.route.is_some() && !r.uncertain {
            bar = bar.child(
                button("send", "Send", cx).on_click(cx.listener(|this, _, w, cx| {
                    let text = this.reader.composer.read(cx).text().to_string();
                    if !text.trim().is_empty()
                        && let Some(route) = this.reader.route.clone()
                    {
                        w.blur(cx);
                        w.dismiss_virtual_keyboard();
                        this.write(
                            Intent::Act(Action::Submit {
                                text: text.clone(),
                                route,
                                delivery: if this.reader.actions.asap {
                                    PromptDelivery::Asap
                                } else {
                                    PromptDelivery::AfterTurn
                                },
                            }),
                            Some(text),
                            cx,
                        );
                    }
                })),
            );
        }
        let label = if chat.review.is_some() || !chat.children.is_empty() {
            "Review".into()
        } else if !r.actions.files.is_empty() {
            format!("Files · {}", r.actions.files.len())
        } else if !chat.queue.is_empty() {
            format!("Queue · {}", chat.queue.len())
        } else {
            "Actions".into()
        };
        bar = bar.child(
            button("actions", label, cx).on_click(cx.listener(|this, _, w, cx| {
                w.blur(cx);
                w.dismiss_virtual_keyboard();
                this.reader.actions.visible = true;
                cx.notify();
            })),
        );
        page.child(
            column()
                .flex_shrink_0()
                .gap(px(6.))
                .p(px(8.))
                .child(self.model_button(cx))
                .child(input::textarea(&r.composer))
                .child(bar),
        )
    }
}

fn copy(id: impl Into<ElementId>, source: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let source = source.into();
    button(id, "Copy", cx).on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(source.to_string()))
    })
}
