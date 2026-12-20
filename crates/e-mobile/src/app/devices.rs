use super::*;
use e_client::devices::{ProjectView, VisitorView};
use e_native_ui::{
    Glyph,
    components::{glyph, surface::Surface},
};

fn icon(id: impl Into<ElementId>, label: &'static str, g: Glyph, cx: &App) -> Stateful<Div> {
    touch_button(id, Variant::Ghost, cx)
        .aria_label(label)
        .px_0()
        .size(px(44.))
        .child(glyph(g, 18.))
}

impl Mobile {
    pub(super) fn devices(&self, sidebar: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.connect.adding || self.devices.outgoing.is_empty() {
            return self.pairing(sidebar, w, cx);
        }
        let mut hosts = column()
            .w_full()
            .max_w(px(560.))
            .gap(px(10.))
            .flex_none()
            .when(!sidebar, |v| v.mt_auto())
            .child(
                row()
                    .justify_between()
                    .min_h(px(52.))
                    .child(if sidebar {
                        row()
                            .child(
                                icon("devices-back", "Back to projects", Glyph::ArrowLeft, cx)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sidebar.manage = false;
                                        cx.notify();
                                    })),
                            )
                            .child(div().font_weight(FontWeight::MEDIUM).child("Devices"))
                    } else {
                        connect::page_title("Devices")
                    })
                    .child(
                        touch_button("add-host", Variant::Ghost, cx)
                            .aria_label("Add host")
                            .child(glyph(Glyph::Plus, 18.))
                            .when(!sidebar, |v| v.child("Add host"))
                            .on_click(cx.listener(|this, _, w, cx| this.add_host(w, cx))),
                    ),
            );
        for (i, host) in self.devices.outgoing.iter().enumerate() {
            hosts = hosts.child(self.host(i, host, sidebar, cx));
        }
        column().flex_1().child(
            column()
                .id("devices")
                .flex_1()
                .w_full()
                .items_center()
                .overflow_y_scroll()
                .px(px(if sidebar { 10. } else { 16. }))
                .pt(px(8.))
                .pb(px(20.))
                .child(hosts),
        )
    }

    fn host(&self, i: usize, host: &VisitorView, sidebar: bool, cx: &mut Context<Self>) -> Div {
        let c = theme::colors(cx);
        let (status, tint) = if host.reconnecting {
            ("Connecting", c.warning)
        } else if host.connected {
            ("Online", c.success)
        } else {
            ("Offline", c.text_secondary)
        };
        let expanded = self.expanded.as_ref() == Some(&host.server);
        let open = !self.collapsed.contains(&host.server);
        let server = host.server.clone();
        let toggle = row()
            .id(("host-tree", i))
            .role(Role::Button)
            .aria_expanded(open)
            .aria_label(format!("{} · {status} · Projects", host.name))
            .flex_1()
            .min_w_0()
            .min_h(px(48.))
            .gap(px(6.))
            .pl(px(9.))
            .active(move |v| v.bg(rgb(c.hover)))
            .child(
                glyph(
                    if open {
                        Glyph::ChevronDown
                    } else {
                        Glyph::ChevronRight
                    },
                    14.,
                )
                .text_color(rgb(c.text_secondary)),
            )
            .child(glyph(Glyph::Monitor, 17.).text_color(rgb(c.text_secondary)))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(px(15.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(host.name.clone()),
            )
            .child(div().flex_none().size(px(6.)).rounded_full().bg(rgb(tint)))
            .when(!sidebar || expanded, |v| {
                v.child(
                    div()
                        .flex_none()
                        .text_color(rgb(tint))
                        .text_size(px(13.))
                        .child(status),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed.remove(&server) {
                    this.collapsed.insert(server.clone());
                }
                cx.notify();
            }));
        let server = host.server.clone();
        let menu = icon(("details", i), "Host details", Glyph::Ellipsis, cx)
            .aria_expanded(expanded)
            .when(expanded, |v| v.text_color(rgb(c.accent)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.expanded = (!expanded).then(|| server.clone());
                this.collapsed.remove(&server);
                cx.notify();
            }));
        let mut header = row().relative().child(toggle);
        if open
            && !expanded
            && (!host.available.is_empty()
                || self
                    .devices
                    .projects
                    .iter()
                    .any(|p| p.key.server == host.server))
        {
            header = header.child(
                div()
                    .absolute()
                    .left(px(16.))
                    .bottom_0()
                    .w(px(1.))
                    .h(px(14.))
                    .bg(rgb(c.activity_detail)),
            );
        }
        if host.trusted && !host.connected && !host.reconnecting {
            let server = host.server.clone();
            header = header.child(
                icon(("retry", i), "Reconnect", Glyph::RefreshCw, cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.send(Command::Device(Device::Retry(server.clone())), cx)
                    },
                )),
            );
        }
        let mut card = column()
            .flex_none()
            .rounded(px(theme::radius(cx).lg.into()))
            .bg(rgb(if sidebar { c.surface } else { c.panel }))
            .inset_stroke(cx)
            .overflow_hidden()
            .child(header.child(menu));
        if expanded {
            let fingerprint = host.server.fingerprint();
            let grouped = fingerprint
                .as_bytes()
                .chunks(8)
                .map(String::from_utf8_lossy)
                .collect::<Vec<_>>()
                .join(" ");
            let server = host.server.clone();
            let active = host.connected || host.reconnecting;
            let control = if active {
                icon(("disconnect", i), "Disconnect", Glyph::Unplug, cx)
            } else {
                icon(("forget", i), "Forget host", Glyph::Trash, cx).text_color(rgb(c.error))
            };
            card = card.child(
                column()
                    .gap(px(4.))
                    .pl(px(12.))
                    .pb(px(12.))
                    .text_size(px(13.))
                    .child(
                        row()
                            .child(
                                row()
                                    .flex_1()
                                    .min_w_0()
                                    .flex_wrap()
                                    .gap(px(8.))
                                    .child(host.address.to_string())
                                    .child(form::description(
                                        if host.trusted {
                                            "Remembered"
                                        } else {
                                            "Temporary"
                                        },
                                        cx,
                                    )),
                            )
                            .child(control.on_click(cx.listener(move |this, _, _, cx| {
                                this.expanded = None;
                                let request = if active {
                                    Device::Disconnect(server.clone())
                                } else {
                                    Device::Forget(server.clone())
                                };
                                this.send(Command::Device(request), cx);
                            }))),
                    )
                    .child(form::description("Host fingerprint", cx))
                    .child(
                        div()
                            .pr(px(12.))
                            .font(typography::mono_font(cx))
                            .text_color(rgb(c.text_secondary))
                            .child(grouped),
                    ),
            );
        }
        if !open {
            return card;
        }
        let mut projects = Vec::new();
        for (j, p) in self
            .devices
            .projects
            .iter()
            .enumerate()
            .filter(|(_, p)| p.key.server == host.server)
        {
            projects.push(self.mounted(j, p, host, expanded, cx));
        }
        if host.connected && !host.reconnecting {
            for (j, workspace) in host.available.iter().enumerate() {
                let key = WorkspaceKey {
                    server: host.server.clone(),
                    workspace: workspace.id.0.clone(),
                };
                if self.devices.projects.iter().any(|p| p.key == key) {
                    continue;
                }
                projects.push(
                    row()
                        .flex_1()
                        .min_w_0()
                        .child(project_label(&workspace.name, false, cx))
                        .child(
                            icon(
                                SharedString::from(format!("mount-{i}-{j}")),
                                "Mount project",
                                Glyph::Plus,
                                cx,
                            )
                            .text_color(rgb(c.accent))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.send(Command::Device(Device::Attach(key.clone())), cx)
                                },
                            )),
                        ),
                );
            }
            if projects.is_empty() {
                card = card.child(
                    form::description("No shared projects", cx)
                        .pl(px(32.))
                        .pb(px(14.)),
                );
            }
        }
        let count = projects.len();
        for (j, entry) in projects.into_iter().enumerate() {
            let line = rgb(c.activity_detail);
            card = card.child(
                row()
                    .relative()
                    .pl(px(32.))
                    .min_h(px(46.))
                    .child(
                        div()
                            .absolute()
                            .left(px(16.))
                            .top_0()
                            .w(px(11.))
                            .h(relative(0.5))
                            .border_l_1()
                            .border_b_1()
                            .rounded_bl(px(5.))
                            .border_color(line),
                    )
                    .when(j + 1 < count, |r| {
                        r.child(
                            div()
                                .absolute()
                                .left(px(16.))
                                .top_0()
                                .w(px(1.))
                                .h_full()
                                .bg(line),
                        )
                    })
                    .child(entry),
            );
        }
        card
    }

    fn mounted(
        &self,
        i: usize,
        project: &ProjectView,
        host: &VisitorView,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = theme::colors(cx);
        let key = project.key.clone();
        let online = host.connected && !host.reconnecting && project.path.is_some();
        let label = project_label(&project.label, online, cx);
        let mut line = row().min_w_0().flex_1();
        if online {
            let entry = project.clone();
            line = line.child(
                label
                    .id(("browse", i))
                    .role(Role::Button)
                    .aria_label(project.label.clone())
                    .active(move |s| s.text_color(rgb(c.accent)))
                    .when(!expanded, |v| {
                        v.child(glyph(Glyph::ChevronRight, 16.).text_color(rgb(c.text_secondary)))
                            .pr(px(14.))
                    })
                    .on_click(cx.listener(move |this, _, w, cx| this.browse(entry.clone(), w, cx))),
            );
        } else {
            line = line.child(label);
        }
        if expanded {
            line = line.child(
                icon(("remove", i), "Remove project", Glyph::Minus, cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.send(Command::Device(Device::Remove(key.clone())), cx)
                    },
                )),
            );
        } else if !online && host.connected && !host.reconnecting {
            if host.available.iter().any(|w| w.id.0 == key.workspace) {
                line = line.child(
                    icon(("remount", i), "Remount project", Glyph::Plus, cx).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.send(Command::Device(Device::Attach(key.clone())), cx)
                        },
                    )),
                );
            } else {
                line = line.child(form::description("Unavailable", cx).pr(px(12.)));
            }
        }
        line
    }
}

fn project_label(label: &str, online: bool, cx: &App) -> Div {
    let c = theme::colors(cx);
    row()
        .flex_1()
        .min_w_0()
        .min_h(px(44.))
        .gap(px(8.))
        .text_size(px(15.))
        .child(
            glyph(
                if online {
                    Glyph::FolderOpen
                } else {
                    Glyph::Folder
                },
                17.,
            )
            .text_color(rgb(if online { c.accent } else { c.text_secondary })),
        )
        .child(div().flex_1().min_w_0().truncate().child(label.to_owned()))
}
