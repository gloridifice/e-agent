use super::*;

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
                        .rounded(px(19.))
                        .rounded_br(px(5.))
                        .px(px(15.))
                        .py(px(10.))
                        .bg(rgb(c.message_user))
                        .text_color(rgb(c.message_user_text))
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
        let mut page = column().flex_1().child(list);
        if r.uncertain {
            page =
                page.child(
                    row()
                        .flex_shrink_0()
                        .px(px(16.))
                        .py(px(6.))
                        .gap(px(8.))
                        .bg(rgb(c.panel))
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
                    action("proceed", "Continue", cx).text_color(rgb(c.error))
                } else {
                    action("cancel", "Cancel", cx)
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
                column()
                    .flex_shrink_0()
                    .p(px(16.))
                    .gap(px(8.))
                    .bg(rgb(c.panel))
                    .child(heading("Session recovery"))
                    .child("Continue without the original native session?")
                    .child(choices),
            );
        }
        if r.pending.is_some() {
            return page.child(caption("Waiting for host…", cx).p(px(16.)));
        }
        if !chat.controller {
            return page.child(
                row()
                    .flex_shrink_0()
                    .justify_between()
                    .p(px(16.))
                    .child(caption("Observing", cx))
                    .child(primary("take", "Take control", cx).px(px(16.)).on_click(
                        cx.listener(|this, _, _, cx| this.write(Intent::TakeControl, None, cx)),
                    )),
            );
        }
        page.child(self.composer(chat, cx))
    }

    fn composer(&self, chat: &Chat, cx: &mut Context<Self>) -> Div {
        let r = &self.reader;
        let c = theme::colors(cx);
        let queue = chat.queue.iter().filter(|q| q.record.is_none()).count();
        let label = if chat.review.is_some() || !chat.children.is_empty() {
            Some("Review".to_string())
        } else if !r.actions.files.is_empty() {
            Some(format!("Files · {}", r.actions.files.len()))
        } else if queue > 0 {
            Some(format!("Queue · {queue}"))
        } else {
            None
        };
        let mut bar = row().flex_shrink_0().gap(px(8.)).child(
            target(
                "actions",
                label
                    .clone()
                    .unwrap_or_else(|| "Attachments and session actions".into()),
                cx,
            )
            .justify_center()
            .child(glyph(Glyph::Plus, 20.))
            .when_some(label, |v, t| {
                v.pl(px(6.))
                    .pr(px(6.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t)
            })
            .on_click(cx.listener(|this, _, w, cx| {
                dismiss(w, cx);
                this.reader.actions.visible = true;
                cx.notify();
            })),
        );
        bar = bar.child(div().min_w_0().flex_1().child(self.model_button(cx)));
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
                            && let Some(route) = this.reader.route.clone()
                        {
                            dismiss(w, cx);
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
        column()
            .flex_shrink_0()
            .mx(px(16.))
            .my(px(6.))
            .p(px(6.))
            .rounded(px(23.))
            .bg(rgb(c.surface))
            .child(input::hinted_textarea(
                div().min_h(px(44.)),
                &r.composer,
                "Message",
                Default::default(),
                cx,
                |field| field.min_h(px(44.)),
            ))
            .child(bar)
    }
}
