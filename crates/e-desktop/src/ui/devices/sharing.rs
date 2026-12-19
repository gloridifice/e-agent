use super::{
    pairing::{address, inline_fingerprint, input},
    *,
};

pub(super) fn listen_hint(listening: Option<SocketAddrV4>, demo: bool) -> String {
    if let Some(addr) = listening {
        return addr.to_string();
    }
    if demo {
        return "192.168.1.10:8443".into();
    }
    // Ask the OS for the default route's source address. No datagram is sent.
    std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, 0))
        .and_then(|socket| {
            socket.connect((std::net::Ipv4Addr::new(192, 0, 2, 1), 9))?;
            socket.local_addr()
        })
        .ok()
        .and_then(|addr| match addr {
            std::net::SocketAddr::V4(addr) if addr.ip().is_private() => {
                Some(format!("{}:8443", addr.ip()))
            }
            _ => None,
        })
        .unwrap_or_default()
}

fn copy(
    id: &'static str,
    label: &'static str,
    value: String,
    w: &mut Window,
    cx: &Cx,
) -> Stateful<Div> {
    ghost_button(w, cx, id)
        .tab_index(0)
        .aria_label(label)
        .tooltip(tooltip(label))
        .child(glyph(Glyph::Copy, 14.))
        .on_click(click(cx, move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(value.clone()))
        }))
}

pub(super) fn identity(me: &e_runtime::remote::Peer, w: &mut Window, cx: &Cx) -> Div {
    controls()
        .child(form::description(tr("本机指纹", "Local fingerprint"), cx))
        .child(
            row()
                .flex_basis(mono(cx, 296.))
                .flex_grow(1.)
                .max_w_full()
                .gap(px(8.))
                .child(inline_fingerprint(&me.fingerprint, cx))
                .child(copy(
                    "device-copy-pin",
                    tr("复制指纹", "Copy fingerprint"),
                    me.fingerprint.clone(),
                    w,
                    cx,
                )),
        )
}

impl Desktop {
    fn toggle_host(&mut self, _: &mut Window, cx: &mut Cx) {
        let Some(panel) = self.devices.panel.as_mut() else {
            return;
        };
        if self.devices.data.host.listening.is_some() {
            panel.clear_code();
            self.device_command(Device::Host(Host::Stop));
            return;
        }
        let Some(address) = address(&panel.listen, cx) else {
            panel.error = Some(tr(
                "请输入本机私有 IPv4 地址和端口。",
                "Enter this device’s private IPv4 address and port.",
            ));
            return;
        };
        let name = panel.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            panel.error = Some(tr("请输入设备名。", "Enter a device name."));
            return;
        }
        self.device_command(Device::Host(Host::Start { address, name }));
    }

    fn issue(&mut self, custom: bool, w: &mut Window, cx: &mut Cx) {
        let Some(panel) = self.devices.panel.as_mut() else {
            return;
        };
        let password = custom.then(|| panel.custom.read(cx).value().to_string());
        if password.as_ref().is_some_and(String::is_empty) {
            panel.error = Some(tr("请输入自定义密码。", "Enter a custom password."));
            return;
        }
        panel.custom = secret(w, cx);
        panel.clear_code();
        panel.waiting_code = true;
        self.device_command(Device::Host(Host::Issue { password }));
    }

    pub(crate) fn show_pairing_code(&mut self, code: String, cx: &mut Cx) {
        let Some(panel) = self.devices.panel.as_mut().filter(|p| p.waiting_code) else {
            return;
        };
        panel.waiting_code = false;
        panel.code = Some(code);
        panel.expiry = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(60))
                .await;
            let _ = view.update(cx, |s, cx| {
                if let Some(panel) = &mut s.devices.panel {
                    panel.code = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn sharing_panel(
        &self,
        mut body: Stateful<Div>,
        p: &Panel,
        w: &mut Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        let host = &self.devices.data.host;
        let c = crate::theme::colors(cx);
        let warning = tr(
            "本地项目默认共享，非沙箱。访客可通过 Agent 在本机执行命令。",
            "Local projects are shared by default, not sandboxed. Visitors can run commands on this PC through agents.",
        );
        body = body
            .child(
                Toggle::new(
                    "device-host",
                    tr("允许局域网设备连接", "Allow LAN connections"),
                    host.listening.is_some(),
                )
                .on_toggle(w, cx, click(cx, Self::toggle_host))
                .tab_index(0)
                .focus_visible(move |b| b.bg(rgb(c.hover))),
            )
            .child(form::description(warning, cx));
        if let Some(addr) = host.listening {
            let name = host.identity.as_ref().map_or("", |me| me.name.as_str());
            body = body.child(
                controls()
                    .child(inline_details(name, addr.to_string(), cx).flex_1())
                    .child(copy(
                        "device-copy-address",
                        tr("复制地址", "Copy address"),
                        addr.to_string(),
                        w,
                        cx,
                    )),
            );
            if let Some(me) = &host.identity {
                body = body.child(identity(me, w, cx));
            }
            body = body.child(
                form::setting_row(form::description(tr("配对密码", "Pairing password"), cx)).child(
                    action(
                        "device-generate",
                        tr("生成一次性密码", "Generate one-time password"),
                        Variant::Primary,
                        w,
                        cx,
                        |s, w, cx| s.issue(false, w, cx),
                    ),
                ),
            );
            let active = form::description(
                tr(
                    "密码有效，请私下告知访客。",
                    "Password active. Share it privately.",
                ),
                cx,
            );
            if let Some(code) = &p.code {
                body = body.child(
                    controls()
                        .child(div().font(mono_font(cx)).child(code.clone()))
                        .child(active)
                        .child(
                            controls()
                                .ml_auto()
                                .child(copy(
                                    "device-copy-code",
                                    tr("复制密码", "Copy password"),
                                    code.clone(),
                                    w,
                                    cx,
                                ))
                                .child(action(
                                    "device-hide",
                                    tr("隐藏", "Hide"),
                                    Variant::Default,
                                    w,
                                    cx,
                                    |s, _, _| {
                                        if let Some(p) = &mut s.devices.panel {
                                            p.clear_code()
                                        }
                                    },
                                )),
                        ),
                );
            } else if host.challenge_active {
                body = body.child(active);
            }
            body = body.child(
                controls()
                    .child(div().flex_1().min_w(px(128.)).child(text_input(
                        &p.custom,
                        tr("自定义密码", "Custom password"),
                        InputSize::Medium,
                        cx,
                        |i| i.tab_index(0),
                    )))
                    .child(action(
                        "device-custom",
                        tr("设置密码", "Set password"),
                        Variant::Default,
                        w,
                        cx,
                        |s, w, cx| s.issue(true, w, cx),
                    )),
            );
        } else {
            body = body
                .child(input(
                    &p.name,
                    tr("设备名称", "Device name"),
                    tr("在局域网中显示的名称", "Name shown on the network"),
                    cx,
                ))
                .child(input(
                    &p.listen,
                    tr("本机地址与端口", "Local IP:port"),
                    "192.168.1.10:8443",
                    cx,
                ));
        }
        body = body.child(form::section(tr("共享项目", "Shared projects"),cx))
            .child(form::description(tr("共享对所有已获准的访客生效。隐藏项目不会停止共享。", "Sharing applies to all authorized visitors. Hiding a project does not stop sharing."),cx));
        if host.projects.is_empty() {
            body = body.child(form::description(
                tr("暂无可共享的本地项目。", "No local projects to share."),
                cx,
            ));
        }
        for (project, enabled) in &host.projects {
            let workspace = project.id.clone();
            let shared = *enabled;
            body = body.child(
                Toggle::new(
                    format!("share-{}", workspace.0),
                    project.name.clone(),
                    shared,
                )
                .content(inline_details(&project.name, project.path.clone(), cx))
                .on_toggle(
                    w,
                    cx,
                    click(cx, move |s, _, _| {
                        s.device_command(Device::Host(Host::Share {
                            workspace: workspace.clone(),
                            enabled: !shared,
                        }))
                    }),
                )
                .tab_index(0)
                .focus_visible(move |b| b.bg(rgb(c.hover))),
            );
        }
        body
    }
}
