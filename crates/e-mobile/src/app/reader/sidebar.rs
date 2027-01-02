use super::*;
use e_native_ui::components::motion::mix;

#[derive(Default)]
pub(in crate::app) struct Sidebar {
    pub(in crate::app) manage: bool,
    pub(super) recent: Option<ConversationPage>,
    collapsed: bool,
    scroll: ScrollHandle,
}

impl Mobile {
    pub(super) fn activity_marker(
        &self,
        key: &WorkspaceKey,
        id: &str,
        size: f32,
        busy: bool,
        cx: &App,
    ) -> Option<Div> {
        use e_runtime::session_activity::Activity;
        let state = self.activity.get(Some(key), id).map(|a| a.state());
        let label = match state {
            Some(Activity::Failed) => {
                return Some(div().child(
                    glyph(Glyph::TriangleAlert, size).text_color(rgb(theme::colors(cx).error)),
                ));
            }
            Some(Activity::Blocked) => "Waiting for input",
            Some(Activity::Background) => "Background",
            Some(Activity::Working) => "Working",
            _ if busy => "Working",
            _ => return None,
        };
        Some(
            div().child(
                self.message_clock
                    .spinner(size, cx)
                    .id("activity-status")
                    .aria_label(label),
            ),
        )
    }

    pub(super) fn conversation_marker(
        &self,
        key: &(WorkspaceKey, String),
        fallback: Glyph,
        busy: bool,
        cx: &App,
    ) -> Div {
        let c = theme::colors(cx);
        let todo = self.reader.todos.contains(key);
        let activity = self.activity_marker(&key.0, &key.1, if todo { 9. } else { 16. }, busy, cx);
        let slot = row().flex_none().size(px(17.)).justify_center();
        if todo {
            slot.child(e_native_ui::content::activity::compact::marker(
                glyph(Glyph::Todo, 17.).text_color(rgb(c.warning)),
                activity.map(|indicator| (indicator, rgb(c.panel))),
            ))
        } else if let Some(indicator) = activity {
            slot.child(indicator)
        } else {
            slot.child(glyph(fallback, 17.).text_color(rgb(c.text_secondary)))
        }
    }

    pub(super) fn work_time(&self, key: &(WorkspaceKey, String), cx: &App) -> Option<Div> {
        let seconds = self.activity.get(Some(&key.0), &key.1)?.working_seconds()?;
        Some(
            e_native_ui::content::activity::elapsed(
                e_runtime::format_duration_ms(seconds.saturating_mul(1000)),
                cx,
            )
            .font(typography::mono_font(cx))
            .text_size(px(12.))
            .ml_0(),
        )
    }

    pub(in crate::app) fn sidebar(&self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.sidebar.manage || self.connect.adding || self.devices.outgoing.is_empty() {
            return self.devices(true, w, cx);
        }
        let c = theme::colors(cx);
        let r = &self.reader;
        let query = r.search.read(cx).value().trim().to_lowercase();
        let mut tree = column()
            .flex_1()
            .id("project-tree")
            .track_scroll(&self.sidebar.scroll)
            .overflow_y_scroll()
            .pb(px(12.));
        for (i, project) in self.devices.projects.iter().enumerate() {
            let active = r.project.as_ref().is_some_and(|p| p.key == project.key);
            let open = active && (!self.sidebar.collapsed || !query.is_empty());
            let online = project.path.is_some() && !project.reconnecting;
            let entry = project.clone();
            let mut line = row().flex_none().gap(px(4.)).child(
                target(("project", i), project.label.clone(), cx)
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .px(px(5.))
                    .aria_expanded(open)
                    .text_size(px(14.))
                    .text_color(rgb(if online { c.text } else { c.text_secondary }))
                    .child(
                        glyph(
                            if open {
                                Glyph::ChevronDown
                            } else {
                                Glyph::ChevronRight
                            },
                            14.,
                        )
                        .text_color(rgb(c.text_secondary)),
                    )
                    .child(
                        glyph(if online { Glyph::Folder } else { Glyph::Unplug }, 16.)
                            .text_color(rgb(c.text_secondary)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(project.label.clone()),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        dismiss(w, cx);
                        if !online {
                            this.sidebar.manage = true;
                            cx.notify();
                        } else if active {
                            this.sidebar.collapsed = !open;
                            cx.notify();
                        } else {
                            this.browse(entry.clone(), w, cx);
                        }
                    })),
            );
            if active && online && r.chat.is_some() {
                let entry = project.clone();
                line = line.child(
                    icon(
                        "browse-project",
                        "Browse conversations",
                        Glyph::MessageSquare,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, w, cx| this.browse(entry.clone(), w, cx))),
                );
            }
            tree = tree.child(line);
            if !open || !online {
                continue;
            }
            let active_chat = r.chat.as_ref();
            let mut entries = Vec::new();
            let mut current = active_chat;
            if let Some(page) = r.catalog.as_ref().or(self.sidebar.recent.as_ref()) {
                for item in &page.conversations {
                    if current.is_some_and(|chat| chat.id == item.id) {
                        entries.push((item.id.clone(), item.title.clone(), true));
                        current = None;
                        continue;
                    }
                    let visible = r.visible(&(project.key.clone(), item.id.clone()), item.hidden);
                    if visible || !query.is_empty() {
                        entries.push((item.id.clone(), item.title.clone(), false));
                    }
                }
            }
            if let Some(chat) = current {
                entries.push((chat.id.clone(), chat.title.clone(), true));
            }
            let mut found = false;
            for (j, (id, title, selected)) in entries.into_iter().enumerate() {
                if !title.to_lowercase().contains(&query) {
                    continue;
                }
                found = true;
                let key = (project.key.clone(), id.clone());
                let busy = selected && active_chat.is_some_and(|chat| chat.busy);
                let draft = r.drafts.contains_key(&key);
                let entry = target(("recent", j), title.clone(), cx)
                    .flex_1()
                    .min_w_0()
                    .relative()
                    .px(px(10.))
                    .gap(px(9.))
                    .aria_selected(selected)
                    .text_size(px(14.))
                    .text_color(rgb(c.text))
                    .when(selected, |v| {
                        v.bg(mix(c.panel, c.text, 0.13)).child(
                            div()
                                .absolute()
                                .left_0()
                                .w(px(3.))
                                .h(px(20.))
                                .rounded_full()
                                .bg(rgb(c.accent)),
                        )
                    })
                    .child(self.conversation_marker(
                        &key,
                        if draft {
                            Glyph::Pencil
                        } else {
                            Glyph::MessageSquare
                        },
                        busy,
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(workspace::CONDENSED)
                            .truncate()
                            .child(title),
                    )
                    .children(self.work_time(&key, cx))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if !selected {
                            this.reader.visibility.insert(key.clone(), None);
                            this.enter(Some(id.clone()), w, cx);
                        }
                    }));
                tree = tree.child(
                    row()
                        .flex_none()
                        .ml(px(12.))
                        .border_l_1()
                        .border_color(rgb(c.border).opacity(0.65))
                        .pl(px(6.))
                        .child(entry),
                );
            }
            if !found && !query.is_empty() {
                tree = tree.child(form::description("No matches", cx).ml(px(32.)).py(px(8.)));
            }
        }
        column()
            .flex_1()
            .px(px(12.))
            .gap(px(8.))
            .child(
                row()
                    .flex_none()
                    .min_h(px(50.))
                    .justify_between()
                    .child(connect::page_title("Workspace"))
                    .child(
                        icon("manage", "Devices", Glyph::Globe, cx).on_click(cx.listener(
                            |this, _, w, cx| {
                                dismiss(w, cx);
                                this.sidebar.manage = true;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .when(r.chat.is_some(), |v| {
                v.child(search(&r.search, "Search conversations", cx))
            })
            .child(form::section("Projects", cx).mt(px(6.)))
            .child(tree)
            .child(ScrollEdge::new(c.panel).tracked(&self.sidebar.scroll))
    }
}
