use super::*;
use e_native_ui::components::surface::Surface;

mod activity;

fn answering(chat: &Chat) -> bool {
    use e_runtime::shared_session::ChildReview;
    matches!(chat.review, Some(ChildReview::Questions { .. }))
        || chat
            .children
            .iter()
            .any(|c| matches!(c.review, ChildReview::Questions { .. }))
}

impl Mobile {
    fn message(&self, at: usize, msg: &Item, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let r = &self.reader;
        let c = theme::colors(cx);
        let i = r.index.token(at);
        let (symbol, body) = match msg {
            Item::User(text) => (
                None,
                e_runtime::reply_citations::visible_text(text).into_owned(),
            ),
            Item::Skill { original: text, .. } => (None, text.clone()),
            Item::Answer(answer) => (None, answer.text.clone()),
            Item::Thinking(_) | Item::Tool { .. } | Item::Progress(_) => {
                unreachable!("activity block")
            }
            Item::Notice(text) | Item::TurnOutcome(text) | Item::Failure { text, .. } => {
                return column()
                    .flex_shrink_0()
                    .text_center()
                    .text_size(px(13.))
                    .text_color(rgb(if matches!(msg, Item::Failure { .. }) {
                        c.error
                    } else {
                        c.message_secondary
                    }))
                    .child(text.clone());
            }
            Item::Status(s) => (
                Some(Glyph::Info),
                s.text(std::time::Instant::now(), |_, en| en).1,
            ),
            Item::BotDispatch(_) => return column(),
            Item::PreviewUnavailable => (Some(Glyph::Info), "Some previews are unavailable".into()),
            Item::CallbackSilent => (
                Some(Glyph::Info),
                "Result received. No further action needed.".into(),
            ),
            Item::ChildResult {
                batch,
                label,
                task,
                succeeded,
                command,
                summary,
                ..
            } => {
                let same_batch = |item: &Item| matches!(item, Item::ChildResult { batch: other, .. } if batch.is_some() && batch == other);
                let first = at == 0 || !same_batch(&r.items[at - 1]);
                let count = if first {
                    r.items[at..]
                        .iter()
                        .take_while(|row| same_batch(row))
                        .count()
                } else {
                    0
                };
                let kind = if *command { "Command" } else { label.as_str() };
                let state = if *succeeded { "completed" } else { "failed" };
                let name = task
                    .as_ref()
                    .map_or_else(|| kind.to_owned(), |id| task_name(kind, id));
                return column()
                    .flex_none()
                    .when(count > 1, |v| {
                        v.child(caption(format!("{count} results returned"), cx))
                    })
                    .child(
                        row()
                            .gap(px(8.))
                            .child(
                                glyph(
                                    if *command {
                                        Glyph::Terminal
                                    } else {
                                        Glyph::Workflow
                                    },
                                    16.,
                                )
                                .text_color(rgb(if *succeeded {
                                    c.success
                                } else {
                                    c.error
                                })),
                            )
                            .child(caption(format!("{name} · {state}"), cx).flex_1()),
                    )
                    .when(!summary.is_empty(), |v| {
                        v.child(caption(summary.clone(), cx))
                    });
            }
            Item::Btw(exchange) => (Some(Glyph::MessageSquare), exchange.question.clone()),
        };
        let text = SharedString::from(body);
        let block = column().flex_shrink_0();
        if let Some(symbol) = symbol {
            return block.child(
                row()
                    .gap(px(8.))
                    .text_color(rgb(c.text_secondary))
                    .child(glyph(symbol, 16.))
                    .child(caption(text, cx).flex_1()),
            );
        }
        if let Item::Answer(answer) = msg {
            let prose = rich::prose(text.clone(), ("prose", i), w, cx);
            let view = r.motion.reply(i, r.index.source(at), prose, w, cx);
            block
                .child(r.markdown.clone().view(view, cx))
                .child(row().child(self.copy_button(at, text, answer.completed.as_deref(), cx)))
        } else {
            let source = r.index.source(at);
            let showing = r.copying == Some(source);
            let t = if r.chat.as_ref().is_some_and(|chat| chat.controller)
                && r.following()
                && matches!(
                    r.index.stamp(at).map(|s| &s.key),
                    Some(e_runtime::transcript_key::RowKey::Submission { .. })
                ) {
                r.motion.arrival(i, w, cx)
            } else {
                1.
            };
            block
                .items_end()
                .child(
                    div()
                        .id(("bubble", i))
                        .relative()
                        .top(px(16. * (1. - t)))
                        .opacity(t)
                        .role(Role::Button)
                        .aria_label("Message actions")
                        .aria_expanded(showing)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reader.copying = (!showing).then_some(source);
                            cx.notify();
                        }))
                        .min_h(px(44.))
                        .max_w(relative(0.86))
                        .bubble(cx)
                        .px(px(15.))
                        .py(px(10.))
                        .line_height(px(23.))
                        .child(text.clone()),
                )
                .when(showing, |v| {
                    v.child(self.copy_button(at, text, None, cx).justify_end())
                })
        }
    }

    pub(super) fn chat(&self, chat: &Chat, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let r = &self.reader;
        let c = theme::colors(cx);
        // The temporary indicator follows the scroll anchors, never a source row.
        let list = column()
            .id("transcript")
            .flex_1()
            .overflow_y_scroll()
            .track_scroll(&r.scroll)
            .p(px(16.))
            .when(chat.older, |v| {
                v.child(action("older", "Older messages", cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.op(Op::Older, cx);
                    },
                )))
            })
            .when(!chat.older && r.items.is_empty() && !chat.responding, |v| {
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
            .children(self.transcript(chat, w, cx));
        let page = column()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(ScrollEdge::new(c.panel).tracked(&r.scroll));
        let mut dock = column()
            .id("chat-dock")
            .flex_none()
            .max_h(relative(0.9))
            .overflow_y_scroll();
        if r.uncertain {
            dock = dock.child(
                row()
                    .flex_shrink_0()
                    .px(px(16.))
                    .py(px(6.))
                    .gap(px(8.))
                    .bg(rgb(c.warning).opacity(0.08))
                    .text_color(rgb(c.warning))
                    .child(glyph(Glyph::TriangleAlert, 18.))
                    .child(div().flex_1().min_w_0().text_size(px(14.)).child(
                        "Previous delivery unknown. Check history and queue to avoid duplicates.",
                    ))
                    .child(
                        action("ack", "Dismiss", cx).on_click(cx.listener(|this, _, _, cx| {
                            this.reader.uncertain = false;
                            cx.notify();
                        })),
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

    fn submit(&mut self, delivery: PromptDelivery, w: &mut Window, cx: &mut Context<Self>) {
        let r = &self.reader;
        let Some(chat) = r.chat.as_ref().filter(|c| c.controller && !answering(c)) else {
            return;
        };
        if r.pending.is_some() || r.uncertain || actions::approving(chat) {
            return;
        }
        let delivery = chat.delivery(delivery);
        let text = r.composer.read(cx).text().to_string();
        if !text.trim().is_empty()
            && let Some(route) = r.route.clone()
        {
            dismiss(w, cx);
            self.write(
                Intent::Act(Action::Submit {
                    text: text.clone(),
                    route,
                    delivery,
                }),
                Some(text),
                cx,
            );
        }
    }

    pub(super) fn send_menu(&self, position: Point<Pixels>, w: &Window, cx: &Context<Self>) -> Div {
        let r = &self.reader;
        let c = theme::colors(cx);
        let ready = !r.uncertain
            && r.route.is_some()
            && !r.composer.read(cx).text().to_string().trim().is_empty();
        let mut body = column();
        if r.chat
            .as_ref()
            .is_some_and(|chat| chat.mode == e_runtime::composer::ComposerMode::FollowUp)
        {
            body = body.child(
                menu_action("after-turn", "AfterTurn", Glyph::Circle, cx)
                    .when(!ready, |v| v.text_color(rgb(c.text_muted)))
                    .when(ready, |v| {
                        v.on_click(cx.listener(|this, _, w, cx| {
                            this.reader.actions.send_menu = None;
                            this.submit(PromptDelivery::AfterTurn, w, cx);
                            cx.notify();
                        }))
                    }),
            );
        }
        body = body.child(
            menu_action("stop", "Stop", Glyph::Pause, cx)
                .text_color(rgb(c.error))
                .on_click(cx.listener(|this, _, w, cx| {
                    dismiss(w, cx);
                    this.reader.actions.send_menu = None;
                    this.reader.actions.mentions.close();
                    this.reader.actions.stopping = true;
                    cx.notify();
                })),
        );
        self.popover(
            position,
            160.,
            body,
            |this| this.reader.actions.send_menu = None,
            w,
            cx,
        )
    }

    fn send_hold(cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                w.on_mouse_event(move |event: &LongPressEvent, phase, w, cx| {
                    if phase.bubble()
                        && event.phase == TouchPhase::Started
                        && !w.default_prevented()
                        && bounds.contains(&event.start_position)
                    {
                        // Claim the gesture before GPUI can synthesize a send tap on release.
                        w.prevent_default();
                        let _ = view.update(cx, |this, cx| {
                            this.reader.actions.send_menu = Some(bounds.center());
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn composer(&self, chat: &Chat, cx: &mut Context<Self>) -> Div {
        let r = &self.reader;
        let c = theme::colors(cx);
        let count = r.actions.files.len();
        let working = has_work(chat);
        let mut bar = row()
            .flex_none()
            .gap(px(6.))
            .child(
                target("attachments", format!("Attachments: {count}"), cx)
                    .ml(px(-6.))
                    .active(move |s| s.text_color(rgb(c.accent)))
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
        if r.route.is_some() && !answering(chat) && !r.uncertain {
            let tint = if working || r.composer.read(cx).text().len() > 0 {
                c.accent
            } else {
                c.text_muted
            };
            let steering = chat.mode == e_runtime::composer::ComposerMode::FollowUp;
            let (label, symbol, delivery) = if steering {
                ("Steering", Glyph::Zap, PromptDelivery::Asap)
            } else {
                ("Send", Glyph::ArrowUp, PromptDelivery::AfterTurn)
            };
            bar = bar.child(
                icon("send", label, symbol, cx)
                    .rounded_full()
                    .bg(rgb(tint))
                    .text_color(rgb(c.background))
                    .active(|s| s.opacity(0.85))
                    .when(working && !r.sheet_open(), |button| {
                        button.relative().child(Self::send_hold(cx))
                    })
                    .on_click(cx.listener(move |this, _, w, cx| this.submit(delivery, w, cx))),
            );
        } else if working {
            bar = bar.child(
                icon("stop", "Stop conversation", Glyph::Pause, cx).on_click(cx.listener(
                    |this, _, w, cx| {
                        dismiss(w, cx);
                        this.reader.actions.stopping = true;
                        cx.notify();
                    },
                )),
            );
        }
        column()
            .flex_shrink_0()
            .mx(px(16.))
            .my(px(6.))
            .p(px(6.))
            .composer(cx)
            .child(input::hinted_textarea(
                div().w_full().min_w_0().min_h(px(44.)),
                &r.composer,
                "Message · @ for project files",
                Default::default(),
                cx,
                |field| field.min_h(px(44.)),
            ))
            .child(bar)
    }
}
