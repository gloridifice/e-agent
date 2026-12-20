use super::*;

impl Mobile {
    pub(in crate::app) fn workspace(&self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let r = &self.reader;
        let c = theme::colors(cx);
        let preview = r.preview.is_some() || r.image.is_some();
        let title = if r.choosing {
            "Choose a model".into()
        } else if preview {
            "Preview".into()
        } else if r.actions.visible {
            "Session actions".into()
        } else if let Some(chat) = &r.chat {
            chat.title.clone()
        } else {
            r.project.as_ref().unwrap().label.clone()
        };
        let main = !r.choosing && !preview && !r.actions.visible;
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
            .child(heading(title).flex_1().truncate());
        if w.insets().ime.bottom > px(0.) {
            header = header.child(
                icon("hide", "Dismiss keyboard", Glyph::Keyboard, cx)
                    .on_click(|_, w, cx| dismiss(w, cx)),
            );
        }
        if main && r.catalog.is_some() {
            header = header.child(icon("refresh", "Refresh", Glyph::RefreshCw, cx).on_click(
                cx.listener(|this, _, _, cx| {
                    this.op(Op::Refresh, cx);
                }),
            ));
        } else if main
            && r.chat
                .as_ref()
                .is_some_and(|chat| chat.controller && chat.busy)
            && r.pending.is_none()
            && r.confirm.is_none()
        {
            header = header.child(
                action("stop", "Stop", cx)
                    .text_color(rgb(c.error))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.write(Intent::Act(Action::StopAll), None, cx)
                    })),
            );
        } else if !r.choosing
            && let Some(source) = &r.preview
        {
            header = header.child(copy("copy-preview", source.clone(), cx));
        }
        let page = column().flex_1().child(header);
        if r.choosing {
            return page.child(self.models(cx));
        }
        if let Some(image) = &r.image {
            return page.child(
                div().flex_1().min_h_0().child(
                    img(image.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                ),
            );
        }
        if let Some(source) = &r.preview {
            return page.child(
                column()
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
        page.child(if r.listener.as_ref().is_some_and(|t| !t.is_ready()) {
            empty(Glyph::Hourglass, "Connecting…", "Waiting for the host.", cx)
        } else {
            empty(
                Glyph::Unplug,
                "Offline",
                "Go back to Devices to reconnect.",
                cx,
            )
        })
    }

    pub(super) fn model_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        let label = self
            .reader
            .route
            .as_ref()
            .map(model_name)
            .unwrap_or_else(|| "No models".into());
        target("model", format!("Choose a model: {label}"), cx)
            .flex_shrink(1.)
            .text_size(px(14.))
            .text_color(rgb(theme::colors(cx).text_secondary))
            .when(self.reader.catalog.is_some(), |v| {
                v.child(glyph(Glyph::Cpu, 15.))
            })
            .child(div().min_w_0().truncate().child(label))
            .child(glyph(Glyph::ChevronDown, 14.))
            .on_click(cx.listener(|this, _, w, cx| {
                dismiss(w, cx);
                this.reader.choosing = true;
                cx.notify();
            }))
    }

    fn models(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = theme::colors(cx);
        let mut list = column()
            .flex_1()
            .id("models")
            .overflow_y_scroll()
            .p(px(16.));
        let Some(models) = self
            .reader
            .models
            .as_ref()
            .filter(|m| !m.choices.is_empty())
        else {
            return list.child(empty(
                Glyph::Cpu,
                "No models available",
                "This host hasn’t offered a model.",
                cx,
            ));
        };
        let mut previous = None;
        for (i, choice) in models.choices.iter().enumerate() {
            let specific = choice.route.model.is_some();
            if previous != Some(specific) {
                list = list.child(
                    form::section(if specific { "Models" } else { "Agent defaults" }, cx)
                        .when(previous.is_some(), |v| v.mt(px(16.))),
                );
                previous = Some(specific);
            }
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
                let label = model_name(&route);
                let selected = self.reader.route.as_ref() == Some(&route);
                list = list.child(
                    target(
                        SharedString::from(format!("model-{i}-{j}")),
                        label.clone(),
                        cx,
                    )
                    .py(px(14.))
                    .aria_selected(selected)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_color(rgb(c.text))
                            .child(label),
                    )
                    .when(selected, |v| {
                        v.child(glyph(Glyph::Check, 19.).text_color(rgb(c.accent)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.reader.route = Some(route.clone());
                        this.reader.choosing = false;
                        cx.notify();
                    })),
                );
            }
        }
        list
    }

    fn catalog(&self, catalog: &ConversationPage, cx: &mut Context<Self>) -> impl IntoElement {
        let r = &self.reader;
        let c = theme::colors(cx);
        let query = r.search.read(cx).value().trim().to_lowercase();
        let mut page = column()
            .flex_1()
            .id("catalog")
            .overflow_y_scroll()
            .p(px(16.))
            .when_some(r.branch.clone(), |v, b| {
                v.child(
                    row()
                        .mb(px(14.))
                        .gap(px(6.))
                        .text_color(rgb(c.text_secondary))
                        .child(glyph(Glyph::GitBranch, 15.))
                        .child(caption(b, cx)),
                )
            })
            .when_else(
                r.route.is_some(),
                |v| {
                    v.child(
                        row()
                            .flex_none()
                            .gap(px(12.))
                            .child(div().flex_1().min_w_0().child(self.model_button(cx)))
                            .child(
                                touch_button("create", Variant::Primary, cx)
                                    .aria_label("New conversation")
                                    .child(glyph(Glyph::Plus, 16.))
                                    .child("New conversation")
                                    .on_click(
                                        cx.listener(|this, _, w, cx| this.enter(None, w, cx)),
                                    ),
                            ),
                    )
                },
                |v| {
                    v.child(
                        caption("No models available. You can still read conversations.", cx)
                            .mb(px(14.)),
                    )
                },
            )
            .child(
                search(&r.search, "Search titles, including hidden", cx)
                    .mt(px(14.))
                    .mb(px(10.)),
            );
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
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(rgb(if visible {
                                        c.text
                                    } else {
                                        c.text_secondary
                                    }))
                                    .child(item.title.clone()),
                            )
                            .on_click(cx.listener(move |this, _, w, cx| {
                                if !visible {
                                    this.reader.visibility.insert(selected.clone(), true);
                                }
                                this.enter(Some(id.clone()), w, cx);
                            })),
                    )
                    .child(
                        action(("hide-row", i), if visible { "Hide" } else { "Show" }, cx)
                            .text_size(px(14.))
                            .text_color(rgb(if visible { c.text_secondary } else { c.accent }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.reader.visibility.insert(key.clone(), !visible);
                                cx.notify();
                            })),
                    ),
            );
        }
        if !found {
            page = page.child(if !query.is_empty() {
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
            });
        }
        page.when_some(catalog.next.clone(), |p, cursor| {
            p.child(
                action("more", "Load more", cx).on_click(cx.listener(move |this, _, _, cx| {
                    if this.op(Op::More(cursor.clone()), cx) {
                        this.reader.catalog.as_mut().unwrap().next = None;
                    }
                })),
            )
        })
    }
}
