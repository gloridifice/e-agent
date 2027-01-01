use super::{
    pairing::{address, fingerprint},
    *,
};
use e_native_ui::components::input::{input, read_only_field};

#[cfg(test)]
mod tests;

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
        .child(glyph(Glyph::Copy, surface::ICON_SIZE))
        .on_click(click(cx, move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(value.clone()))
        }))
}

pub(super) fn identity(me: &e_runtime::remote::Peer, w: &mut Window, cx: &Cx) -> Div {
    let details = column()
        .gap(px(4.))
        .child(tr("本机指纹", "Local fingerprint"))
        .child(fingerprint(&me.fingerprint, cx));
    surface::property_row(
        surface::label(Glyph::ShieldCheck, details),
        copy(
            "device-copy-pin",
            tr("复制指纹", "Copy fingerprint"),
            me.fingerprint.clone(),
            w,
            cx,
        ),
        false,
    )
}

impl Desktop {
    pub(crate) fn sync_lan_projects(&mut self, first: bool) {
        if self.demo || !crate::lan_enabled() {
            return;
        }
        let restore = self.devices.sharing.as_ref().filter(|s| first && s.enabled);
        let Some(saved) = restore else {
            if self.devices.open() || self.devices.data.host.listening.is_some() {
                self.register_local_projects();
            }
            return;
        };
        let address = saved.address;
        let name = saved.name.clone();
        if !address.ip().is_private() || address.port() == 0 || !discovery::valid_name(&name) {
            self.local_error(tr(
                "请在「共享本机」中检查设备名称、局域网地址和端口。",
                "Check the device name, LAN address and port in Share this PC.",
            ));
            return;
        }
        if self.register_local_projects() {
            self.device_command(Device::Host(Host::Start { address, name }));
        }
    }

    fn toggle_host(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(panel) = self.devices.panel.as_mut() else {
            return;
        };
        if self.devices.data.host.listening.is_some() {
            panel.code = None;
            panel.issuing = None;
            self.device_command(Device::Host(Host::Stop));
            if let Some(mut saved) = self.devices.sharing.clone() {
                saved.enabled = false;
                self.save_lan_sharing(saved, cx);
            }
            return;
        }
        let Some(address) = address(&panel.listen, cx) else {
            panel.share_collapsed = false;
            panel.error = Some(FieldError::new(
                &panel.listen,
                tr(
                    "请输入本机私有 IPv4 地址和端口。",
                    "Enter this device’s private IPv4 address and port.",
                ),
                cx,
            ));
            panel.listen.update(cx, |field, cx| field.focus(w, cx));
            return;
        };
        let name = panel.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            panel.share_collapsed = false;
            panel.error = Some(FieldError::new(
                &panel.name,
                tr("请输入设备名。", "Enter a device name."),
                cx,
            ));
            panel.name.update(cx, |field, cx| field.focus(w, cx));
            return;
        }
        self.device_command(Device::Host(Host::Start { address, name }));
    }

    fn issue(&mut self, custom: bool, w: &mut Window, cx: &mut Cx) {
        if self.devices.data.host.listening.is_none() {
            return;
        }
        let request = self.devices.request();
        let Some(panel) = self.devices.panel.as_mut() else {
            return;
        };
        if panel.issuing.is_some() {
            return;
        }
        let password = custom.then(|| panel.custom.read(cx).value().to_string());
        if password.as_ref().is_some_and(String::is_empty) {
            panel.error = Some(FieldError::new(
                &panel.custom,
                tr("请输入自定义密码。", "Enter a custom password."),
                cx,
            ));
            panel.custom.update(cx, |field, cx| field.focus(w, cx));
            return;
        }
        panel.custom = secret(w, cx);
        panel.code = None;
        panel.issuing = Some(request);
        panel.error = None;
        if !self.dispatch(Command::Device(Device::Host(Host::Issue {
            request,
            password,
        }))) {
            self.pairing_issue_failed(request, cx);
        }
    }

    pub(crate) fn pairing_issued(&mut self, request: u64, expected: u64, code: Option<String>) {
        let Some(panel) = self
            .devices
            .panel
            .as_mut()
            .filter(|p| p.issuing == Some(request))
        else {
            return;
        };
        panel.issuing = None;
        if let Some((generation, deadline)) = self.devices.deadline
            && generation == expected
            && deadline > Instant::now()
        {
            panel.code = code
                .filter(|code| code.len() == 8 && code.bytes().all(|b| b.is_ascii_digit()))
                .map(|code| (generation, code));
        }
    }

    pub(crate) fn pairing_issue_failed(&mut self, request: u64, cx: &mut Cx) {
        if let Some(panel) = self
            .devices
            .panel
            .as_mut()
            .filter(|p| p.issuing == Some(request))
        {
            panel.issuing = None;
            panel.share_collapsed = false;
            panel.error = Some(FieldError::new(
                &panel.custom,
                tr(
                    "无法开启配对。自定义密码需要 8 至 128 个 UTF-8 字节。",
                    "Could not open pairing. A custom password needs 8–128 UTF-8 bytes.",
                ),
                cx,
            ));
        }
    }

    pub(super) fn schedule_pairing_countdown(&mut self, cx: &mut Cx) {
        let Some((generation, end)) = self.devices.deadline else {
            return;
        };
        let Some(panel) = self
            .devices
            .panel
            .as_mut()
            .filter(|p| p.page == Page::Share && p.expiry.is_none())
        else {
            return;
        };
        if end <= Instant::now() {
            return;
        }
        panel.expiry = Some(cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(
                        end.saturating_duration_since(Instant::now())
                            .min(Duration::from_secs(1)),
                    )
                    .await;
                let alive = view
                    .update(cx, |s, cx| {
                        let Some(p) = s.devices.panel.as_mut().filter(|p| {
                            p.page == Page::Share && s.devices.deadline == Some((generation, end))
                        }) else {
                            return false;
                        };
                        let alive = Instant::now() < end;
                        if !alive {
                            p.code = None;
                        }
                        cx.notify();
                        alive
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        }));
    }

    pub(super) fn sharing_panel(
        &self,
        mut body: Stateful<Div>,
        p: &Panel,
        width: Pixels,
        w: &mut Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        let host = &self.devices.data.host;
        let warning = tr(
            "开启后，重启将自动恢复共享。本地项目默认共享，不受沙箱保护。\n访客可通过 Agent 在本机执行命令。",
            "Sharing resumes on startup. Local projects are shared by default, not sandboxed. Visitors can run commands on this PC through agents.",
        );
        let title = tr("允许局域网设备连接", "Allow LAN connections");
        let enabled = host.listening.is_some();
        let toggle = Toggle::new("device-host", title, enabled)
            .outlined()
            .content(state_label(enabled, cx))
            .on_toggle(w, cx, click(cx, Self::toggle_host))
            .tab_index(0)
            .w(px(68.) + w.rem_size() * 2.);
        let host_row = surface::parent_row(
            "device-share-group",
            (Glyph::MonitorUp, title),
            None,
            toggle,
            !p.share_collapsed,
            width < w.rem_size() * 27.,
            cx,
        )
        .on_click(click(cx, |s, w, cx| {
            if let Some(p) = &mut s.devices.panel {
                p.share_collapsed = !p.share_collapsed;
                if !w.last_input_was_keyboard() {
                    w.focus(&p.focus, cx);
                }
            }
        }));
        let (host_row, _) = surface::help_row(host_row, warning, &p.scroll, true, w, cx);
        body = body.child(surface::control(host_row, cx));
        if p.share_collapsed {
            return body;
        }
        let child_width = width - surface::label_inset();
        let narrow = child_width < w.rem_size() * 34.;
        let settings = if let Some(addr) = host.listening {
            let name = host.identity.as_ref().map_or("", |me| me.name.as_str());
            let device = surface::property_row(
                surface::label(Glyph::Monitor, inline_details(name, addr.to_string(), cx)),
                copy(
                    "device-copy-address",
                    tr("复制地址", "Copy address"),
                    addr.to_string(),
                    w,
                    cx,
                ),
                false,
            );
            let pairing = self.pairing_code(p, narrow, w, cx);
            let title = tr("自定义密码", "Custom password");
            let password = input(&p.custom, cx, |i| i.aria_label(title).tab_index(0));
            let editor = controls()
                .child(div().flex_1().min_w(px(100.)).max_w_full().child(password))
                .child(action(
                    "device-custom",
                    tr("设置密码", "Set password"),
                    Variant::Default,
                    w,
                    cx,
                    |s, w, cx| s.issue(true, w, cx),
                ));
            let custom = column()
                .gap(px(4.))
                .child(surface::field_row(Glyph::Lock, title, editor, narrow))
                .children(p.feedback(&p.custom, cx));
            surface::grouped([device, pairing, custom], cx)
        } else {
            surface::grouped(
                [
                    p.input_row(
                        &p.name,
                        Glyph::Monitor,
                        tr("设备名称", "Device name"),
                        tr("在局域网中显示的名称", "Name shown on the network"),
                        narrow,
                        cx,
                    ),
                    p.input_row(
                        &p.listen,
                        Glyph::Globe,
                        tr("本机地址与端口", "Local IP:port"),
                        "192.168.1.10:8443",
                        narrow,
                        cx,
                    ),
                ],
                cx,
            )
        };
        body.child(surface::branches(
            [settings, self.shared_projects(w, cx)],
            cx,
        ))
    }

    fn pairing_code(&self, p: &Panel, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let now = Instant::now();
        let active = self.devices.deadline.filter(|(_, end)| *end > now);
        let status = if p.issuing.is_some() {
            form::description(tr("正在开启配对…", "Opening pairing…"), cx)
        } else if let Some((_, end)) = active {
            let remaining = end.saturating_duration_since(now);
            let left = remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0);
            form::description(
                format!(
                    "{} · {}:{:02}",
                    tr("请私下分享", "Share privately"),
                    left / 60,
                    left % 60
                ),
                cx,
            )
        } else {
            form::description(tr("未开启新设备配对。", "Not accepting new pairings."), cx)
        };
        let label = column()
            .gap(px(2.))
            .child(tr("一次性配对", "One-time pairing"))
            .child(status.text_size(type_size(12.)));
        let (generate, variant) = if active.is_some() {
            (tr("重新生成配对码", "Regenerate code"), Variant::Default)
        } else {
            (tr("生成配对码", "Generate code"), Variant::Primary)
        };
        let generate = action("device-generate", generate, variant, w, cx, |s, w, cx| {
            s.issue(false, w, cx)
        });
        if let Some((generation, _)) = active
            && let Some((_, code)) = p.code.as_ref().filter(|(id, _)| *id == generation)
        {
            let editor = controls()
                .child(Self::code_field(generation, code, w, cx))
                .child(generate);
            surface::field_row(Glyph::Link, label, editor, narrow)
        } else {
            surface::property_row(surface::label(Glyph::Link, label), generate, false)
        }
    }

    fn code_field(
        generation: u64,
        code: &str,
        w: &mut Window,
        cx: &Cx,
    ) -> impl IntoElement + use<> {
        let copy = tool(
            w,
            cx,
            "device-copy-code",
            Glyph::Copy,
            tr("复制配对码", "Copy code"),
        )
        .map_button(|b| b.tab_index(0))
        .on_click(click(cx, move |s, _, cx| {
            if s.devices
                .deadline
                .is_some_and(|(id, end)| id == generation && end > Instant::now())
                && let Some((_, code)) = s
                    .devices
                    .panel
                    .as_ref()
                    .and_then(|p| p.code.as_ref())
                    .filter(|(id, _)| *id == generation)
            {
                cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
            }
        }));
        let hide = tool(w, cx, "device-hide", Glyph::EyeOff, tr("隐藏", "Hide"))
            .map_button(|b| b.tab_index(0))
            .on_click(click(cx, |s, _, _| {
                if let Some(p) = &mut s.devices.panel {
                    p.code = None;
                }
            }));
        let digits = div()
            .flex_none()
            .font(mono_font(cx))
            .text_size(mono(cx, 16.))
            .child(format!("{} {}", &code[..4], &code[4..]));
        read_only_field(cx)
            .flex_grow(1.)
            .flex_shrink_0()
            .child(digits)
            .child(div().flex_1().min_w(px(6.)))
            .child(copy)
            .child(hide)
    }

    fn shared_projects(&self, w: &mut Window, cx: &Cx) -> Div {
        let host = &self.devices.data.host;
        let scope = tr(
            "共享对所有已获准的访客生效。隐藏项目不会停止共享。",
            "Sharing applies to all authorized visitors. Hiding a project does not stop sharing.",
        );
        let heading = controls()
            .child(surface::section(tr("共享项目", "Shared projects"), cx))
            .child(
                form::description(scope, cx)
                    .text_size(type_size(12.))
                    .max_w_full(),
            );
        let projects = surface::list().child(heading);
        if host.projects.is_empty() {
            return projects.child(form::description(
                tr("暂无可共享的本地项目。", "No local projects to share."),
                cx,
            ));
        }
        let rows = host.projects.iter().map(|(project, enabled)| {
            let workspace = project.id.clone();
            let shared = *enabled;
            switch_row(
                format!("share-{}", workspace.0),
                project.name.clone(),
                cards::project_label(&project.name, &project.path, cx),
                shared,
                cx,
            )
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
        });
        projects.child(surface::grouped(rows, cx))
    }
}
