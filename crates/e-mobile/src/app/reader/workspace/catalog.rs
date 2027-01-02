use super::*;
use chrono::{Local, NaiveDate};

fn date_label(date: Option<NaiveDate>, today: NaiveDate) -> String {
    match date {
        None => "Hidden on host".into(),
        Some(day) if day == today => "Today".into(),
        Some(day) => day.format("%b %-d, %Y").to_string(),
    }
}

fn history_line(above: bool, cx: &App) -> Div {
    div()
        .absolute()
        .left(px(7.5))
        .w(px(2.))
        .rounded_full()
        .bg(rgb(theme::colors(cx).activity_detail))
        .when(above, |v| v.top_0().bottom(relative(0.5)).mb(px(11.)))
        .when(!above, |v| v.bottom_0().top(relative(0.5)).mt(px(11.)))
}

impl Mobile {
    pub(super) fn catalog(
        &self,
        catalog: &ConversationPage,
        history: bool,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let r = &self.reader;
        let c = theme::colors(cx);
        let project = &r.project.as_ref().unwrap().key;
        let field = if history {
            &r.history_search
        } else {
            &r.search
        };
        let scroll = r.list_scroll(history);
        let query = field.read(cx).value().trim().to_lowercase();
        let mut page = column()
            .flex_1()
            .min_h_0()
            .id(if history { "history" } else { "catalog" })
            .overflow_y_scroll()
            .track_scroll(scroll)
            .px(px(16.))
            .pt(px(16.))
            .when_some(r.branch.clone(), |v, b| {
                v.child(
                    row()
                        .flex_none()
                        .mb(px(14.))
                        .gap(px(6.))
                        .text_color(rgb(c.text_secondary))
                        .child(glyph(Glyph::GitBranch, 15.))
                        .child(caption(b, cx).truncate()),
                )
            });
        let mut items = Vec::new();
        for (i, item) in catalog.conversations.iter().enumerate() {
            let key = (project.clone(), item.id.clone());
            let visible = r.visible(&key, item.hidden);
            if (history && visible)
                || (!history && !visible && query.is_empty())
                || (!query.is_empty() && !item.title.to_lowercase().contains(&query))
            {
                continue;
            }
            let hidden_at = if history {
                r.visibility.get(&key).copied().flatten()
            } else {
                None
            };
            items.push((i, item, visible, hidden_at));
        }
        items.sort_by_key(|(_, item, _, hidden_at)| (*hidden_at, item.activity_unix_ms));
        if !items.is_empty() {
            page = page.child(div().mt_auto());
        }
        if let Some(cursor) = catalog.next.clone() {
            page = page.child(
                action("more", "Load more", cx)
                    .flex_none()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.reader.catalog.is_some()
                            && this.op(Op::More(cursor.clone()), cx)
                            && let Some(catalog) = &mut this.reader.catalog
                        {
                            catalog.next = None;
                        }
                    })),
            );
        }
        let today = Local::now().date_naive();
        let day = |n: usize| items[n].3.map(|t| t.date_naive());
        for (n, &(i, item, visible, _)) in items.iter().enumerate() {
            let key = (project.clone(), item.id.clone());
            let selected = key.clone();
            let last = n + 1 == items.len();
            if history && (n == 0 || day(n) != day(n - 1)) {
                page = page.child(
                    caption(date_label(day(n), today), cx)
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .when(n > 0, |v| v.mt(px(20.))),
                );
            }
            let fallback = if visible || history {
                Glyph::MessageSquare
            } else {
                Glyph::EyeOff
            };
            let entry = target(("conversation", i), item.title.clone(), cx)
                .flex_1()
                .min_w_0()
                .py(px(14.))
                .child(self.conversation_marker(&key, fallback, false, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(CONDENSED)
                        .text_color(rgb(c.text))
                        .child(item.title.clone()),
                )
                .children(self.work_time(&key, cx))
                .when(history, |v| {
                    v.child(
                        row()
                            .w(px(44.))
                            .justify_center()
                            .text_color(rgb(c.text))
                            .child(glyph(Glyph::Plus, 20.)),
                    )
                })
                .on_click(cx.listener(move |this, _, w, cx| {
                    if !visible {
                        this.reader.visibility.insert(selected.clone(), None);
                    }
                    this.enter(Some(selected.1.clone()), w, cx);
                }));
            let mut line = row().relative().flex_none().child(entry);
            if history {
                line = line.child(history_line(true, cx));
                if !last && day(n) == day(n + 1) {
                    line = line.child(history_line(false, cx));
                }
            } else {
                let expanded = r.row_menu.as_ref().is_some_and(|(id, _)| id == &item.id);
                line = line.child(
                    icon(
                        ("conversation-menu", i),
                        "Conversation actions",
                        Glyph::Ellipsis,
                        cx,
                    )
                    .mr(px(-6.))
                    .aria_expanded(expanded)
                    .when(expanded, |v| v.text_color(rgb(c.accent)))
                    .on_click(cx.listener(
                        move |this, event: &ClickEvent, w, cx| {
                            dismiss(w, cx);
                            this.reader.row_menu = Some((key.1.clone(), event.position()));
                            cx.notify();
                        },
                    )),
                );
            }
            if !last {
                line = line.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left(px(if history { 25. } else { 0. }))
                        .right_0()
                        .h(px(1.))
                        .bg(rgb(c.surface)),
                );
            }
            page = page.child(line);
        }
        if items.is_empty() {
            let message = if !query.is_empty() {
                empty(
                    Glyph::Search,
                    "No matching titles",
                    "Try another search in the loaded conversations.",
                    cx,
                )
            } else if history {
                empty(
                    Glyph::RotateCcwClock,
                    "No hidden conversations",
                    "Conversations you hide will appear here.",
                    cx,
                )
            } else if !catalog.conversations.is_empty() {
                empty(
                    Glyph::EyeOff,
                    "Conversations hidden",
                    "Open history to restore a conversation.",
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
        let hint = if compact {
            "Search titles"
        } else if history {
            "Search hidden conversations"
        } else {
            "Search titles, including hidden"
        };
        let search = search(field, hint, cx).when(!history, |v| {
            v.child(
                icon(
                    "history-button",
                    "Conversation history",
                    Glyph::RotateCcwClock,
                    cx,
                )
                .on_click(cx.listener(|this, _, w, cx| {
                    cx.stop_propagation();
                    dismiss(w, cx);
                    this.reader.history = true;
                    this.reader
                        .history_search
                        .update(cx, |s, cx| s.set_value("", w, cx));
                    this.reader.history_scroll.scroll_to_bottom();
                    cx.notify();
                })),
            )
        });
        let create = if let Some(route) = &r.route {
            self.create_button(route, cx)
        } else {
            caption("No models available. You can still read conversations.", cx)
        };
        let bar = footer(cx)
            .border_t_0()
            .when(compact, |v| v.flex_row().items_center().py(px(4.)))
            .child(search.when(compact, |v| v.flex_1().min_w_0()))
            .child(create.when(compact, |v| v.flex_1().min_w_0()));
        column()
            .flex_1()
            .min_h_0()
            .child(page)
            .child(ScrollEdge::new(c.panel).tracked(scroll))
            .child(bar)
    }
}
