use super::*;
use e_native_ui::components::surface::Surface;

impl Mobile {
    fn message(&self, at: usize, msg: &Item, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let r = &self.reader;
        let c = theme::colors(cx);
        let i = r.index.token(at);
        let source = r.index.source(at);
        let (symbol, body) = match msg {
            Item::User(text) | Item::Skill { original: text, .. } => (None, text.clone()),
            Item::Answer(answer) => (None, answer.text.clone()),
            Item::Thinking(text) => (Some(Glyph::Hourglass), text.clone()),
            Item::Tool { label, .. } => (Some(Glyph::SquareTerminal), label.clone()),
            Item::Notice(text) => (Some(Glyph::CircleAlert), text.clone()),
            Item::Progress(text) | Item::TurnOutcome(text) => (Some(Glyph::Info), text.clone()),
            Item::Status(s) => (
                Some(Glyph::Info),
                s.text(std::time::Instant::now(), |_, en| en).1,
            ),
            Item::ChildResult { summary, .. } => (Some(Glyph::Workflow), summary.clone()),
            Item::Btw(exchange) => (Some(Glyph::MessageSquare), exchange.question.clone()),
        };
        let text = SharedString::from(body);
        let mut tools = row().flex_shrink_0().flex_wrap();
        if let Some(occ) = msg.remote_image().cloned() {
            tools = tools.child(action(("image", i), "View image", cx).on_click(cx.listener(
                move |this, _, w, cx| {
                    dismiss(w, cx);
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
            tools = tools.child(action(("inspect", i), "Preview", cx).on_click(cx.listener(
                move |this, _, w, cx| {
                    dismiss(w, cx);
                    this.op(Op::Resource(source, occ.clone(), ResourceKind::Preview), cx);
                },
            )));
        }
        tools = tools.child(copy(("copy", i), text.clone(), cx));
        let block = column().flex_shrink_0();
        if let Some(symbol) = symbol {
            return block.child(
                row()
                    .gap(px(8.))
                    .text_color(rgb(c.text_secondary))
                    .child(glyph(symbol, 16.))
                    .child(caption(text, cx).flex_1())
                    .child(tools),
            );
        }
        if matches!(msg, Item::Answer(_)) {
            let prose = rich::prose(text, ("prose", i), w, cx);
            block
                .child(
                    r.markdown
                        .clone()
                        .view(base::TextView::markdown(("body", i), prose), cx),
                )
                .child(tools)
        } else {
            block
                .items_end()
                .child(
                    div()
                        .max_w(relative(0.86))
                        .bubble(cx)
                        .px(px(15.))
                        .py(px(10.))
                        .line_height(px(23.))
                        .child(text),
                )
                .child(tools)
        }
    }

    pub(super) fn chat(&self, chat: &Chat, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let r = &self.reader;
        let c = theme::colors(cx);
        // Keep one child per projected row for logical scroll restoration.
        let list = column()
            .id("transcript")
            .flex_1()
            .overflow_y_scroll()
            .track_scroll(&r.scroll)
            .p(px(16.))
            .gap(px(10.))
            .when(chat.older, |v| {
                v.child(action("older", "Older messages", cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.op(Op::Older, cx);
                    },
                )))
            })
            .when(!chat.older && r.items.is_empty(), |v| {
                v.child(
                    empty(
                        Glyph::MessageSquare,
                        "Start a conversation",
                        if !chat.controller {
                            "Take control to send a message."
                        } else if r.route.is_none() {
                            "No model is available on this host."
                        } else {
                            "Ask a question or describe a task."
                        },
                        cx,
                    )
                    .my_auto(),
                )
            })
            .children(
                r.items
                    .iter()
                    .enumerate()
                    .map(|(at, msg)| self.message(at, msg, w, cx)),
            );
        let page = column().flex_1().min_h_0().child(list);
        let mut dock = column()
            .id("chat-dock")
            .flex_none()
            .max_h(relative(0.9))
            .overflow_y_scroll();
        if r.uncertain {
            dock =
                dock.child(
                    row()
                        .flex_shrink_0()
                        .px(px(16.))
                        .py(px(6.))
                        .gap(px(8.))
                        .bg(rgb(c.warning).opacity(0.08))
                        .text_color(rgb(c.warning))
                        .child(glyph(Glyph::TriangleAlert, 18.))
                        .child(div().flex_1().min_w_0().text_size(px(14.)).child(
                            "Delivery unknown. Check history and queue before sending again.",
                        ))
                        .child(action("ack", "Dismiss", cx).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.reader.uncertain = false;
                                cx.notify();
                            },
                        ))),
                );
        }
        if let Some(key) = &r.confirm {
            let mut choices = row().gap(px(12.));
            for proceed in [false, true] {
                let original = key.clone();
                let choice = if proceed {
                    danger("proceed", "Continue", cx)
                } else {
                    button("cancel", "Cancel", cx)
                };
                choices =
                    choices.child(choice.flex_1().on_click(cx.listener(move |this, _, _, cx| {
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
                    })));
            }
            return page.child(
                dock.child(
                    column()
                        .flex_shrink_0()
                        .p(px(16.))
                        .gap(px(8.))
                        .bg(rgb(c.panel))
                        .child(heading("Session recovery"))
                        .child("Continue without the original native session?")
                        .child(choices),
                ),
            );
        }
        if r.pending.is_some() {
            return page.child(dock.child(caption("Waiting for host…", cx).p(px(16.))));
        }
        if !chat.controller {
            return page.child(
                dock.child(
                    row()
                        .flex_shrink_0()
                        .justify_between()
                        .p(px(16.))
                        .child(caption("Observing", cx))
                        .child(primary("take", "Take control", cx).px(px(16.)).on_click(
                            cx.listener(|this, _, _, cx| this.write(Intent::TakeControl, None, cx)),
                        )),
                ),
            );
        }
        page.child(dock.child(self.compose_area(chat, w, cx)))
    }

    pub(super) fn composer(&self, chat: &Chat, cx: &mut Context<Self>) -> Div {
        let r = &self.reader;
        let c = theme::colors(cx);
        let count = r.actions.files.len();
        let mut bar = row()
            .flex_none()
            .gap(px(6.))
            .child(
                target("attachments", format!("Attachments: {count}"), cx)
                    .justify_center()
                    .gap(px(2.))
                    .child(glyph(Glyph::Plus, 20.))
                    .when(count > 0, |v| {
                        v.text_color(rgb(c.accent)).child(count.to_string())
                    })
                    .on_click(cx.listener(|this, _, w, cx| {
                        dismiss(w, cx);
                        this.reader.actions.mentions.close();
                        this.reader.actions.visible = true;
                        cx.notify();
                    })),
            )
            .child(div().min_w_0().flex_1().child(self.model_button(cx)));
        if has_work(chat) {
            bar = bar.child(
                target("stop", "Stop conversation", cx)
                    .size(px(44.))
                    .justify_center()
                    .child(div().size(px(16.)).rounded(px(3.)).bg(rgb(c.text)))
                    .on_click(cx.listener(|this, _, w, cx| {
                        dismiss(w, cx);
                        this.reader.actions.mentions.close();
                        this.reader.actions.stopping = true;
                        cx.notify();
                    })),
            );
        }
        if r.route.is_some() && !r.uncertain {
            bar = bar.child(
                icon("send", "Send", Glyph::ArrowUp, cx)
                    .rounded_full()
                    .bg(rgb(if r.composer.read(cx).text().len() == 0 {
                        c.text_muted
                    } else {
                        c.accent
                    }))
                    .text_color(rgb(c.background))
                    .active(move |s| s.bg(rgb(c.link_hover)))
                    .on_click(cx.listener(|this, _, w, cx| {
                        let text = this.reader.composer.read(cx).text().to_string();
                        if !text.trim().is_empty()
                            && !this.reader.uncertain
                            && let Some(chat) = this.reader.chat.as_ref().filter(|c| c.controller)
                            && let Some(route) = this.reader.route.clone()
                        {
                            dismiss(w, cx);
                            this.write(
                                Intent::Act(Action::Submit {
                                    text: text.clone(),
                                    route,
                                    delivery: if has_work(chat) && this.reader.actions.asap {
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
        column()
            .flex_shrink_0()
            .mx(px(16.))
            .my(px(6.))
            .p(px(6.))
            .composer(cx)
            .child(
                row()
                    .items_start()
                    .child(input::hinted_textarea(
                        div().flex_1().min_w_0().min_h(px(44.)),
                        &r.composer,
                        "Message · @ for project files",
                        Default::default(),
                        cx,
                        |field| field.min_h(px(44.)),
                    ))
                    .when(has_work(chat) && !r.uncertain && r.route.is_some(), |row| {
                        let timing = if r.actions.asap { "ASAP" } else { "After turn" };
                        row.child(
                            target("delivery", format!("Delivery: {timing}"), cx)
                                .text_size(px(13.))
                                .gap(px(5.))
                                .px(px(6.))
                                .child(timing)
                                .child(glyph(Glyph::RefreshCw, 14.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reader.actions.asap = !this.reader.actions.asap;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(bar)
    }
}
