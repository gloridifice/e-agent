use super::*;
use e_client::devices::{ProjectView, VisitorView};
use e_native_ui::{
    Glyph,
    components::{glyph, motion::mix},
};

impl Mobile {
    pub(super) fn devices(&self, sidebar: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.connect.adding || self.devices.outgoing.is_empty() {
            return self.pairing(sidebar, w, cx);
        }
        let mut hosts = column()
            .w_full()
            .max_w(px(580.))
            .gap(px(6.))
            .flex_shrink_0()
            .child(form::section("Remote hosts", cx));
        for (i, host) in self.devices.outgoing.iter().enumerate() {
            hosts = hosts.child(self.host(i, host, cx));
        }
        column()
            .flex_1()
            .items_center()
            .child(
                row()
                    .w_full()
                    .max_w(px(612.))
                    .px(px(16.))
                    .min_h(px(56.))
                    .flex_shrink_0()
                    .justify_between()
                    .child(connect::page_title("Devices"))
                    .child(
                        touch_button("add-host", Variant::Default, cx)
                            .aria_label("Add host")
                            .child(glyph(Glyph::Plus, 18.))
                            .child("Add host")
                            .on_click(cx.listener(|this, _, w, cx| this.add_host(w, cx))),
                    ),
            )
            .child(
                column()
                    .id("devices")
                    .flex_1()
                    .w_full()
                    .items_center()
                    .overflow_y_scroll()
                    .px(px(16.))
                    .py(px(8.))
                    .child(hosts),
            )
    }

    fn host(&self, i: usize, host: &VisitorView, cx: &mut Context<Self>) -> Div {
        let c = theme::colors(cx);
        let (status, tint) = if host.connected {
            ("Online", c.success)
        } else if host.reconnecting {
            ("Connecting…", c.warning)
        } else {
            ("Offline", c.text_secondary)
        };
        let expanded = self.expanded.as_ref() == Some(&host.server);
        let server = host.server.clone();
        let summary = row()
            .id(("host", i))
            .role(Role::Button)
            .aria_label(format!("{} · {status} · Details", host.name))
            .aria_expanded(expanded)
            .py(px(10.))
            .gap(px(10.))
            .active(move |s| s.bg(rgb(c.hover)))
            .child(glyph(Glyph::Monitor, 20.).text_color(rgb(c.text_secondary)))
            .child(
                column()
                    .flex_1()
                    .gap(px(4.))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(16.))
                            .child(host.name.clone()),
                    )
                    .child(
                        row()
                            .gap(px(6.))
                            .text_size(px(13.))
                            .text_color(rgb(c.text_secondary))
                            .child(div().size(px(7.)).rounded_full().bg(rgb(tint)))
                            .child(div().text_color(rgb(tint)).child(status))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(host.address.ip().to_string()),
                            ),
                    ),
            )
            .child(
                glyph(
                    if expanded {
                        Glyph::ChevronDown
                    } else {
                        Glyph::Ellipsis
                    },
                    20.,
                )
                .text_color(rgb(c.text_secondary)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.expanded = (!expanded).then(|| server.clone());
                cx.notify();
            }));
        let mut card = column()
            .when(i != 0, |d| {
                d.border_t_1().border_color(rgb(c.border).opacity(0.65))
            })
            .flex_shrink_0()
            .child(summary);
        let active = host.connected || host.reconnecting;
        if expanded {
            let fingerprint = host.server.fingerprint();
            let grouped = fingerprint
                .as_bytes()
                .chunks(8)
                .map(|part| String::from_utf8_lossy(part))
                .collect::<Vec<_>>()
                .join(" ");
            card = card.child(
                column()
                    .pl(px(30.))
                    .gap(px(6.))
                    .pb(px(8.))
                    .text_size(px(13.))
                    .child(format!(
                        "{} · {}",
                        host.address,
                        if host.trusted {
                            "Remembered"
                        } else {
                            "Temporary"
                        }
                    ))
                    .child(
                        div()
                            .text_color(rgb(c.text_secondary))
                            .child("Host fingerprint"),
                    )
                    .child(
                        div()
                            .font(typography::mono_font(cx))
                            .text_color(rgb(c.text_secondary))
                            .child(grouped),
                    ),
            );
        }
        if expanded || !host.connected {
            let mut controls = row()
                .flex_wrap()
                .gap(px(8.))
                .pl(px(30.))
                .pb(px(8.))
                .text_size(px(14.));
            if active || host.trusted {
                let server = host.server.clone();
                controls = controls.child(
                    button(
                        ("link", i),
                        if active { "Disconnect" } else { "Reconnect" },
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let request = if active {
                            Device::Disconnect(server.clone())
                        } else {
                            Device::Retry(server.clone())
                        };
                        this.send(Command::Device(request), cx);
                    })),
                );
            }
            if expanded && !active {
                let server = host.server.clone();
                controls = controls.child(
                    touch_button(("forget", i), Variant::Danger, cx)
                        .aria_label("Forget host")
                        .child("Forget")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.expanded = None;
                            this.send(Command::Device(Device::Forget(server.clone())), cx);
                        })),
                );
            }
            card = card.child(controls);
        }
        let mut empty = true;
        for (j, project) in self
            .devices
            .projects
            .iter()
            .enumerate()
            .filter(|(_, p)| p.key.server == host.server)
        {
            empty = false;
            card = card.child(self.project(j, project, host, expanded, cx));
        }
        for (j, workspace) in host.available.iter().enumerate() {
            let key = WorkspaceKey {
                server: host.server.clone(),
                workspace: workspace.id.0.clone(),
            };
            if !self.devices.projects.iter().any(|p| p.key == key) {
                empty = false;
                card = card.child(
                    project_row(cx)
                        .child(project_label(&workspace.name, false, cx))
                        .child(
                            touch_button(
                                SharedString::from(format!("mount-{i}-{j}")),
                                Variant::Ghost,
                                cx,
                            )
                            .aria_label("Mount project")
                            .child(glyph(Glyph::Plus, 16.))
                            .child("Mount")
                            .text_color(rgb(c.accent))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.send(Command::Device(Device::Attach(key.clone())), cx);
                                },
                            )),
                        ),
                );
            }
        }
        card.when(empty && host.connected, |d| {
            d.child(
                project_row(cx)
                    .text_size(px(14.))
                    .text_color(rgb(c.text_secondary))
                    .child("No projects shared by this host."),
            )
        })
    }

    fn project(
        &self,
        i: usize,
        project: &ProjectView,
        host: &VisitorView,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = theme::colors(cx);
        let key = project.key.clone();
        let online = host.connected && project.path.is_some();
        let selected = self.reader.project.as_ref().is_some_and(|p| p.key == key);
        let label = project_label(&project.label, online, cx);
        let mut row = project_row(cx).when(selected, |r| r.bg(mix(c.panel, c.accent, 0.09)));
        if online {
            let entry = project.clone();
            row = row.child(
                label
                    .id(("browse", i))
                    .role(Role::Button)
                    .aria_label(project.label.clone())
                    .active(move |s| s.text_color(rgb(c.accent)))
                    .when(!expanded, |l| {
                        l.child(glyph(Glyph::ChevronRight, 17.).text_color(rgb(c.text_secondary)))
                    })
                    .on_click(cx.listener(move |this, _, w, cx| this.browse(entry.clone(), w, cx))),
            );
        } else {
            row = row.child(label);
        }
        if expanded {
            row = row.child(
                touch_button(("remove", i), Variant::Danger, cx)
                    .aria_label("Remove project")
                    .child("Remove")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send(Command::Device(Device::Remove(key.clone())), cx)
                    })),
            );
        } else if !online && host.connected {
            if host.available.iter().any(|w| w.id.0 == key.workspace) {
                row = row.child(
                    button(("remount", i), "Remount", cx)
                        .text_size(px(14.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.send(Command::Device(Device::Attach(key.clone())), cx)
                        })),
                );
            } else {
                row = row.child(
                    div()
                        .text_size(px(13.))
                        .text_color(rgb(c.text_secondary))
                        .child("Unavailable"),
                );
            }
        }
        row
    }
}

fn project_row(cx: &App) -> Div {
    let c = theme::colors(cx);
    row()
        .min_h(px(48.))
        .ml(px(10.))
        .border_l_1()
        .border_color(rgb(c.border))
        .pl(px(19.))
        .py(px(2.))
        .gap(px(8.))
}

fn project_label(label: &str, online: bool, cx: &App) -> Div {
    let c = theme::colors(cx);
    row()
        .flex_1()
        .min_w_0()
        .min_h(px(46.))
        .gap(px(10.))
        .child(
            glyph(
                if online {
                    Glyph::FolderOpen
                } else {
                    Glyph::Folder
                },
                19.,
            )
            .text_color(rgb(if online { c.accent } else { c.text_secondary })),
        )
        .child(div().flex_1().min_w_0().truncate().child(label.to_owned()))
}
