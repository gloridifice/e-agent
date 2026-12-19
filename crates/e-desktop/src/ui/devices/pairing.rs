use super::*;

pub(super) fn address(input: &Entity<InputState>, cx: &App) -> Option<SocketAddrV4> {
    input
        .read(cx)
        .value()
        .trim()
        .parse::<SocketAddrV4>()
        .ok()
        .filter(|a| a.ip().is_private() && a.port() != 0)
}

pub(super) fn input(
    input: &Entity<InputState>,
    label: &'static str,
    hint: &'static str,
    cx: &App,
) -> Div {
    controls()
        .child(
            form::description(label, cx)
                .flex_none()
                .min_w(type_size(94.)),
        )
        .child(
            div()
                .flex_1()
                .min_w(type_size(200.))
                .max_w_full()
                .child(text_input(input, hint, InputSize::Medium, cx, |i| {
                    i.tab_index(0)
                })),
        )
}

pub(super) fn fingerprint(pin: &str, cx: &App) -> Div {
    let mut groups = row()
        .min_w_0()
        .max_w_full()
        .flex_wrap()
        .gap_x(px(7.))
        .font(mono_font(cx))
        .text_size(mono(cx, 12.));
    for half in pin.as_bytes().chunks(32) {
        let value = half
            .chunks(8)
            .map(String::from_utf8_lossy)
            .collect::<Vec<_>>()
            .join(" ");
        groups = groups.child(div().max_w_full().child(value));
    }
    groups
}

pub(super) fn inline_fingerprint(pin: &str, cx: &App) -> Div {
    // Reserve one 32-digit half, including group spaces, before wrapping adjacent controls.
    fingerprint(pin, cx)
        .flex_basis(mono(cx, 256.))
        .flex_grow(1.)
}

impl Desktop {
    fn enter_target(&mut self, addr: Option<SocketAddrV4>, w: &mut Window, cx: &mut Cx) {
        let Some(p) = self.devices.panel.as_mut() else {
            return;
        };
        p.reset_target(w, cx);
        p.entering = true;
        p.scroll = ScrollHandle::new();
        p.address.update(cx, |field, cx| {
            field.set_value(addr.map(|a| a.to_string()).unwrap_or_default(), w, cx);
            if addr.is_none() {
                field.focus(w, cx);
            }
        });
        let mut example = String::new();
        if self.demo
            && let Some((peer, _)) = self
                .devices
                .data
                .discovered
                .iter()
                .find(|(_, a)| Some(*a) == addr)
        {
            example = peer.fingerprint.clone();
        }
        p.pin.update(cx, |field, cx| {
            field.set_value(example, w, cx);
            if addr.is_some() {
                field.focus(w, cx);
            }
        });
    }

    fn verify_target(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(panel) = self.devices.panel.as_mut() else {
            return;
        };
        let Some(addr) = address(&panel.address, cx) else {
            panel.error = Some(tr(
                "请输入私有 IPv4 地址和端口。",
                "Enter a private IPv4 address and port.",
            ));
            return;
        };
        let pin = panel.pin.read(cx).value();
        let Ok(id) = pin
            .split_ascii_whitespace()
            .collect::<String>()
            .parse::<ServerId>()
        else {
            panel.error = Some(tr(
                "请从主机独立获取完整的 64 位十六进制指纹。",
                "Get the full 64-digit hex fingerprint independently from the host.",
            ));
            return;
        };
        panel.error = None;
        panel.verified = Some((addr, id));
        panel.scroll = ScrollHandle::new();
        panel.password.update(cx, |field, cx| field.focus(w, cx));
    }

    fn connect_device(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(panel) = self.devices.panel.as_mut() else {
            return;
        };
        let Some((address, id)) = &panel.verified else {
            return;
        };
        let password = panel.password.read(cx).value().to_string();
        if password.is_empty() {
            panel.error = Some(tr(
                "请输入主机提供的密码。",
                "Enter the password from the host.",
            ));
            return;
        }
        let command = Device::Connect {
            address: *address,
            fingerprint: id.fingerprint().into(),
            password: Some(password),
            remember: panel.remember,
        };
        panel.password = secret(w, cx);
        panel.error = None;
        if self.dispatch(Command::Device(command)) {
            self.device_page(Page::Manage, w, cx);
        }
    }

    pub(super) fn pairing_panel(
        &self,
        mut body: Stateful<Div>,
        p: &Panel,
        w: &mut Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        let data = &self.devices.data;
        let c = crate::theme::colors(cx);
        if !p.entering {
            let refresh = button(w, cx, "device-discover")
                .tab_index(0)
                .child(glyph(Glyph::RefreshCw, 14.))
                .child(if data.discovering {
                    tr("正在查找…", "Searching…")
                } else {
                    tr("刷新", "Refresh")
                })
                .on_click(click(cx, |s, _, _| s.device_command(Device::Discover)));
            body = body.child(
                form::setting_row(form::description(tr("局域网中的设备", "LAN devices"), cx))
                    .child(
                        controls()
                            .child(
                                button(w, cx, "device-manual")
                                    .tab_index(0)
                                    .child(glyph(Glyph::Plus, 14.))
                                    .child(tr("手动输入地址", "Enter address"))
                                    .on_click(click(cx, |s, w, cx| s.enter_target(None, w, cx))),
                            )
                            .child(refresh),
                    ),
            );
            if data.discovered.is_empty() {
                body = body.child(column().flex_1().min_h(px(100.)).items_center().justify_center().gap(px(8.))
                    .text_color(rgb(c.text_secondary)).child(glyph(Glyph::Radar, 26.))
                    .child(if data.discovering { tr("正在查找附近的设备…", "Looking for devices…") } else { tr("未发现设备", "No devices found") })
                    .child(form::description(tr("请确认对方已在同一局域网开启共享。", "Check that sharing is on and both devices are on the same network."), cx).text_center()));
            }
            for (i, (peer, addr)) in data.discovered.iter().enumerate() {
                let addr = *addr;
                body = body.child(
                    device_card(("device-use", i), &peer.name, addr.to_string(), w, cx)
                        .child(
                            row()
                                .flex_none()
                                .gap(px(4.))
                                .text_size(type_size(13.))
                                .text_color(rgb(c.accent))
                                .child(tr("连接", "Connect"))
                                .child(glyph(Glyph::ChevronRight, 14.)),
                        )
                        .on_click(click(cx, move |s, w, cx| s.enter_target(Some(addr), w, cx))),
                );
            }
            return body;
        }
        let back = button(w, cx, "device-back")
            .tab_index(0)
            .child(glyph(Glyph::ArrowLeft, 14.))
            .child(if p.verified.is_some() {
                tr("更改目标", "Change target")
            } else {
                tr("返回设备列表", "Back to devices")
            })
            .on_click(click(cx, |s, w, cx| {
                if let Some(p) = &mut s.devices.panel {
                    p.entering = p.verified.is_some();
                    p.reset_target(w, cx);
                    p.scroll = ScrollHandle::new();
                    w.focus(&p.focus, cx);
                }
            }));
        if let Some((addr, id)) = &p.verified {
            body.child(form::setting_row(addr.to_string()).child(back))
                .child(fingerprint(id.fingerprint(), cx))
                .child(input(
                    &p.password,
                    tr("配对密码", "Pairing password"),
                    if self.demo {
                        tr("仅输入模拟密码", "Use a dummy password only")
                    } else {
                        tr("输入主机提供的密码", "Password from the host")
                    },
                    cx,
                ))
                .child(
                    Toggle::new(
                        "device-remember",
                        tr(
                            "记住此设备（关闭则临时连接）",
                            "Remember device (off for temporary access)",
                        ),
                        p.remember,
                    )
                    .on_toggle(
                        w,
                        cx,
                        click(cx, |s, _, _| {
                            if let Some(p) = &mut s.devices.panel {
                                p.remember = !p.remember;
                            }
                        }),
                    )
                    .tab_index(0)
                    .focus_visible(move |b| b.bg(rgb(c.hover))),
                )
                .child(controls().child(action(
                    "device-connect",
                    tr("连接", "Connect"),
                    Variant::Primary,
                    w,
                    cx,
                    Self::connect_device,
                )))
        } else {
            let warning = if self.demo {
                tr(
                    "此处使用模拟指纹和密码，不会连接真实设备。",
                    "Use a dummy fingerprint and password. No real connection is made.",
                )
            } else {
                tr(
                    "发现结果未经验证。请通过其他渠道向主机本人核对指纹，再输入密码。",
                    "Discovery is unverified. Check the fingerprint directly with the host over another channel before entering a password.",
                )
            };
            body.child(controls().child(back))
                .child(input(
                    &p.address,
                    tr("主机地址", "Host address"),
                    "192.168.1.5:8443",
                    cx,
                ))
                .child(
                    form::field(form::description(tr("主机指纹", "Host fingerprint"), cx)).child(
                        text_input(
                            &p.pin,
                            tr(
                                "粘贴完整的 64 位指纹",
                                "Paste the full 64-digit fingerprint",
                            ),
                            InputSize::Medium,
                            cx,
                            |i| i.tab_index(0),
                        ),
                    ),
                )
                .child(form::description(warning, cx))
                .child(controls().child(action(
                    "device-verify",
                    tr("已独立核对指纹", "I verified the fingerprint"),
                    Variant::Primary,
                    w,
                    cx,
                    Self::verify_target,
                )))
        }
    }
}
