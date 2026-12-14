use super::*;
use crate::i18n::tr;
use crate::{content, desktop::Chat};
use std::rc::Rc;

impl Desktop {
    pub(super) fn conversation(
        &mut self,
        k: Key,
        rect: Rect,
        angle: f32,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Div {
        let c = self.chats.get_mut(&k).unwrap();
        zone!("Conversation.Render");
        plot!("Desktop.TotalItems", c.items.len());
        if c.last_width != rect.w {
            if rect.w >= 900. {
                c.auto_hidden = false;
            } else if rect.w <= 800. {
                c.auto_hidden = true;
            }
            c.last_width = rect.w;
        }
        let collapsed =
            c.auto_hidden || c.prefs.hidden || (c.prefs.selected.is_none() && !c.show_empty);
        let full = c.full || (!collapsed && rect.w < CHAT_MIN + PREVIEW_MIN);
        let target = if full {
            rect.w
        } else if collapsed {
            0.
        } else {
            (rect.w * c.prefs.fraction).clamp(PREVIEW_MIN, rect.w - CHAT_MIN)
        };
        let animate_width = !c.history_pending && self.drag.is_none() && !cx.reduce_motion();
        let width = c
            .width
            .get_or_insert_with(|| Transition::new(target))
            .sample(target, 190., animate_width, w)
            .min(rect.w);
        if full || cx.reduce_motion() || self.drag.is_some() {
            c.flight = None;
        }
        let mut body = div().flex().flex_1().min_h_0().relative().overflow_hidden();
        if rect.w - width > 1. {
            // GPUI consumes this request once, against the new layout's scroll range.
            if c.at_end() {
                c.scroll.scroll_to_bottom();
                if c.status == Status::Unread && w.is_window_active() {
                    c.status = Status::Idle;
                    w.request_animation_frame();
                }
            }
            c.manual_scroll |= self.drag.is_some();
            body = body.child(chat(k, c, rect.w - width, angle, w, cx));
        }
        if width > 1. {
            body = body.child(detail(k, c, width, full, w, cx));
        }
        if !full {
            let held = matches!(self.drag, Some(Drag::Detail { key, .. }) if key == k);
            let hit = div()
                .absolute()
                .top_0()
                .bottom_0()
                .right(px((width - 6.).max(0.)))
                .w(px(12.));
            let handle = effects::Handle::new(("detail-grip", k), hit, held, w, cx)
                .bar(true)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                        let c = &s.chats[&k];
                        s.drag = Some(Drag::Detail {
                            key: k,
                            rect,
                            start: e.position.x,
                            start_width: width,
                            moved: false,
                            original: c.prefs,
                            auto: c.auto_hidden,
                            show_empty: c.show_empty,
                        });
                        cx.stop_propagation();
                        cx.notify();
                    }),
                );
            body = body.child(handle);
        }
        #[cfg(feature = "tracy")]
        crate::profile::switch::built(k);
        body
    }
}
fn chat(
    k: Key,
    c: &mut Chat,
    width: f32,
    angle: f32,
    w: &mut Window,
    cx: &mut Cx,
) -> impl IntoElement {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    let animate =
        !std::mem::take(&mut c.manual_scroll) && !c.history_pending && !cx.reduce_motion();
    let reveal = content::Reveal::new(k, std::mem::take(&mut c.history_pending), w, cx);
    let flight = content::SendFlight::frame(&mut c.flight, &c.items, c.pending.is_some(), w);
    let inset = (width * 0.05).clamp(14., 42.);
    let mut stack = column()
        .w_full()
        .max_w(px(920.))
        .min_h_full()
        .flex_shrink_0()
        .px(px(inset))
        .pt(px(9.))
        .pb(px(24.))
        .gap(px(14.));
    if c.older {
        stack = stack.child(
            button(w, cx, ("history", k))
                .justify_center()
                .child(tr("加载更早的消息", "Load earlier messages"))
                .on_click(click(cx, move |s, _, _| {
                    s.chats.get_mut(&k).unwrap().flight = None;
                    s.dispatch(Command::Older(k));
                })),
        );
    }
    let view = cx.weak_entity();
    let preview = Rc::new(
        move |index: usize, force: bool, _: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |s, cx| {
                if let Some(c) = s.chats.get_mut(&k) {
                    c.select(index, force);
                    cx.notify();
                }
            });
        },
    );
    if c.items.is_empty() {
        stack = stack.child(
            column()
                .flex_1()
                .justify_center()
                .items_center()
                .gap(px(10.))
                .min_h(px(100.))
                .child(
                    div()
                        .font_family("Georgia")
                        .italic()
                        .text_size(px(40.))
                        .text_color(rgb(colors.accent))
                        .child("e"),
                )
                .child(div().text_size(px(16.)).child(if c.connected {
                    tr(
                        "想在这个项目中做些什么？",
                        "What would you like to do in this project?",
                    )
                } else if c.error.is_some() {
                    tr("无法打开会话", "Could not open session")
                } else {
                    tr("正在连接 e-server…", "Connecting to e-server…")
                }))
                .child(
                    div()
                        .max_w_full()
                        .text_size(px(12.))
                        .text_color(rgb(colors.text_secondary))
                        .truncate()
                        .child(c.info.cwd.display().to_string()),
                ),
        );
    } else {
        let transcript = content::transcript(
            reveal,
            &c.items,
            c.prefs.selected,
            preview,
            flight.as_ref(),
            w,
            cx,
        );
        stack = stack.child(column().flex_shrink_0().child(transcript));
    }
    if matches!(c.status, Status::Working | Status::Blocked) {
        let working = c.status == Status::Working;
        let indicator = row()
            .gap(px(8.))
            .text_color(rgb(if working {
                colors.warning
            } else {
                colors.error
            }))
            .child(status(("chat-status", k), c.status, angle, w, cx))
            .child(if working {
                tr("工作中", "Working")
            } else {
                tr("需要处理", "Needs attention")
            });
        if working {
            let scroll = c.scroll.clone();
            let mut indicator = indicator.into_any_element();
            stack = stack.child(
                canvas(
                    move |bounds, w, cx| {
                        // Ease only the visible displacement after automatic scrolling.
                        let top = scroll.bounds().top();
                        let target = f32::from(bounds.top() - top);
                        let y = w.with_global_id(("working-y", k).into(), |id, w| {
                            w.with_element_state(id, |state, w| {
                                let mut y = state.unwrap_or_else(|| Transition::new(target));
                                (y.sample(target, 160., animate, w), y)
                            })
                        });
                        let origin =
                            point(bounds.left(), top + px(y.clamp(target - 14., target + 14.)));
                        indicator.prepaint_as_root(
                            origin,
                            bounds.size.map(AvailableSpace::Definite),
                            w,
                            cx,
                        );
                        indicator
                    },
                    |_, mut indicator, w, cx| indicator.paint(w, cx),
                )
                .h(w.line_height())
                .flex_shrink_0(),
            );
        } else {
            stack = stack.child(indicator);
        }
    }
    if !c.items.is_empty() {
        stack = stack.child(div().flex_1());
    }
    if let Some((nonce, msg)) = &c.decision {
        let nonce = *nonce;
        let mut banner = column()
            .p(px(12.))
            .bg(mix(colors.panel, colors.error, 0.14))
            .rounded(px(radius.lg.into()))
            .gap(px(8.))
            .flex_shrink_0()
            .child(msg.clone());
        if c.controller {
            let mut actions = row().gap(px(6.));
            for (allow, label) in [
                (false, tr("拒绝", "Deny")),
                (true, tr("允许此次操作", "Allow this action")),
            ] {
                actions = actions.child(button(w, cx, (label, k)).child(label).on_click(click(
                    cx,
                    move |s, _, _| {
                        s.dispatch(Command::Decide(k, nonce, allow));
                    },
                )));
            }
            banner = banner.child(actions);
        }
        stack = stack.child(banner);
    }
    if let Some(msg) = &c.error {
        stack = stack.child(
            div()
                .flex_shrink_0()
                .text_color(rgb(colors.error))
                .child(msg.clone()),
        );
    }
    if c.connected && !c.controller {
        stack = stack.child(
            row()
                .gap(px(8.))
                .text_color(rgb(colors.text_secondary))
                .child(tr(
                    "只读 · 另一个客户端正在控制会话",
                    "Read-only · Another client controls this session",
                ))
                .child(
                    button(w, cx, ("control", k))
                        .child(tr("接管", "Take control"))
                        .on_click(click(cx, move |s, _, _| {
                            s.dispatch(Command::TakeControl(k));
                        })),
                ),
        );
    }
    stack = stack.child(composer(k, c, width - 2. * inset, w, cx));
    column()
        .id(("chat", k))
        .flex_1()
        .h_full()
        .items_center()
        .overflow_y_scroll()
        .track_scroll(&c.scroll)
        .child(stack)
        .on_scroll(cx.listener(move |s, _, _, cx| {
            let c = s.chats.get_mut(&k).unwrap();
            c.manual_scroll = true;
            c.flight = None;
            cx.notify();
        }))
}
fn composer(k: Key, c: &Chat, width: f32, w: &mut Window, cx: &Cx) -> Div {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    let busy = c.status == Status::Working && c.controller;
    let sendable = c.connected && c.controller && c.decision.is_none() && c.pending.is_none();
    let route = c.route();
    let model = route
        .model
        .as_ref()
        .map_or_else(|| route.backend.name().to_owned(), |m| m.model.clone());
    let mut tools = row()
        .w_full()
        .gap(px(3.))
        .text_color(rgb(colors.text_secondary))
        .child(
            tool(
                w,
                cx,
                ("attach", k),
                Glyph::Plus,
                tr("插入本地文件路径", "Insert local file path"),
            )
            .on_click(click(cx, move |s, w, cx| s.choose(Some(k), w, cx))),
        )
        .child(div().w(px(1.)).h(px(13.)).mx(px(5.)).bg(rgb(colors.border)))
        .child(
            menus::picker_button(w, cx, ("model", k), Menu::Models(k))
                .max_w(px((width * 0.46).clamp(78., 220.)))
                .child(glyph(Glyph::Cpu, 14.))
                .child(div().truncate().child(model))
                .child(glyph(Glyph::ChevronDown, 11.)),
        );
    if let Some(model) = &route.model
        && width > 320.
    {
        tools = tools.child(
            menus::picker_button(w, cx, ("effort", k), Menu::Effort(k))
                .child(
                    model
                        .reasoning_effort
                        .clone()
                        .unwrap_or_else(|| tr("默认", "Default").into()),
                )
                .child(glyph(Glyph::ChevronDown, 11.)),
        );
    }
    let (send, over) = interactive(("send", k), w, cx);
    let t = effects::fade(("busy", k), busy, 140., w, cx);
    let enabled = effects::fade(("enabled", k), sendable || busy, 140., w, cx);
    let icon = |g, opacity| {
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .opacity(opacity)
            .child(glyph(g, 18.))
    };
    tools = tools.child(div().flex_1()).child(
        send.relative()
            .cursor_pointer()
            .flex_shrink_0()
            .size(px(32.))
            .rounded_full()
            .justify_center()
            .bg(mix(colors.accent, colors.error, t * 0.35)
                .blend(rgb(colors.text).opacity(over * enabled * 0.22)))
            .text_color(rgb(colors.background))
            .opacity(0.5 + 0.5 * enabled)
            .when(t < 1., |el| el.child(icon(Glyph::ArrowUp, 1. - t)))
            .when(t > 0., |el| el.child(icon(Glyph::Square, t)))
            .on_click(click(cx, move |s, w, cx| {
                if busy {
                    s.dispatch(Command::Interrupt(k));
                } else {
                    s.send(k, w, cx);
                }
            })),
    );
    column()
        .flex_shrink_0()
        .rounded(px(radius.xxl.into()))
        .bg(rgb(colors.surface))
        .pt(px(12.))
        .px(px(10.))
        .pb(px(10.))
        .gap(px(12.))
        .child(
            div()
                .min_h(px(40.))
                .px(px(5.))
                .cursor_text()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, _, w, cx| {
                        if let Some(editor) = &s.chats[&k].editor {
                            cx.focus_view(editor, w);
                        }
                    }),
                )
                .child(
                    Textarea::new(c.editor.as_ref().unwrap())
                        .context_menu(menus::text_context(cx))
                        .token(move |token, _, _| {
                            row()
                                .h(token.line_height())
                                .max_w(token.available_width())
                                .px(px(5.))
                                .rounded(px(radius.sm.into()))
                                .bg(rgb(if token.is_selected() {
                                    colors.active
                                } else {
                                    colors.activity
                                }))
                                .text_color(rgb(colors.text))
                                .child(div().truncate().child(token.token().label().clone()))
                        })
                        .appearance(false)
                        .bordered(false),
                ),
        )
        .child(tools)
}
fn detail(k: Key, c: &Chat, width: f32, full: bool, w: &mut Window, cx: &mut Cx) -> Div {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    zone!("Preview.Render");
    let item = c.prefs.selected.and_then(|idx| c.items.get(idx));
    let mut head = row()
        .mx(px(12.))
        .mt(px(9.))
        .h(px(36.))
        .pl(px(12.))
        .pr(px(6.))
        .flex_shrink_0()
        .gap(px(5.))
        .rounded(px(radius.lg.into()))
        .bg(mix(colors.panel, colors.surface, 0.5));
    head = head.child(
        div()
            .flex_1()
            .truncate()
            .text_size(px(12.))
            .font_family(MONO)
            .when(matches!(item, Some(crate::port::Item::Tool { .. })), |s| {
                s.text_size(px(13.)).line_height(px(13. * 1.25))
            })
            .children(item.map(content::title)),
    );
    if item.is_some() {
        head = head.child(
            tool(
                w,
                cx,
                ("copy", k),
                Glyph::Copy,
                tr("复制原文", "Copy original text"),
            )
            .on_click(click(cx, move |s, _, cx| {
                let c = &s.chats[&k];
                if let Some(i) = c.prefs.selected.and_then(|i| c.items.get(i)) {
                    content::copy(i, cx);
                }
            })),
        );
    }
    head = head.child(
        tool(
            w,
            cx,
            ("max", k),
            if full {
                Glyph::Minimize
            } else {
                Glyph::Maximize
            },
            tr("最大化或还原预览", "Maximize or restore Preview"),
        )
        .on_click(click(cx, move |s, _, _| {
            let c = s.chats.get_mut(&k).unwrap();
            c.full = !full;
            if full && c.last_width < CHAT_MIN + PREVIEW_MIN {
                c.prefs.hidden = true;
            }
        })),
    );
    let mut panel = column()
        .w(px(width))
        .when(!full, |panel| panel.pl(px(10_f32.min(width))))
        .h_full()
        .flex_shrink_0()
        .overflow_hidden()
        .child(head);
    if let Some(i) = item {
        let ((prev, source), t) = effects::switch(
            ("preview-change", k),
            (c.prefs.selected, c.prefs.source),
            120.,
            w,
            cx,
        );
        let mut layers = div().relative().flex_1().min_h_0().overflow_hidden();
        if t < 1.
            && let Some(previous) = prev.and_then(|idx| c.items.get(idx))
            && content::previewable(previous)
        {
            let old = w.with_element_namespace("outgoing-preview", |w| {
                content::detail(k, previous, source, w, cx)
            });
            layers = layers.child(
                div()
                    .id(("old-detail", k))
                    .absolute()
                    .top(c.outgoing_offset.y)
                    .left(c.outgoing_offset.x)
                    .w_full()
                    .opacity(1. - t)
                    .child(old),
            );
        }
        panel = panel
            .child(
                layers.child(
                    div()
                        .id(("detail", k))
                        .absolute()
                        .inset_0()
                        .opacity(t)
                        .occlude()
                        .overflow_scroll()
                        .track_scroll(&c.detail)
                        .child(content::detail(k, i, c.prefs.source, w, cx)),
                ),
            )
            .child(
                row().px(px(12.)).py(px(7.)).flex_shrink_0().child(
                    button(w, cx, ("source", k))
                        .text_color(rgb(colors.accent))
                        .child(if c.prefs.source {
                            tr("查看预览", "Show preview")
                        } else {
                            tr("查看源码", "Show source")
                        })
                        .on_click(click(cx, move |s, _, _| {
                            let c = s.chats.get_mut(&k).unwrap();
                            c.outgoing_offset = c.detail.offset();
                            c.prefs.source = !c.prefs.source;
                        })),
                ),
            );
    } else {
        panel = panel.child(
            row()
                .flex_1()
                .justify_center()
                .text_color(rgb(colors.text_muted))
                .child(tr(
                    "选择工具调用或消息以预览",
                    "Select a tool call or message to preview",
                )),
        );
    }
    panel
}
