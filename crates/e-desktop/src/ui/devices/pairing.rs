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

    pub(super) fn pairing_actions(
        &self,
        p: &Panel,
        icons_only: bool,
        w: &mut Window,
        cx: &Cx,
    ) -> Div {
        if p.entering {
            return controls().child(
                surface::header_action(
                    w,
                    cx,
                    "device-back",
                    Glyph::ArrowLeft,
                    tr("返回设备列表", "Back to devices"),
                    icons_only,
                )
                .tab_index(0)
                .on_click(click(cx, |s, w, cx| {
                    s.cancel_device_pairing();
                    if let Some(p) = &mut s.devices.panel {
                        p.entering = false;
                        p.reset_target(w, cx);
                        p.scroll = ScrollHandle::new();
                        w.focus(&p.focus, cx);
                    }
                })),
            );
        }
        let refresh = if self.devices.data.discovering {
            tr("正在查找…", "Searching…")
        } else {
            tr("刷新", "Refresh")
        };
        controls()
            .child(
                surface::header_action(
                    w,
                    cx,
                    "device-discover",
                    Glyph::RefreshCw,
                    refresh,
                    icons_only,
                )
                .tab_index(0)
                .on_click(click(cx, |s, _, _| s.device_command(Device::Discover))),
            )
            .child(
                surface::header_action(
                    w,
                    cx,
                    "device-manual",
                    Glyph::Plus,
                    tr("手动输入地址", "Enter address"),
                    icons_only,
                )
                .tab_index(0)
                .on_click(click(cx, |s, w, cx| s.enter_target(None, w, cx))),
            )
    }

    pub(super) fn pairing_panel(
        &self,
        mut body: Stateful<Div>,
        p: &Panel,
        narrow: bool,
        w: &mut Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        let data = &self.devices.data;
        let c = crate::theme::colors(cx);
        if !p.entering {
            body = body.child(surface::section(tr("局域网中的设备", "LAN devices"), cx));
            let mut hosts = nearby(data).peekable();
            if hosts.peek().is_none() {
                let hint = tr(
                    "请确认对方已在同一局域网开启共享。",
                    "Check that sharing is on and both devices are on the same network.",
                );
                let title = if data.discovering {
                    tr("正在查找附近的设备…", "Looking for devices…")
                } else {
                    tr("未发现新的设备", "No new devices found")
                };
                return body.child(
                    empty_card(Glyph::MonitorSmartphone, title, cx)
                        .child(form::description(hint, cx).text_center()),
                );
            }
            let devices = hosts.map(|(peer, addr)| {
                let addr = *addr;
                let id = format!("device-use-{}", peer.fingerprint.to_ascii_lowercase());
                let label = surface::label(
                    Glyph::Monitor,
                    inline_details(&peer.name, addr.to_string(), cx),
                );
                let connect = row()
                    .flex_none()
                    .gap(px(4.))
                    .text_size(type_size(13.))
                    .text_color(rgb(c.accent))
                    .child(tr("连接", "Connect"))
                    .child(glyph(Glyph::ChevronRight, 14.));
                ghost_button(w, cx, id)
                    .tab_index(0)
                    .row_gutter()
                    .py_0()
                    .text_size(type_size(15.))
                    .text_color(rgb(c.text))
                    .child(surface::property_row(label, connect, false).flex_1())
                    .on_click(click(cx, move |s, w, cx| s.enter_target(Some(addr), w, cx)))
            });
            return body.child(surface::grouped(devices, cx));
        }
        body.child(self.pairing_form(p, narrow, w, cx))
    }

    fn pairing_form(&self, p: &Panel, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let data = &self.devices.data;
        let c = crate::theme::colors(cx);
        let mut body = surface::list();
        if let Some(addr) = p.target {
            let status = p.pair_request.map(|request| {
                data.pairing
                    .filter(|(id, _)| *id == request)
                    .map_or(Pairing::Waiting, |(_, status)| status)
            });
            body = body.child(surface::section(addr.to_string(), cx));
            match status {
                Some(Pairing::Waiting) => {
                    let cancel = action(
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
                    );
                    let message = tr(
                        "正在配对，等待主机批准…",
                        "Pairing and waiting for host approval…",
                    );
                    return body.child(surface::property(
                        surface::label(Glyph::Hourglass, message),
                        controls().child(cancel),
                        narrow,
                        cx,
                    ));
                }
                Some(Pairing::Complete) => {
                    let manage = action(
                        "pair-devices",
                        tr("设备管理", "Devices"),
                        Variant::Primary,
                        w,
                        cx,
                        |s, w, cx| s.device_page(Page::Manage, w, cx),
                    );
                    let message = tr(
                        "已连接。可在设备管理中添加项目。",
                        "Connected. Add a workspace in Devices.",
                    );
                    return body.child(surface::property(
                        surface::label(Glyph::CircleCheck, message),
                        controls().child(manage),
                        narrow,
                        cx,
                    ));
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
            let password = p.input_row(
                &p.password,
                Glyph::Lock,
                tr("配对码或密码", "Code or password"),
                if self.demo {
                    tr("仅输入模拟密码", "Use a dummy secret only")
                } else {
                    tr("由主机私下提供", "Shared privately by the host")
                },
                narrow,
                cx,
            );
            let title = tr("记住此设备", "Remember device");
            let remember = switch_row(
                "device-remember",
                title,
                surface::label(Glyph::MonitorSmartphone, title),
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
            );
            let (remember, _) = surface::help_row(
                remember,
                tr("关闭后仅临时连接。", "Leave off for temporary access."),
                &p.scroll,
                true,
                w,
                cx,
            );
            body.child(surface::grouped([password, div().child(remember)], cx))
                .child(controls().justify_end().child(action(
                    "device-connect",
                    tr("连接", "Connect"),
                    Variant::Primary,
                    w,
                    cx,
                    Self::connect_device,
                )))
        } else {
            let address = p.input_row(
                &p.address,
                Glyph::Globe,
                tr("主机地址", "Host address"),
                "192.168.1.5:8443",
                narrow,
                cx,
            );
            body.child(surface::section(tr("手动输入地址", "Enter address"), cx))
                .child(surface::control(address, cx))
                .child(controls().justify_end().child(action(
                    "device-address-next",
                    tr("继续", "Continue"),
                    Variant::Primary,
                    w,
                    cx,
                    Self::choose_address,
                )))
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
