use super::{pairing::inline_fingerprint, *};
use e_runtime::remote::Peer;

fn device_label(peer: &Peer, remembered: bool, cx: &App) -> Div {
    let status = if remembered {
        tr("已记住", "Remembered")
    } else {
        tr("临时", "Temporary")
    };
    inline_details(&peer.name, status, cx)
}

fn link_status(connected: bool, reconnecting: bool) -> &'static str {
    if reconnecting {
        tr("正在重连…", "Reconnecting…")
    } else if connected {
        tr("已连接", "Connected")
    } else {
        tr("离线", "Offline")
    }
}

impl Desktop {
    pub(super) fn connected_panel(
        &self,
        mut body: Stateful<Div>,
        w: &mut Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        let data = &self.devices.data;
        let host = &data.host;
        let colors = crate::theme::colors(cx);
        let visitors = !host.incoming.is_empty() || !host.trusted.is_empty();
        if let Some(me) = &host.identity {
            body = body.child(sharing::identity(me, w, cx));
        }
        if host.pending.is_empty() && data.outgoing.is_empty() && !visitors {
            return body.child(
                column()
                    .flex_1()
                    .min_h(px(144.))
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_color(rgb(colors.text_secondary))
                            .child(glyph(Glyph::MonitorSmartphone, 30.)),
                    )
                    .child(tr("暂无设备", "No devices yet"))
                    .child(
                        form::description(
                            tr(
                                "连接过的主机和本机访客会显示在这里。",
                                "Hosts and visitors will appear here.",
                            ),
                            cx,
                        )
                        .text_center(),
                    )
                    .child(action(
                        "manage-connect",
                        tr("连接设备", "Connect a device"),
                        Variant::Primary,
                        w,
                        cx,
                        |s, w, cx| s.device_page(Page::Connect, w, cx),
                    )),
            );
        }
        for consent in &host.pending {
            let id = consent.request;
            let warning = tr(
                "只允许你认识且刚刚提供过密码的访客。允许后，访客可以阅读共享历史，并通过 Agent 在本机执行命令。共享项目不是沙箱。",
                "Only allow the visitor you shared the secret with. They can read shared history and run commands through agents on this computer. Projects are not sandboxes.",
            );
            body = body
                .child(form::section(tr("连接请求", "Connection request"), cx))
                .child(form::setting_row(device_label(
                    &consent.peer,
                    consent.remember,
                    cx,
                )))
                .child(form::description(warning, cx))
                .child(
                    controls()
                        .child(command(
                            format!("deny-{id}"),
                            tr("拒绝", "Deny"),
                            Variant::Default,
                            w,
                            cx,
                            move || {
                                Device::Host(Host::Decide {
                                    request: id,
                                    allow: false,
                                })
                            },
                        ))
                        .child(command(
                            format!("allow-{id}"),
                            tr("允许访问", "Allow access"),
                            Variant::Danger,
                            w,
                            cx,
                            move || {
                                Device::Host(Host::Decide {
                                    request: id,
                                    allow: true,
                                })
                            },
                        )),
                );
        }
        if !data.outgoing.is_empty() {
            body = body.child(form::section(tr("远程主机", "Remote hosts"), cx));
        }
        for visitor in &data.outgoing {
            let server = visitor.server.clone();
            let forget = server.clone();
            let connected = visitor.connected;
            let status = link_status(connected, visitor.reconnecting);
            let kind = if visitor.trusted {
                tr("已记住", "Remembered")
            } else {
                tr("临时", "Temporary")
            };
            let mut buttons = controls();
            if connected || visitor.reconnecting {
                buttons = buttons.child(command(
                    format!("disconnect-{}", server.fingerprint()),
                    tr("断开", "Disconnect"),
                    Variant::Default,
                    w,
                    cx,
                    move || Device::Disconnect(server.clone()),
                ));
            } else if visitor.trusted {
                buttons = buttons.child(command(
                    format!("reconnect-{}", server.fingerprint()),
                    tr("重新连接", "Reconnect"),
                    Variant::Default,
                    w,
                    cx,
                    move || Device::Retry(server.clone()),
                ));
            }
            buttons = buttons.child(command(
                format!("forget-{}", forget.fingerprint()),
                tr("忘记设备", "Forget"),
                Variant::Danger,
                w,
                cx,
                move || Device::Forget(forget.clone()),
            ));
            let target = visitor.server.clone();
            let collapsed = self
                .devices
                .panel
                .as_ref()
                .is_some_and(|p| p.collapsed.contains(&target));
            body = body.child(
                device_card(
                    format!("device-details-{}", target.fingerprint()),
                    &visitor.name,
                    format!("{} · {kind}", visitor.address),
                    w,
                    cx,
                )
                .child(form::description(status, cx).flex_none())
                .child(glyph(
                    if collapsed {
                        Glyph::ChevronRight
                    } else {
                        Glyph::ChevronDown
                    },
                    14.,
                ))
                .on_click(click(cx, move |s, _, _| {
                    if let Some(p) = &mut s.devices.panel
                        && !p.collapsed.remove(&target)
                    {
                        p.collapsed.insert(target.clone());
                    }
                })),
            );
            if collapsed {
                continue;
            }
            body = body.child(
                controls()
                    .justify_between()
                    .child(inline_fingerprint(visitor.server.fingerprint(), cx))
                    .child(buttons),
            );
            if !connected || visitor.reconnecting {
                continue;
            }
            if visitor.available.is_empty() {
                body = body.child(form::description(
                    tr("没有获准访问的项目。", "No authorized projects."),
                    cx,
                ));
            }
            for workspace in &visitor.available {
                let key = WorkspaceKey {
                    server: visitor.server.clone(),
                    workspace: workspace.id.0.clone(),
                };
                let attached = data.projects.iter().any(|p| p.key == key);
                let label = if attached {
                    tr("已添加 · 移除", "Attached · Remove")
                } else {
                    tr("添加", "Add")
                };
                let id = format!("mount-{}-{}", key.server.fingerprint(), key.workspace);
                body = body.child(
                    controls()
                        .child(inline_details(&workspace.name, workspace.path.clone(), cx).flex_1())
                        .child(command(id, label, Variant::Default, w, cx, move || {
                            if attached {
                                Device::Remove(key.clone())
                            } else {
                                Device::Attach(key.clone())
                            }
                        })),
                );
            }
        }
        if visitors {
            body = body.child(form::section(tr("本机访客", "Visitors to this device"), cx));
        }
        for peer in host
            .incoming
            .iter()
            .chain(host.trusted.iter().filter(|peer| {
                !host
                    .incoming
                    .iter()
                    .any(|p| p.fingerprint == peer.fingerprint)
            }))
        {
            let remembered = host
                .trusted
                .iter()
                .any(|p| p.fingerprint == peer.fingerprint);
            let connected = host
                .incoming
                .iter()
                .any(|p| p.fingerprint == peer.fingerprint);
            let mut buttons =
                controls().child(form::description(link_status(connected, false), cx));
            if connected {
                let pin = peer.fingerprint.clone();
                buttons = buttons.child(command(
                    format!("end-{pin}"),
                    tr("断开", "Disconnect"),
                    Variant::Default,
                    w,
                    cx,
                    move || {
                        Device::Host(Host::Disconnect {
                            fingerprint: pin.clone(),
                        })
                    },
                ));
            }
            let pin = peer.fingerprint.clone();
            body = body
                .child(
                    form::setting_row(device_label(peer, remembered, cx))
                        .child(inline_fingerprint(&peer.fingerprint, cx)),
                )
                .child(buttons.child(command(
                    format!("revoke-{pin}"),
                    tr("撤销访问", "Revoke access"),
                    Variant::Danger,
                    w,
                    cx,
                    move || {
                        Device::Host(Host::Revoke {
                            fingerprint: pin.clone(),
                        })
                    },
                )));
        }
        body
    }

    #[cfg(any(debug_assertions, feature = "device-entry"))]
    pub(in crate::ui) fn device_globe(&self, w: &mut Window, cx: &Cx) -> Div {
        let count = self.devices.count();
        let pending = !self.devices.data.host.pending.is_empty();
        let label = tr("连接与管理设备", "Connect and manage devices");
        row()
            .flex_none()
            .child(
                sidebar_tool(w, cx, "device-globe", Glyph::Globe, label)
                    .tab_index(0)
                    .when(pending, |b| {
                        b.text_color(rgb(crate::theme::colors(cx).accent))
                    })
                    .on_click(click(cx, Self::open_devices)),
            )
            .when(count != 0, |r| {
                r.child(
                    div()
                        .id("device-count")
                        .pr(px(3.))
                        .child(count.to_string())
                        .tooltip(tooltip(label))
                        .on_click(click(cx, Self::open_devices)),
                )
            })
    }

    pub(in crate::ui) fn device_alert(&self, w: &mut Window, cx: &Cx) -> Stateful<Div> {
        action(
            "device-alert",
            tr("查看连接请求", "Review connection request"),
            Variant::Primary,
            w,
            cx,
            Self::open_devices,
        )
        .absolute()
        .right(px(20.))
        .top(px(44.))
    }

    pub(crate) fn online(&self, p: &ProjectView) -> bool {
        p.path.is_some()
            && !p.reconnecting
            && self.devices.data.outgoing.iter().any(|v| {
                v.server == p.key.server
                    && v.connected
                    && !v.reconnecting
                    && v.available.iter().any(|a| a.id.0 == p.key.workspace)
            })
    }

    pub(in crate::ui) fn remote_keys(&self, p: &ProjectView, query: &str) -> Vec<Key> {
        let Some(page) = self.remote.get(&p.key) else {
            return vec![];
        };
        if !self.online(p) || (!page.expanded && query.is_empty()) {
            return vec![];
        }
        page.keys
            .iter()
            .copied()
            .filter(|&k| self.matches(k, query))
            .collect()
    }

    pub(in crate::ui) fn remote_project_tip(&self, p: &ProjectView) -> String {
        let online = self.online(p);
        let detail = p
            .path
            .as_deref()
            .filter(|_| online)
            .unwrap_or_else(|| link_status(online, p.reconnecting));
        format!("{} · {detail}", p.host)
    }

    pub(in crate::ui) fn remote_project_actions(
        &self,
        mut actions: Div,
        p: &ProjectView,
        w: &mut Window,
        cx: &Cx,
    ) -> Div {
        let key = p.key.clone();
        let id = format!("{}-{}", key.server.fingerprint(), key.workspace);
        if !self.online(p) {
            let server = key.server.clone();
            actions = actions.child(
                sidebar_tool(
                    w,
                    cx,
                    format!("retry-{id}"),
                    Glyph::RefreshCw,
                    tr("重试", "Retry"),
                )
                .on_click(click(cx, move |s, _, _| {
                    s.device_command(Device::Retry(server.clone()))
                })),
            );
        } else if let Some(path) = p.path.clone() {
            actions = actions.child(
                sidebar_tool(
                    w,
                    cx,
                    format!("copy-{id}"),
                    Glyph::Copy,
                    tr("复制工作区绝对路径", "Copy absolute workspace path"),
                )
                .on_click(click(cx, move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                })),
            );
        }
        actions.child(
            sidebar_tool(
                w,
                cx,
                format!("remove-{id}"),
                Glyph::Close,
                tr("移除远程项目", "Remove remote project"),
            )
            .on_click(click(cx, move |s, _, _| {
                s.device_command(Device::Remove(key.clone()))
            })),
        )
    }

    pub(in crate::ui) fn remote_project_context(
        &mut self,
        ws: &e_client::directory::WorkspaceKey,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(project) = self.devices.data.projects.iter().find(|p| &p.key == ws) else {
            return;
        };
        let mut rows = Vec::new();
        if self.online(project)
            && let Some(path) = project.path.clone()
        {
            let key = ws.clone();
            rows.push(
                Entry::new(tr("新建会话", "New conversation"), move |s, w, cx| {
                    s.start_remote_project(&key, w, cx)
                })
                .icon(Glyph::Plus),
            );
            rows.push(Entry::copy(
                tr("复制工作区绝对路径", "Copy absolute workspace path"),
                path,
            ));
        } else {
            let host = ws.server.clone();
            rows.push(
                Entry::new(tr("重试", "Retry"), move |s, _, _| {
                    s.device_command(Device::Retry(host.clone()))
                })
                .icon(Glyph::RefreshCw),
            );
        }
        let key = ws.clone();
        rows.push(
            Entry::new(
                tr("移除远程项目", "Remove remote project"),
                move |s, _, _| s.device_command(Device::Remove(key.clone())),
            )
            .icon(Glyph::Close),
        );
        self.open_context(rows, w, cx);
    }

    pub(in crate::ui) fn remote_footer(&self, p: &ProjectView, w: &mut Window, cx: &Cx) -> Div {
        let mut footer = row()
            .px(px(10.))
            .h(px(effects::row_height(w)))
            .text_color(rgb(crate::theme::colors(cx).text_secondary));
        let Some(page) = self.remote.get(&p.key) else {
            return footer;
        };
        if page.loading.is_some() {
            return footer.child(tr("加载中…", "Loading…"));
        }
        if let Some(error) = &page.error {
            footer = footer.child(
                div()
                    .id(format!(
                        "remote-error-{}-{}",
                        p.key.server.fingerprint(),
                        p.key.workspace
                    ))
                    .flex_1()
                    .truncate()
                    .child(error.clone())
                    .tooltip(tooltip(error.clone())),
            );
        }
        if page.next.is_none() && page.error.is_none() {
            if page.route().is_none() {
                return footer.child(tr("主机没有可用的 Agent", "No agents available on host"));
            }
            return footer.child(tr(
                "暂无会话，点击 + 新建",
                "No conversations. Click + to start.",
            ));
        }
        let key = p.key.clone();
        let append = page.next.is_some();
        footer.child(
            ghost_button(
                w,
                cx,
                format!("more-{}-{}", key.server.fingerprint(), key.workspace),
            )
            .child(if page.error.is_some() {
                tr("重试", "Retry")
            } else {
                tr("加载更多", "Load more")
            })
            .on_click(click(cx, move |s, _, _| s.load_remote(key.clone(), append))),
        )
    }
}
