use super::*;
use e_runtime::remote::Peer;

fn nearby(data: &Devices) -> impl Iterator<Item = &(Peer, SocketAddrV4)> {
    let mut seen: std::collections::HashSet<_> =
        data.outgoing.iter().map(|v| v.server.clone()).collect();
    data.discovered.iter().filter(move |(peer, _)| {
        peer.fingerprint
            .parse::<ServerId>()
            .is_ok_and(|id| seen.insert(id))
    })
}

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
    let groups = pin
        .as_bytes()
        .chunks(8)
        .map(String::from_utf8_lossy)
        .collect::<Vec<_>>();
    div()
        .min_w_0()
        .max_w_full()
        .font(mono_font(cx))
        .text_size(mono(cx, 12.))
        .text_color(rgb(crate::theme::colors(cx).text_secondary))
        .child(groups.join(" "))
}

impl Desktop {
    fn enter_target(&mut self, addr: Option<SocketAddrV4>, w: &mut Window, cx: &mut Cx) {
        self.cancel_device_pairing();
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
        p.target = addr;
        if addr.is_some() {
            p.password.update(cx, |field, cx| field.focus(w, cx));
        }
    }

    fn choose_address(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(panel) = self.devices.panel.as_mut() else {
            return;
        };
        let Some(addr) = address(&panel.address, cx) else {
            panel.error = Some(FieldError::new(
                &panel.address,
                tr(
                    "请输入私有 IPv4 地址和端口。",
                    "Enter a private IPv4 address and port.",
                ),
                cx,
            ));
            panel.address.update(cx, |field, cx| field.focus(w, cx));
            return;
        };
        panel.error = None;
        panel.target = Some(addr);
        panel.scroll = ScrollHandle::new();
        panel.password.update(cx, |field, cx| field.focus(w, cx));
    }

    fn connect_device(&mut self, w: &mut Window, cx: &mut Cx) {
        let request = self.devices.request();
        let Some(panel) = self.devices.panel.as_mut() else {
            return;
        };
        let Some(address) = panel.target else {
            return;
        };
        let password = panel.password.read(cx).value().to_string();
        if password.is_empty() {
            panel.error = Some(FieldError::new(
                &panel.password,
                tr(
                    "请输入主机提供的配对码或密码。",
                    "Enter the code or password from the host.",
                ),
                cx,
            ));
            panel.password.update(cx, |field, cx| field.focus(w, cx));
            return;
        }
        let command = Device::Pair {
            request,
            address,
            secret: password,
            remember: panel.remember,
        };
        panel.password = secret(w, cx);
        panel.error = None;
        panel.pair_request = Some(request);
        w.focus(&panel.focus, cx);
        if !self.dispatch(Command::Device(command))
            && let Some(panel) = &mut self.devices.panel
        {
            panel.pair_request = None;
            panel.error = Some(FieldError::new(
                &panel.password,
                tr("无法开始配对。", "Could not start pairing."),
                cx,
            ));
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
            let refresh = ghost_button(w, cx, "device-discover")
                .tab_index(0)
                .child(glyph(Glyph::RefreshCw, 14.))
                .child(if data.discovering {
                    tr("正在查找…", "Searching…")
                } else {
                    tr("刷新", "Refresh")
                })
                .on_click(click(cx, |s, _, _| s.device_command(Device::Discover)));
            body = body.child(
                surface::card(cx).child(
                    form::setting_row(surface::leading(
                        glyph(Glyph::Radar, surface::ICON_SIZE),
                        tr("局域网中的设备", "LAN devices"),
                    ))
                    .child(
                        controls().child(refresh).child(
                            button(w, cx, "device-manual")
                                .tab_index(0)
                                .child(glyph(Glyph::Plus, 14.))
                                .child(tr("手动输入地址", "Enter address"))
                                .on_click(click(cx, |s, w, cx| s.enter_target(None, w, cx))),
                        ),
                    ),
                ),
            );
            let mut hosts = nearby(data).peekable();
            if hosts.peek().is_none() {
                let hint = tr(
                    "请确认对方已在同一局域网开启共享。",
                    "Check that sharing is on and both devices are on the same network.",
                );
                return body.child(
                    surface::card(cx)
                        .min_h(px(172.))
                        .items_center()
                        .justify_center()
                        .child(
                            glyph(Glyph::MonitorSmartphone, 26.).text_color(rgb(c.text_secondary)),
                        )
                        .child(if data.discovering {
                            tr("正在查找附近的设备…", "Looking for devices…")
                        } else {
                            tr("未发现新的设备", "No new devices found")
                        })
                        .child(form::description(hint, cx).text_center()),
                );
            }
            let mut devices = surface::card(cx).gap(px(4.));
            for (peer, addr) in hosts {
                let addr = *addr;
                let id = format!("device-use-{}", peer.fingerprint.to_ascii_lowercase());
                let contents = row()
                    .min_w_0()
                    .gap(px(10.))
                    .child(glyph(Glyph::Monitor, 16.))
                    .child(
                        column()
                            .flex_1()
                            .gap(px(2.))
                            .child(peer.name.clone())
                            .child(form::description(addr.to_string(), cx)),
                    )
                    .child(
                        row()
                            .flex_none()
                            .gap(px(4.))
                            .text_size(type_size(13.))
                            .text_color(rgb(c.accent))
                            .child(tr("连接", "Connect"))
                            .child(glyph(Glyph::ChevronRight, 14.)),
                    );
                devices = devices.child(
                    ghost_button(w, cx, id)
                        .tab_index(0)
                        .row_gutter()
                        .py(px(8.))
                        .text_size(type_size(15.))
                        .text_color(rgb(c.text))
                        .child(contents.flex_1())
                        .on_click(click(cx, move |s, w, cx| s.enter_target(Some(addr), w, cx))),
                );
            }
            return body.child(devices);
        }
        body.child(self.pairing_form(p, w, cx))
    }

    fn pairing_form(&self, p: &Panel, w: &mut Window, cx: &Cx) -> Div {
        let data = &self.devices.data;
        let c = crate::theme::colors(cx);
        let mut body = surface::card(cx).py(px(14.)).gap(px(14.));
        let back = ghost_button(w, cx, "device-back")
            .tab_index(0)
            .child(glyph(Glyph::ArrowLeft, 14.))
            .child(tr("返回设备列表", "Back to devices"))
            .on_click(click(cx, |s, w, cx| {
                s.cancel_device_pairing();
                if let Some(p) = &mut s.devices.panel {
                    p.entering = false;
                    p.reset_target(w, cx);
                    p.scroll = ScrollHandle::new();
                    w.focus(&p.focus, cx);
                }
            }));
        if let Some(addr) = p.target {
            let status = p.pair_request.map(|request| {
                data.pairing
                    .filter(|(id, _)| *id == request)
                    .map_or(Pairing::Waiting, |(_, status)| status)
            });
            body = body.child(
                form::setting_row(surface::leading(
                    glyph(Glyph::Monitor, surface::ICON_SIZE),
                    addr.to_string(),
                ))
                .child(back),
            );
            match status {
                Some(Pairing::Waiting) => {
                    return body
                        .child(form::description(
                            tr(
                                "正在配对，等待主机批准…",
                                "Pairing and waiting for host approval…",
                            ),
                            cx,
                        ))
                        .child(controls().child(action(
                            "pair-cancel",
                            tr("取消配对", "Cancel pairing"),
                            Variant::Default,
                            w,
                            cx,
                            |s, w, cx| {
                                s.cancel_device_pairing();
                                if let Some(panel) = &s.devices.panel {
                                    panel.password.update(cx, |field, cx| field.focus(w, cx));
                                }
                            },
                        )));
                }
                Some(Pairing::Complete) => {
                    return body
                        .child(form::description(
                            tr(
                                "已连接。可在设备管理中添加项目。",
                                "Connected. Add a workspace in Devices.",
                            ),
                            cx,
                        ))
                        .child(controls().child(action(
                            "pair-devices",
                            tr("设备管理", "Devices"),
                            Variant::Primary,
                            w,
                            cx,
                            |s, w, cx| s.device_page(Page::Manage, w, cx),
                        )));
                }
                Some(Pairing::Failed | Pairing::Incompatible) => {
                    let message = if status == Some(Pairing::Incompatible) {
                        tr(
                            "局域网协议版本不兼容。请在两台设备上使用匹配的版本。",
                            "Incompatible LAN protocol. Use matching builds on both devices.",
                        )
                    } else {
                        tr(
                            "配对未完成。请检查地址、密码和主机批准，然后重试。",
                            "Pairing did not complete. Check the address, secret and host approval before retrying.",
                        )
                    };
                    body = body.child(form::description(message, cx).text_color(rgb(c.error)));
                }
                None => (),
            }
            body.child(input(
                &p.password,
                tr("配对码或密码", "Code or password"),
                if self.demo {
                    tr("仅输入模拟密码", "Use a dummy secret only")
                } else {
                    tr("由主机私下提供", "Shared privately by the host")
                },
                cx,
            ))
            .child(
                switch_row(
                    "device-remember",
                    tr("记住此设备", "Remember device"),
                    column()
                        .child(tr("记住此设备", "Remember device"))
                        .child(form::description(
                            tr("关闭后仅临时连接。", "Leave off for temporary access."),
                            cx,
                        )),
                    p.remember,
                    cx,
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
                .tab_index(0),
            )
            .child(
                controls()
                    .child(action(
                        "device-connect",
                        tr("连接", "Connect"),
                        Variant::Primary,
                        w,
                        cx,
                        Self::connect_device,
                    ))
                    .children(p.feedback(&p.password, cx)),
            )
        } else {
            body.child(
                form::setting_row(surface::leading(
                    glyph(Glyph::Globe, surface::ICON_SIZE),
                    tr("手动输入地址", "Enter address"),
                ))
                .child(back),
            )
            .child(input(
                &p.address,
                tr("主机地址", "Host address"),
                "192.168.1.5:8443",
                cx,
            ))
            .child(
                controls()
                    .child(action(
                        "device-address-next",
                        tr("继续", "Continue"),
                        Variant::Primary,
                        w,
                        cx,
                        Self::choose_address,
                    ))
                    .children(p.feedback(&p.address, cx)),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Devices, Peer, SocketAddrV4, nearby};
    use e_client::devices::VisitorView;

    #[test]
    fn nearby_tracks_outgoing_identities_across_refresh_and_removal() {
        let hint = |hex: &str, n| {
            let peer = Peer {
                name: "Studio".into(),
                fingerprint: hex.repeat(32),
            };
            (peer, SocketAddrV4::new([192, 168, 1, n].into(), 8443))
        };
        let host = |hex, trusted: bool| VisitorView {
            server: hint(hex, 1).0.fingerprint.parse().unwrap(),
            name: "Studio".into(),
            address: hint(hex, 4).1,
            connected: !trusted,
            reconnecting: false,
            trusted,
            available: vec![],
        };
        let mut data = Devices {
            discovered: vec![hint("AA", 2), hint("bb", 3), hint("cc", 4), hint("CC", 5)],
            outgoing: vec![host("aa", true), host("bb", false)],
            ..Default::default()
        };
        data.host.trusted.push(hint("cc", 4).0);
        let visible = |data: &Devices| {
            nearby(data)
                .map(|(p, _)| p.fingerprint.to_ascii_lowercase())
                .collect::<Vec<_>>()
        };
        assert_eq!(visible(&data), ["cc".repeat(32)]);
        data.outgoing[0].reconnecting = true;
        data.discovered[0] = hint("aa", 7);
        data.outgoing.push(host("cc", true));
        assert!(visible(&data).is_empty());
        data.outgoing.remove(1);
        assert_eq!(visible(&data), ["bb".repeat(32)]);
        data.outgoing.remove(0);
        assert_eq!(visible(&data), ["aa".repeat(32), "bb".repeat(32)]);
    }
}
