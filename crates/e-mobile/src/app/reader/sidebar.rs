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
    pub(super) fn todo_mark(cx: &App) -> Div {
        let color = rgb(theme::colors(cx).warning);
        div()
            .flex_none()
            .rounded(px(6.))
            .px(px(7.))
            .py(px(3.))
            .bg(color.opacity(0.12))
            .text_color(color)
            .text_size(px(12.))
            .child("To do")
    }

    pub(super) fn activity_label(&self, key: &WorkspaceKey, id: &str, cx: &App) -> Option<Div> {
        use e_runtime::session_activity::Activity;
        let reading = self.activity.get(Some(key), id)?;
        let c = theme::colors(cx);
        let (state, color) = match reading.state() {
            Activity::Idle => return None,
            Activity::Working => ("Working", c.accent),
            Activity::Background => ("Background", c.text_secondary),
            Activity::Blocked => ("Waiting", c.warning),
            Activity::Failed => ("Failed", c.error),
        };
        let label = match reading.working_seconds().filter(|s| *s > 0) {
            Some(s) => format!(
                "{state} · {}",
                e_runtime::format_duration_ms(s.saturating_mul(1000))
            ),
            None => state.to_owned(),
        };
        Some(
            caption(label, cx)
                .text_size(px(12.))
                .text_color(rgb(color))
                .truncate(),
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
                    let visible = r
                        .visibility
                        .get(&(project.key.clone(), item.id.clone()))
                        .copied()
                        .unwrap_or(!item.hidden);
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
                let activity = self.activity_label(&project.key, &id, cx);
                let busy =
                    activity.is_none() && selected && active_chat.is_some_and(|chat| chat.busy);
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
                    .child(row().w(px(16.)).justify_center().child(if busy {
                        glyph(Glyph::LoaderCircle, 14.)
                            .text_color(rgb(c.warning))
                            .into_any_element()
                    } else if draft {
                        glyph(Glyph::Pencil, 13.)
                            .text_color(rgb(c.text_secondary))
                            .into_any_element()
                    } else {
                        div()
                            .size(px(5.))
                            .rounded_full()
                            .bg(rgb(c.text_muted))
                            .into_any_element()
                    }))
                    .child(
                        column()
                            .min_w_0()
                            .flex_1()
                            .child(div().truncate().child(title))
                            .children(activity),
                    )
                    .when(r.todos.contains(&key), |v| v.child(Self::todo_mark(cx)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if !selected {
                            this.reader.visibility.insert(key.clone(), true);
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
