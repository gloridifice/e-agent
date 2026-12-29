use super::*;

pub(super) struct Review {
    request: u64,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    details: ScrollHandle,
    notification: Option<SharedString>,
    show_pin: bool,
    confirming_block: bool,
    pub(super) sending: bool,
    opened: Instant,
}

#[derive(Clone, Copy)]
enum ReviewAction {
    Ignore,
    Allow,
    StartBlock,
    CancelBlock,
    ConfirmBlock,
}

impl Desktop {
    pub(crate) fn sync_visitor_review(&mut self, w: &mut Window, cx: &mut Cx) {
        let request = self.devices.data.host.pending.first().map(|c| c.request);
        if self.devices.review.as_ref().map(|r| r.request) == request {
            return;
        }
        let previous = match self.devices.review.take() {
            Some(review) => {
                if let Some(tag) = review.notification {
                    cx.dismiss_system_notification(&tag).detach();
                }
                review.previous
            }
            None => w.focused(cx),
        };
        let Some(request) = request else {
            let focus = previous
                .as_ref()
                .filter(|h| h.is_rendered(w))
                .or_else(|| self.devices.panel.as_ref().map(|p| &p.focus))
                .unwrap_or(&self.focus);
            w.focus(focus, cx);
            return;
        };
        self.voice.disarm_space();
        self.cancel();
        self.cancel_image_drag();
        self.finish_selection(w, cx);
        self.context_menu = None;
        self.context_origin = None;
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        let notification = (!self.demo && (!w.is_window_active() || !w.is_visible())).then(|| {
            let tag = SharedString::from(format!("visitor-{request}"));
            w.request_attention();
            cx.show_system_notification(gpui::SystemNotification {
                tag: tag.clone(),
                title: tr("连接请求", "Connection request").into(),
                body: tr(
                    "有设备请求访问本机，请在 e Desktop 中确认。",
                    "A device wants to access this computer. Review the request in e Desktop.",
                )
                .into(),
                actions: Vec::new(),
            });
            tag
        });
        self.devices.review = Some(Review {
            request,
            focus,
            previous,
            details: ScrollHandle::new(),
            notification,
            show_pin: false,
            confirming_block: false,
            sending: false,
            opened: Instant::now(),
        });
    }

    fn visitor_action(&mut self, request: u64, action: ReviewAction, w: &mut Window, cx: &mut Cx) {
        use ReviewAction::*;
        let Some(review) = self
            .devices
            .review
            .as_mut()
            .filter(|r| r.request == request && !r.sending)
        else {
            return;
        };
        let command = match (review.confirming_block, action) {
            (false, StartBlock) | (true, CancelBlock) => {
                review.confirming_block = matches!(action, StartBlock);
                review.details.set_offset(point(px(0.), px(0.)));
                w.focus(&review.focus, cx);
                return;
            }
            (true, ConfirmBlock) => Host::Block {
                target: BlockTarget::Request(request),
            },
            (false, Ignore | Allow) => Host::Decide {
                request,
                allow: matches!(action, Allow),
            },
            _ => return,
        };
        if self.dispatch(Command::Device(Device::Host(command)))
            && let Some(review) = &mut self.devices.review
        {
            review.sending = true;
        }
    }

    pub(in crate::ui) fn visitor_review_key(
        &mut self,
        event: &KeystrokeEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(review) = self.devices.review.as_ref() else {
            return;
        };
        match event.keystroke.key.as_str() {
            "escape" if self.pressed.insert(event.keystroke.key.clone()) => {
                let action = if review.confirming_block {
                    ReviewAction::CancelBlock
                } else {
                    ReviewAction::Ignore
                };
                self.visitor_action(review.request, action, w, cx);
            }
            "tab" => {
                if event.keystroke.modifiers.shift {
                    w.focus_prev(cx);
                } else {
                    w.focus_next(cx);
                }
                if !review.focus.contains_focused(w, cx) {
                    w.focus(&review.focus, cx);
                }
            }
            key @ ("pageup" | "pagedown" | "up" | "down") => {
                let mut offset = review.details.offset();
                let page = review.details.bounds().size.height * 0.9;
                offset.y += match key {
                    "pageup" => page,
                    "pagedown" => -page,
                    "up" => w.rem_size(),
                    _ => -w.rem_size(),
                };
                review.details.set_offset(offset);
            }
            "enter" | "space"
                if !review.focus.is_focused(w) && review.focus.contains_focused(w, cx) =>
            {
                return;
            }
            _ => (),
        }
        cx.stop_propagation();
        w.prevent_default();
        cx.notify();
    }

    pub(in crate::ui) fn visitor_review(&self, w: &mut Window, cx: &mut Cx) -> Option<Div> {
        let review = self.devices.review.as_ref()?;
        let consent = self.devices.data.host.pending.first()?;
        let id = review.request;
        if !review.focus.contains_focused(w, cx) && !review.focus.is_focused(w) {
            w.focus(&review.focus, cx);
        }
        let t = e_native_ui::components::motion::entrance(Some(review.opened), 150., w, cx);
        let bounds = client_bounds(w).size;
        let width = (w.rem_size() * 32.)
            .max(px(440.))
            .min(bounds.width - px(32.));
        let title = if review.confirming_block {
            tr("加入黑名单？", "Block this device?")
        } else {
            tr("连接请求", "Connection request")
        };
        let access = if review.confirming_block {
            tr(
                "将拒绝本次连接，并阻止此设备访问本机。",
                "This will deny the request and block this device from accessing this computer.",
            )
        } else if consent.remember {
            tr(
                "请求记住此设备，以后连接无需再次批准。",
                "Requests access now and on future connections without another prompt.",
            )
        } else {
            tr(
                "请求临时连接，仅限本次访问。",
                "Requesting temporary access for this connection only.",
            )
        };
        let risk = if review.confirming_block {
            tr(
                "你可以在「黑名单」中解除限制。解除后，对方需要重新配对。",
                "You can unblock this device in Blocklist. It will need to pair again.",
            )
        } else {
            tr(
                "仅允许可信设备。访客能读取共享会话历史，并通过 Agent 在本机执行命令。共享项目不是沙箱。",
                "Only allow trusted devices. Visitors can read shared history and run commands here through agents, without a sandbox.",
            )
        };
        let pin_label = if review.show_pin {
            tr("隐藏指纹", "Hide fingerprint")
        } else {
            tr("查看指纹", "Show fingerprint")
        };
        let compact = width < w.rem_size() * 24.;
        let pin = ghost_button(w, cx, "request-pin")
            .aria_label(pin_label)
            .tab_index(0)
            .child(glyph(
                if review.show_pin {
                    Glyph::EyeOff
                } else {
                    Glyph::Info
                },
                14.,
            ))
            .when(compact, |b| b.tooltip(tooltip(pin_label)))
            .when(!compact, |b| b.child(pin_label))
            .on_click(click(cx, move |s, _, _| {
                if let Some(r) = &mut s.devices.review
                    && r.request == id
                {
                    r.show_pin = !r.show_pin;
                    r.details.set_offset(point(px(0.), px(0.)));
                }
            }));
        let details = column()
            .id("request-details")
            .track_scroll(&review.details)
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(12.))
            .child(
                surface::card(cx)
                    .py(px(12.))
                    .child(surface::leading(
                        glyph(Glyph::MonitorSmartphone, surface::ICON_SIZE),
                        column()
                            .gap(px(3.))
                            .child(consent.peer.name.clone())
                            .child(form::description(access, cx)),
                    ))
                    .when(review.show_pin, |card| {
                        card.child(pairing::fingerprint(&consent.peer.fingerprint, cx))
                    }),
            )
            .child(form::description(risk, cx).flex_none());
        let mut button = |key: &str, label, style, intent| {
            action(
                format!("visitor-{key}-{id}"),
                label,
                style,
                w,
                cx,
                move |s, w, cx| s.visitor_action(id, intent, w, cx),
            )
            .when(review.sending, |b| b.opacity(0.5).cursor_default())
        };
        let actions = if review.confirming_block {
            controls()
                .justify_end()
                .child(button(
                    "cancel",
                    tr("取消", "Cancel"),
                    Variant::Default,
                    ReviewAction::CancelBlock,
                ))
                .child(button(
                    "confirm-block",
                    tr("确认加入黑名单", "Confirm block"),
                    Variant::DangerPrimary,
                    ReviewAction::ConfirmBlock,
                ))
        } else {
            controls()
                .child(button(
                    "block",
                    tr("拒绝并加入黑名单", "Deny and block"),
                    Variant::Danger,
                    ReviewAction::StartBlock,
                ))
                .child(
                    controls()
                        .ml_auto()
                        .child(button(
                            "ignore",
                            tr("忽略", "Ignore"),
                            Variant::Default,
                            ReviewAction::Ignore,
                        ))
                        .child(button(
                            "allow",
                            tr("允许", "Allow"),
                            Variant::Primary,
                            ReviewAction::Allow,
                        )),
                )
        };
        let dialog = form::dialog(width, px(0.), t, cx)
            .id(("visitor-review", id))
            .track_focus(&review.focus)
            .tab_group()
            .tab_stop(false)
            .aria_label(title)
            .h_auto()
            .max_h(bounds.height - px(32.))
            .flex_col()
            .items_stretch()
            .p(px(20.))
            .gap(px(16.))
            .text_size(type_size(15.))
            .line_height(relative(1.45))
            .child(
                controls()
                    .justify_between()
                    .child(surface::title(title))
                    .child(pin),
            )
            .child(details)
            .child(actions)
            .child(form::dialog_stroke(cx));
        Some(
            row()
                .absolute()
                .inset_0()
                .justify_center()
                .occlude()
                .child(dialog_backdrop(t, px(0.), w, cx))
                .child(dialog),
        )
    }
}
