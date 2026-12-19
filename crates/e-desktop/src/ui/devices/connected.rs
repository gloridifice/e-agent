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
                "通过其他渠道核对访客指纹。允许后，访客可以阅读共享历史，并通过 Agent 在本机执行命令。共享项目不是沙箱。",
                "Compare the visitor’s fingerprint through a separate channel. Allowing access lets them read shared history and run commands through agents on this computer. Projects are not sandboxes.",
            );
            body = body
                .child(form::section(tr("连接请求", "Connection request"), cx))
                .child(
                    form::setting_row(device_label(&consent.peer, consent.remember, cx))
                        .child(inline_fingerprint(&consent.peer.fingerprint, cx)),
                )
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
                            tr("指纹一致，允许访问", "Fingerprints match · Allow"),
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
            if let Some(me) = &host.identity {
                body = body.child(sharing::identity(me, w, cx));
            }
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

    pub(in crate::ui) fn remote_rows(&self, query: &str, w: &mut Window, cx: &Cx) -> Vec<Div> {
        let c = crate::theme::colors(cx);
        self.devices
            .data
            .projects
            .iter()
            .filter_map(|p| {
                let keys = self.remote_keys(p, query);
                if !query.is_empty() && keys.is_empty() {
                    return None;
                }
                let online = self.online(p);
                let link = link_status(online, p.reconnecting);
                let tip = format!(
                    "{} · {}",
                    p.host,
                    p.path.as_deref().filter(|_| online).unwrap_or(link)
                );
                let key = p.key.clone();
                let id = format!("remote-{}-{}", key.server.fingerprint(), key.workspace);
                let mut label = row()
                    .id(id.clone())
                    .h_full()
                    .min_w_0()
                    .flex_1()
                    .gap(px(5.))
                    .pl(px(5.))
                    .rounded(px(crate::theme::radius(cx).md.into()))
                    .tooltip(tooltip(tip))
                    .when(online, |r| {
                        r.child(glyph(
                            if self.remote.get(&key).is_some_and(|p| p.expanded)
                                || !query.is_empty()
                            {
                                Glyph::ChevronDown
                            } else {
                                Glyph::ChevronRight
                            },
                            CHEVRON,
                        ))
                    })
                    .child(glyph(Glyph::Folder, 14.))
                    .child(glyph(Glyph::Globe, 10.))
                    .child(div().flex_1().min_w_0().truncate().child(p.label.clone()));
                if online {
                    let target = key.clone();
                    label = label
                        .cursor_pointer()
                        .tab_index(0)
                        .focus_visible(move |b| b.bg(rgb(c.hover)))
                        .hover(move |b| b.bg(rgb(c.hover)))
                        .on_click(click(cx, move |s, _, cx| {
                            s.open_remote_project(target.clone(), cx);
                        }));
                }
                let mut line = row()
                    .h(px(PROJECT_HEADER))
                    .flex_none()
                    .mt(px(6.))
                    .gap(px(2.))
                    .text_color(rgb(if online { c.text } else { c.text_muted }))
                    .child(label);
                if !online {
                    let server = key.server.clone();
                    line = line.child(
                        sidebar_tool(
                            w,
                            cx,
                            format!("retry-{id}"),
                            Glyph::RefreshCw,
                            format!("{link} · {}", tr("重试", "Retry")),
                        )
                        .on_click(click(cx, move |s, _, _| {
                            s.device_command(Device::Retry(server.clone()))
                        })),
                    );
                }
                let page = self.remote.get(&key).filter(|page| online && page.expanded);
                if page.and_then(|page| page.route()).is_some() {
                    let workspace = key.clone();
                    line = line.child(
                        sidebar_tool(
                            w,
                            cx,
                            format!("new-{id}"),
                            Glyph::Plus,
                            tr("新建远程会话", "New remote conversation"),
                        )
                        .on_click(click(cx, move |s, w, cx| {
                            s.new_remote(&workspace, None, w, cx);
                        })),
                    );
                }
                let remove = key.clone();
                let line = line.child(
                    sidebar_tool(
                        w,
                        cx,
                        format!("remove-{id}"),
                        Glyph::Close,
                        tr("移除远程项目", "Remove remote project"),
                    )
                    .on_click(click(cx, move |s, _, _| {
                        s.device_command(Device::Remove(remove.clone()))
                    })),
                );
                let mut group = column().flex_none().child(line);
                for &k in &keys {
                    let chat = &self.chats[&k];
                    let selected =
                        self.current == k || self.navigation.as_ref().is_some_and(|n| n.key == k);
                    let session = row()
                        .id(("remote-session", k))
                        .h(px(effects::row_height(w)))
                        .pl(px(21.))
                        .pr(px(6.))
                        .gap(px(7.))
                        .rounded(px(crate::theme::radius(cx).md.into()))
                        .cursor_pointer()
                        .when(selected, |r| r.bg(rgb(c.active)))
                        .when(!selected, |r| {
                            r.hover(move |r| r.bg(rgb(c.hover).opacity(0.6)))
                        })
                        .child(status(
                            ("remote-status", k),
                            chat.session.status,
                            drafted(chat, cx),
                            w,
                            cx,
                        ))
                        .child(div().flex_1().min_w_0().truncate().child(self.title(k)))
                        .on_click(click(cx, move |s, w, cx| s.activate(k, None, w, cx)));
                    group = group.child(session);
                }
                if let Some(page) = page.filter(|_| query.is_empty()) {
                    let hint = if page.loading.is_some() {
                        Some(tr("加载中…", "Loading…"))
                    } else if let Some(err) = page.error.as_deref() {
                        Some(err)
                    } else if keys.is_empty() {
                        Some(tr(
                            "暂无会话，点击 + 新建",
                            "No conversations. Click + to start.",
                        ))
                    } else {
                        None
                    };
                    if let Some(hint) = hint {
                        group = group.child(
                            div()
                                .pl(px(21.))
                                .text_color(rgb(c.text_secondary))
                                .child(hint.to_owned()),
                        );
                    }
                    if page.loading.is_none() && (page.next.is_some() || page.error.is_some()) {
                        let append = page.next.is_some();
                        group = group.child(
                            ghost_button(w, cx, format!("more-{id}"))
                                .child(if page.error.is_some() {
                                    tr("重试", "Retry")
                                } else {
                                    tr("加载更多", "Load more")
                                })
                                .on_click(click(cx, move |s, _, _| {
                                    s.load_remote(key.clone(), append)
                                })),
                        );
                    }
                }
                Some(group)
            })
            .collect()
    }
}
