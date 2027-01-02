use super::reader::controls::{icon, menu_action};
use super::*;
use e_client::devices::{ProjectView, VisitorView};
use e_native_ui::{
    Glyph,
    components::{glyph, settings, surface::Surface},
};

impl Mobile {
    pub(super) fn devices(&self, sidebar: bool, w: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.connect.adding || self.devices.outgoing.is_empty() {
            return self.pairing(sidebar, self.connect.page(), w, cx);
        }
        self.device_list(sidebar, cx)
    }

    pub(super) fn device_list(&self, sidebar: bool, cx: &mut Context<Self>) -> Div {
        let c = theme::colors(cx);
        let actions = row()
            .w_full()
            .max_w(px(560.))
            .flex_none()
            .justify_between()
            .min_h(px(52.))
            .child(if sidebar {
                row()
                    .child(
                        icon("devices-back", "Back to projects", Glyph::ArrowLeft, cx).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.sidebar.manage = false;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(div().font_weight(FontWeight::MEDIUM).child("Devices"))
            } else {
                connect::page_title("Devices")
            })
            .child(
                if sidebar {
                    icon("add-host", "Add host", Glyph::Plus, cx)
                } else {
                    touch_button("add-host", Variant::Ghost, cx)
                        .aria_label("Add host")
                        .child(glyph(Glyph::Plus, 18.))
                        .child("Add host")
                }
                .on_click(cx.listener(|this, _, w, cx| this.add_host(w, cx))),
            );
        let mut hosts = column().w_full().max_w(px(560.)).gap(px(10.)).flex_none();
        let footer = if sidebar {
            hosts = hosts.child(actions);
            None
        } else {
            hosts = hosts.mt_auto();
            Some(actions)
        };
        for (i, host) in self.devices.outgoing.iter().enumerate() {
            hosts = hosts.child(self.host(i, host, sidebar, cx));
        }
        column()
            .flex_1()
            .min_h_0()
            .items_center()
            .px(px(if sidebar { 10. } else { 16. }))
            .child(
                column()
                    .id("devices")
                    .flex_1()
                    .w_full()
                    .items_center()
                    .overflow_y_scroll()
                    .track_scroll(&self.device_scroll)
                    .min_h_0()
                    .pt(px(8.))
                    .pb(px(if sidebar { 20. } else { 10. }))
                    .child(hosts),
            )
            .child(
                ScrollEdge::new(if sidebar { c.panel } else { c.background })
                    .tracked(&self.device_scroll),
            )
            .children(footer)
    }

    pub(super) fn host_menu(&self, w: &Window, cx: &Context<Self>) -> Option<Div> {
        let (id, position) = self.expanded.as_ref()?;
        let host = self.devices.outgoing.iter().find(|h| &h.server == id)?;
        let c = theme::colors(cx);
        let mut body = column()
            .child(
                column()
                    .flex_none()
                    .p(px(10.))
                    .gap(px(4.))
                    .child(heading_text(&host.name))
                    .child(form::description(
                        format!(
                            "{} · {}",
                            host.address,
                            if host.trusted {
                                "Remembered"
                            } else {
                                "Temporary"
                            }
                        ),
                        cx,
                    ))
                    .child(
                        div()
                            .font(typography::mono_font(cx))
                            .text_size(px(12.))
                            .text_color(rgb(c.text_secondary))
                            .child(id.fingerprint().to_owned()),
                    ),
            )
            .child(settings::divider(cx));
        for (i, project) in self
            .devices
            .projects
            .iter()
            .enumerate()
            .filter(|(_, p)| &p.key.server == id)
        {
            let key = project.key.clone();
            body = body.child(
                menu_action(
                    ("remove", i),
                    format!("Remove {}", project.label),
                    Glyph::Minus,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.expanded = None;
                    this.send(Command::Device(Device::Remove(key.clone())), cx);
                    cx.notify();
                })),
            );
        }
        let id = id.clone();
        let active = host.connected || host.reconnecting;
        let control = if active {
            menu_action("disconnect", "Disconnect", Glyph::Unplug, cx)
        } else {
            menu_action("forget", "Forget host", Glyph::Trash, cx).text_color(rgb(c.error))
        };
        body = body.child(control.on_click(cx.listener(move |this, _, _, cx| {
            this.expanded = None;
            this.send(
                Command::Device(if active {
                    Device::Disconnect(id.clone())
                } else {
                    Device::Forget(id.clone())
                }),
                cx,
            );
            cx.notify();
        })));
        Some(self.popover(*position, 308., body, |this| this.expanded = None, w, cx))
    }

    fn host(&self, i: usize, host: &VisitorView, sidebar: bool, cx: &Context<Self>) -> Div {
        let c = theme::colors(cx);
        let (status, tint) = if host.reconnecting {
            ("Connecting", c.warning)
        } else if host.connected {
            ("Online", c.success)
        } else {
            ("Offline", c.text_secondary)
        };
        let open = !self.collapsed.contains(&host.server);
        let server = host.server.clone();
        let toggle = row()
            .id(("host-tree", i))
            .role(Role::Button)
            .aria_expanded(open)
            .aria_label(format!("{} · {status} · Projects", host.name))
            .flex_1()
            .min_w_0()
            .min_h(px(44.))
            .gap(px(6.))
            .pl(px(13.))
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
            .child(heading_text(&host.name))
            .child(div().flex_none().size(px(6.)).rounded_full().bg(rgb(tint)))
            .when(!sidebar, |v| {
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
        let mut header = row().child(toggle);
        if host.trusted && !host.connected {
            let server = host.server.clone();
            header = header.child(
                icon(("retry", i), "Reconnect", Glyph::RefreshCw, cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.send(Command::Device(Device::Retry(server.clone())), cx)
                    },
                )),
            );
        }
        let server = host.server.clone();
        let expanded = self.expanded.as_ref().is_some_and(|(id, _)| id == &server);
        let menu = icon(("details", i), "Host details", Glyph::Ellipsis, cx)
            .aria_expanded(expanded)
            .when(expanded, |v| v.text_color(rgb(c.accent)))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.expanded = Some((server.clone(), event.position()));
                cx.notify();
            }));
        let mut card = column().flex_none().gap(px(8.)).child(
            settings::card(cx)
                .px_0()
                .py(px(2.))
                .inset_stroke(cx)
                .child(header.child(menu)),
        );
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
            projects.push(self.mounted(j, p, host, cx));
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
                projects.push(form::description("No shared projects", cx).py(px(12.)));
            }
        }
        if !projects.is_empty() {
            let count = projects.len();
            let rows = projects.into_iter().enumerate().map(|(j, entry)| {
                settings::group_item(j == 0, j + 1 == count, settings::label_inset(), cx)
                    .child(entry)
            });
            card = card.child(settings::branch(column().children(rows), cx));
        }
        card
    }

    fn mounted(
        &self,
        i: usize,
        project: &ProjectView,
        host: &VisitorView,
        cx: &Context<Self>,
    ) -> Div {
        let key = project.key.clone();
        let online = host.connected && !host.reconnecting && project.path.is_some();
        let label = project_label(&project.label, online, cx);
        let mut line = row().min_w_0();
        if online {
            let entry = project.clone();
            let c = theme::colors(cx);
            return line.child(
                label
                    .id(("browse", i))
                    .role(Role::Button)
                    .aria_label(project.label.clone())
                    .active(move |s| s.text_color(rgb(c.accent)))
                    .child(glyph(Glyph::ChevronRight, 16.).text_color(rgb(c.text_secondary)))
                    .pr(px(14.))
                    .on_click(cx.listener(move |this, _, w, cx| this.browse(entry.clone(), w, cx))),
            );
        }
        line = line.child(label);
        if host.connected && !host.reconnecting {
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

fn heading_text(label: &str) -> Div {
    div()
        .min_w_0()
        .flex_1()
        .truncate()
        .text_size(px(15.))
        .font_weight(FontWeight::MEDIUM)
        .child(label.to_owned())
}

fn project_label(label: &str, online: bool, cx: &App) -> Div {
    let c = theme::colors(cx);
    row()
        .flex_1()
        .min_w_0()
        .min_h(px(44.))
        .pl(settings::INSET)
        .gap(px(6.))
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
