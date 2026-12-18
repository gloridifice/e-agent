use super::*;

fn address(input: &Entity<InputState>, cx: &App) -> Option<SocketAddrV4> {
    input
        .read(cx)
        .value()
        .trim()
        .parse::<SocketAddrV4>()
        .ok()
        .filter(|a| a.ip().is_private() && a.port() != 0)
}

fn input(input: &Entity<InputState>, label: &'static str, cx: &App) -> Div {
    form::field(form::description(label, cx)).child(text_input(
        input,
        label,
        InputSize::Medium,
        cx,
        |i| i.tab_index(0),
    ))
}

pub(super) fn fingerprint(pin: &str, cx: &App) -> Div {
    let mut value = String::new();
    for (i, c) in pin.chars().enumerate() {
        if i != 0 && i % 8 == 0 {
            value.push(' ');
        }
        value.push(c);
    }
    div()
        .flex_none()
        .font(mono_font(cx))
        .text_size(mono(cx, 12.))
        .child(value)
}

impl Desktop {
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
        w.focus(&panel.focus, cx);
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
            self.device_page(true, w, cx);
        }
    }

    fn start_host(&mut self, _: &mut Window, cx: &mut Cx) {
        let Some(panel) = self.devices.panel.as_mut() else {
            return;
        };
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

    pub(super) fn pairing_panel(
        &self,
        mut body: Stateful<Div>,
        p: &Panel,
        w: &mut Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        let data = &self.devices.data;
        let colors = crate::theme::colors(cx);
        body = body.child(form::section(
            tr("访问其他设备", "Visit another device"),
            cx,
        ));
        if let Some((addr, id)) = &p.verified {
            body = body
                .child(addr.to_string())
                .child(fingerprint(id.fingerprint(), cx))
                .child(input(
                    &p.password,
                    tr("主机配对密码", "Host pairing password"),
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
                                p.remember = !p.remember
                            }
                        }),
                    )
                    .tab_index(0)
                    .focus_visible(move |b| b.bg(rgb(colors.hover))),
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
                        .child(action(
                            "device-back",
                            tr("更改目标", "Change target"),
                            Variant::Default,
                            w,
                            cx,
                            |s, w, cx| {
                                if let Some(p) = &mut s.devices.panel {
                                    p.reset_target(w, cx)
                                }
                            },
                        )),
                );
        } else {
            body = body.child(controls().child(command(
                "device-discover",
                tr("发现局域网设备", "Discover LAN devices"),
                Variant::Default,
                w,
                cx,
                || Device::Discover,
            )));
            for (i, (peer, addr)) in data.discovered.iter().enumerate() {
                let addr = *addr;
                body = body.child(
                    row()
                        .flex_none()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(format!("{} · {addr}", peer.name)),
                        )
                        .child(action(
                            ("device-use", i),
                            tr("填入地址", "Use address"),
                            Variant::Default,
                            w,
                            cx,
                            move |s, w, cx| {
                                if let Some(p) = &mut s.devices.panel {
                                    p.reset_target(w, cx);
                                    p.address.update(cx, |field, cx| {
                                        field.set_value(addr.to_string(), w, cx)
                                    });
                                    p.pin.update(cx, |field, cx| {
                                        field.set_value("", w, cx);
                                        field.focus(w, cx);
                                    });
                                }
                            },
                        )),
                );
            }
            let warning = tr(
                "发现结果不可信。请通过其他渠道向主机本人核对指纹，确认无误后再输入密码。",
                "Discovery is unverified. Check the fingerprint directly with the host over another channel before entering a password.",
            );
            body = body
                .child(input(
                    &p.address,
                    tr(
                        "主机 IPv4:端口（如 192.168.1.5:8443）",
                        "Host IPv4:port (e.g. 192.168.1.5:8443)",
                    ),
                    cx,
                ))
                .child(form::description(warning, cx))
                .child(input(&p.pin, tr("主机指纹", "Host fingerprint"), cx))
                .child(controls().child(action(
                    "device-verify",
                    tr("已独立核对指纹", "I verified the fingerprint"),
                    Variant::Primary,
                    w,
                    cx,
                    Self::verify_target,
                )));
        }
        body = body.child(form::section(tr("在本机托管", "Host on this device"), cx));
        if let Some(addr) = data.host.listening {
            let name = data.host.identity.as_ref().map_or("", |p| p.name.as_str());
            body = body.child(form::setting_row(format!("{name} · {addr}")).child(action(
                "device-stop",
                tr("停止托管", "Stop hosting"),
                Variant::Danger,
                w,
                cx,
                |s, _, _| {
                    if let Some(p) = &mut s.devices.panel {
                        p.clear_code();
                    }
                    s.device_command(Device::Host(Host::Stop));
                },
            )));
            if let Some(code) = &p.code {
                body = body.child(
                    form::setting_row(div().font(mono_font(cx)).child(code.clone())).child(action(
                        "device-hide",
                        tr("隐藏密码", "Hide password"),
                        Variant::Ghost,
                        w,
                        cx,
                        |s, _, _| {
                            if let Some(p) = &mut s.devices.panel {
                                p.clear_code()
                            }
                        },
                    )),
                );
            }
            if data.host.challenge_active {
                body = body.child(form::description(
                    tr(
                        "密码有效。请私下告知访客。",
                        "Password active. Share it privately with the visitor.",
                    ),
                    cx,
                ));
            }
            body = body
                .child(input(&p.custom, tr("自定义密码", "Custom password"), cx))
                .child(
                    controls()
                        .child(action(
                            "device-generate",
                            tr("生成一次性密码", "Generate one-time password"),
                            Variant::Primary,
                            w,
                            cx,
                            |s, w, cx| s.issue(false, w, cx),
                        ))
                        .child(action(
                            "device-custom",
                            tr("使用自定义密码", "Use custom password"),
                            Variant::Default,
                            w,
                            cx,
                            |s, w, cx| s.issue(true, w, cx),
                        )),
                );
        } else {
            let warning = tr(
                "普通本地项目默认共享。请先在“已连接”中检查共享范围。访客可通过 Agent 在本机执行命令，项目不是沙箱。",
                "Local projects are shared by default. Review sharing in Connected first. Visitors can run commands through agents on this device. Projects are not sandboxes.",
            );
            body = body
                .child(form::description(warning, cx))
                .child(input(&p.name, tr("本机设备名", "Device name"), cx))
                .child(input(
                    &p.listen,
                    tr("本机私有 IPv4:端口", "Local private IPv4:port"),
                    cx,
                ))
                .child(controls().child(action(
                    "device-host",
                    tr("开启局域网托管", "Start LAN hosting"),
                    Variant::Default,
                    w,
                    cx,
                    Self::start_host,
                )));
        }
        body
    }
}
