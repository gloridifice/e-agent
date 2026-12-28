use super::*;

mod picker;
pub(super) use picker::ModelPicker;
use picker::agent_mark;

const READING_WIDTH: f32 = 760.;

impl Mobile {
    fn todo_button(
        &self,
        key: (WorkspaceKey, String),
        in_menu: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let marked = self.reader.todos.contains(&key);
        let c = theme::colors(cx);
        let label = if marked {
            "Clear to-do"
        } else {
            "Mark as to-do"
        };
        target("toggle-todo", label, cx)
            .aria_selected(marked)
            .px(px(10.))
            .gap(px(6.))
            .text_color(rgb(if marked {
                c.warning
            } else if in_menu {
                c.text
            } else {
                c.text_secondary
            }))
            .child(glyph(
                if marked {
                    Glyph::CircleCheck
                } else {
                    Glyph::Circle
                },
                16.,
            ))
            .child(if in_menu { label } else { "To do" })
            .when(!in_menu, |v| v.text_size(px(14.)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.reader.row_menu = None;
                if !this.reader.todos.remove(&key) {
                    this.reader.todos.insert(key.clone());
                }
                cx.notify();
            }))
    }

    fn conversation_menu(&self, id: &str, cx: &Context<Self>) -> Option<Div> {
        let r = &self.reader;
        let item = r
            .catalog
            .as_ref()?
            .conversations
            .iter()
            .find(|item| item.id == id)?;
        let key = (r.project.as_ref()?.key.clone(), item.id.clone());
        let visible = r.visibility.get(&key).copied().unwrap_or(!item.hidden);
        let (label, symbol) = if visible {
            ("Hide conversation", Glyph::EyeOff)
        } else {
            ("Show conversation", Glyph::Eye)
        };
        let body = column()
            .px(px(12.))
            .pb(px(16.))
            .gap(px(4.))
            .child(
                caption(item.title.clone(), cx)
                    .truncate()
                    .mx(px(10.))
                    .my(px(10.)),
            )
            .child(self.todo_button(key.clone(), true, cx))
            .child(
                target("row-visibility", label, cx)
                    .px(px(10.))
                    .gap(px(6.))
                    .child(glyph(symbol, 16.))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.reader.visibility.insert(key.clone(), !visible);
                        this.reader.row_menu = None;
                        cx.notify();
                    })),
            );
        Some(self.sheet("Conversation", body, cx))
    }

    fn zoom_image(&mut self, factor: f32, center: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let r = &mut self.reader;
        let zoom = (r.zoom * factor).clamp(1., 8.);
        let bounds = r.image_scroll.bounds();
        let anchor = center.unwrap_or_else(|| bounds.center()) - bounds.origin;
        let offset = r.image_scroll.offset();
        r.image_scroll
            .set_offset(anchor + (offset - anchor) * (zoom / r.zoom));
        r.zoom = zoom;
        cx.notify();
    }

    pub(in crate::app) fn workspace(
        &self,
        screen: Page,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let r = &self.reader;
        let c = theme::colors(cx);
        let preview = screen == Page::Preview;
        let chat = r.chat.as_ref().filter(|_| screen == Page::Chat);
        let catalog = r
            .catalog
            .as_ref()
            .or(self.sidebar.recent.as_ref())
            .filter(|_| screen == Page::Catalog);
        let title = if preview {
            "Preview".into()
        } else if let Some(chat) = chat {
            self.chat_title(chat)
        } else {
            r.project.as_ref().unwrap().label.clone()
        };
        let main = !preview && !r.actions.visible;
        let mut header = row()
            .flex_shrink_0()
            .px(px(4.))
            .h(px(50.))
            .border_b_1()
            .border_color(rgb(c.surface))
            .child(
                icon("back", "Back", Glyph::ArrowLeft, cx)
                    .on_click(cx.listener(|this, _, w, cx| this.back(w, cx))),
            )
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .child(heading(title).truncate())
                    .children(chat.filter(|_| main).and_then(|chat| {
                        self.activity_label(&r.project.as_ref()?.key, &chat.id, cx)
                    })),
            );
        if main && let (Some(project), Some(chat)) = (&r.project, chat) {
            header =
                header.child(self.todo_button((project.key.clone(), chat.id.clone()), false, cx));
        }
        if preview && r.image.is_some() {
            header = header
                .child(
                    icon("zoom-out", "Zoom out", Glyph::Minus, cx)
                        .on_click(cx.listener(|this, _, _, cx| this.zoom_image(0.5, None, cx))),
                )
                .child(
                    action("zoom-fit", format!("{:.0}%", r.zoom * 100.), cx).on_click(cx.listener(
                        |this, _, _, cx| this.zoom_image(1. / this.reader.zoom, None, cx),
                    )),
                )
                .child(
                    icon("zoom-in", "Zoom in", Glyph::Plus, cx)
                        .on_click(cx.listener(|this, _, _, cx| this.zoom_image(2., None, cx))),
                );
        }
        if w.insets().ime.bottom > px(0.) {
            header = header.child(
                icon("hide", "Dismiss keyboard", Glyph::Keyboard, cx)
                    .on_click(|_, w, cx| dismiss(w, cx)),
            );
        }
        if main && catalog.is_some() {
            header = header.child(icon("refresh", "Refresh", Glyph::RefreshCw, cx).on_click(
                cx.listener(|this, _, _, cx| {
                    this.op(Op::ReloadCatalog, cx);
                }),
            ));
        } else if preview
            && let Some(text) = &r.preview
            && let Some(at) = r.resource.and_then(|source| r.index.current(source))
        {
            header = header.child(
                self.copy_button(at, text.clone().into(), None, cx)
                    .justify_center()
                    .mr(px(10.)),
            );
        }
        let page = column()
            .relative()
            .flex_1()
            .min_w_0()
            .items_center()
            .child(header.w_full());
        let page = if preview && let Some(image) = &r.image {
            page.child(
                div()
                    .w_full()
                    .id("image-viewer")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_scroll()
                    .track_scroll(&r.image_scroll)
                    .on_pinch(cx.listener(|this, e: &PinchEvent, _, cx| {
                        this.zoom_image(1. + e.delta, Some(e.position), cx)
                    }))
                    .child(
                        img(image.clone())
                            .flex_none()
                            .size(relative(r.zoom))
                            .object_fit(ObjectFit::Contain),
                    ),
            )
        } else if preview && let Some(source) = &r.preview {
            page.child(
                column()
                    .w_full()
                    .max_w(px(READING_WIDTH))
                    .flex_1()
                    .id("preview")
                    .overflow_y_scroll()
                    .p(px(16.))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(14.))
                            .line_height(px(21.))
                            .font(typography::mono_font(cx))
                            .child(source.clone()),
                    ),
            )
        } else if let Some(chat) = chat {
            page.child(self.chat(chat, w, cx).w_full().max_w(px(READING_WIDTH)))
        } else if let Some(catalog) = catalog {
            let inset = w.insets().effective();
            let compact = w.viewport_size().height - inset.top - inset.bottom < px(260.);
            page.child(
                column()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .max_w(px(READING_WIDTH))
                    .child(self.catalog(catalog, compact, cx)),
            )
        } else {
            let key = &r.project.as_ref().unwrap().key;
            let host = self
                .devices
                .outgoing
                .iter()
                .find(|host| host.server == key.server);
            let retry = host.is_some_and(|host| host.trusted && !host.connected);
            let status = if r.reconnect.is_some() || r.listener.is_some() && r.chat_id.is_some() {
                empty(
                    Glyph::RefreshCw,
                    "Reconnecting…",
                    if r.composer.read(cx).text().len() == 0 && r.actions.files.is_empty() {
                        "Waiting for the host."
                    } else {
                        "Your draft is still here."
                    },
                    cx,
                )
            } else if r.listener.is_some() {
                empty(Glyph::Hourglass, "Connecting…", "Waiting for the host.", cx)
            } else if retry || self.mounted_project().is_some() {
                empty(
                    Glyph::Unplug,
                    "Connection lost",
                    "Reconnect to see the latest messages.",
                    cx,
                )
            } else {
                empty(Glyph::Unplug, "Offline", "Check access in Devices.", cx)
            };
            let status = status.when(
                retry || (r.listener.is_none() && self.mounted_project().is_some()),
                |status| {
                    status.child(
                        primary(
                            "retry-workspace",
                            if host.is_some_and(|h| h.reconnecting) {
                                "Retry now"
                            } else {
                                "Reconnect"
                            },
                            cx,
                        )
                        .mt(px(8.))
                        .on_click(cx.listener(|this, _, w, cx| this.retry_workspace(w, cx))),
                    )
                },
            );
            page.child(
                column()
                    .w_full()
                    .id("status")
                    .flex_1()
                    .overflow_y_scroll()
                    .child(status.my_auto()),
            )
        };
        page.when(preview, |page| {
            page.child(
                footer(cx).w_full().max_w(px(READING_WIDTH)).child(
                    touch_button("preview-back", Variant::Default, cx)
                        .aria_label("Back to conversation")
                        .child(glyph(Glyph::ArrowLeft, 18.))
                        .child("Back")
                        .on_click(cx.listener(|this, _, w, cx| this.back(w, cx))),
                ),
            )
        })
        .children(
            r.row_menu
                .as_deref()
                .and_then(|id| self.conversation_menu(id, cx)),
        )
        .when_some(r.choosing.as_ref(), |page, picker| {
            page.child(self.model_sheet(picker, w, cx))
        })
        .when(r.actions.visible && !preview, |page| {
            page.child(self.sheet("Attachments", self.attachments(cx), cx))
        })
    }

    pub(super) fn model_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        let label = self
            .reader
            .route
            .as_ref()
            .map(model_name)
            .unwrap_or_else(|| "No models".into());
        let accessible = self.reader.route.as_ref().map_or_else(
            || label.clone(),
            |route| format!("{} · {label}", route.backend.display_name()),
        );
        target("model", format!("Choose a model: {accessible}"), cx)
            .flex_shrink(1.)
            .text_size(px(14.))
            .text_color(rgb(theme::colors(cx).text_secondary))
            .gap(px(6.))
            .when_some(self.reader.route.as_ref(), |v, route| {
                v.child(
                    agent_mark(route.backend, 17.)
                        .text_color(rgb(theme::colors(cx).text_secondary)),
                )
            })
            .child(div().min_w_0().truncate().child(label))
            .child(picker::caret())
            .on_click(cx.listener(|this, _, w, cx| this.choose_model(w, cx)))
    }

    fn catalog(
        &self,
        catalog: &ConversationPage,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let r = &self.reader;
        let c = theme::colors(cx);
        let query = r.search.read(cx).value().trim().to_lowercase();
        let mut page = column()
            .flex_1()
            .id("catalog")
            .overflow_y_scroll()
            .track_scroll(&r.catalog_scroll)
            .p(px(16.))
            .when_some(r.branch.clone(), |v, b| {
                v.child(
                    row()
                        .flex_shrink_0()
                        .mb(px(14.))
                        .gap(px(6.))
                        .text_color(rgb(c.text_secondary))
                        .child(glyph(Glyph::GitBranch, 15.))
                        .child(caption(b, cx).truncate()),
                )
            });
        let mut found = false;
        for (i, item) in catalog.conversations.iter().enumerate() {
            let key = (r.project.as_ref().unwrap().key.clone(), item.id.clone());
            let visible = r.visibility.get(&key).copied().unwrap_or(!item.hidden);
            if (query.is_empty() && !visible) || !item.title.to_lowercase().contains(&query) {
                continue;
            }
            found = true;
            let id = item.id.clone();
            let selected = key.clone();
            page = page.child(
                row()
                    .flex_shrink_0()
                    .gap(px(6.))
                    .border_b_1()
                    .border_color(rgb(c.surface))
                    .child(
                        target(("conversation", i), item.title.clone(), cx)
                            .flex_1()
                            .py(px(14.))
                            .text_color(rgb(c.text_secondary))
                            .child(glyph(
                                if visible {
                                    Glyph::MessageSquare
                                } else {
                                    Glyph::EyeOff
                                },
                                17.,
                            ))
                            .child(
                                column()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(rgb(if visible {
                                        c.text
                                    } else {
                                        c.text_secondary
                                    }))
                                    .child(item.title.clone())
                                    .children(self.activity_label(&key.0, &item.id, cx)),
                            )
                            .on_click(cx.listener(move |this, _, w, cx| {
                                if !visible {
                                    this.reader.visibility.insert(selected.clone(), true);
                                }
                                this.enter(Some(id.clone()), w, cx);
                            })),
                    )
                    .when(r.todos.contains(&key), |v| v.child(Self::todo_mark(cx)))
                    .child(
                        icon(
                            ("conversation-menu", i),
                            "Conversation actions",
                            Glyph::Ellipsis,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, w, cx| {
                            dismiss(w, cx);
                            this.reader.row_menu = Some(key.1.clone());
                            cx.notify();
                        })),
                    ),
            );
        }
        if !found {
            let message = if !query.is_empty() {
                empty(
                    Glyph::Search,
                    "No matching titles",
                    "Try another search in the loaded conversations.",
                    cx,
                )
            } else if !catalog.conversations.is_empty() {
                empty(
                    Glyph::EyeOff,
                    "Conversations hidden",
                    "Search for a title to show it again.",
                    cx,
                )
            } else {
                empty(
                    Glyph::MessageSquare,
                    "No conversations yet",
                    "Conversations in this project will appear here.",
                    cx,
                )
            };
            page = page.child(message.my_auto());
        }
        let list = page.when_some(catalog.next.clone(), |p, cursor| {
            p.child(
                action("more", "Load more", cx).on_click(cx.listener(move |this, _, _, cx| {
                    if this.op(Op::More(cursor.clone()), cx) {
                        this.reader.catalog.as_mut().unwrap().next = None;
                    }
                })),
            )
        });
        let hint = if compact {
            "Search titles"
        } else {
            "Search titles, including hidden"
        };
        let create = if let Some(route) = &r.route {
            self.create_button(route, cx)
        } else {
            caption("No models available. You can still read conversations.", cx)
        };
        let bar = footer(cx)
            .when(compact, |v| v.flex_row().items_center().py(px(4.)))
            .child(search(&r.search, hint, cx).when(compact, |v| v.flex_1().min_w_0()))
            .child(create.when(compact, |v| v.flex_1().min_w_0()));
        column()
            .flex_1()
            .child(list)
            .child(ScrollEdge::new(c.panel).tracked(&r.catalog_scroll))
            .child(bar)
    }
}

fn footer(cx: &App) -> Div {
    column()
        .flex_shrink_0()
        .border_t_1()
        .border_color(rgb(theme::colors(cx).surface))
        .px(px(16.))
        .py(px(10.))
        .gap(px(10.))
}
