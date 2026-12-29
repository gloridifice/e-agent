use super::*;

pub(super) fn persistence(remembered: bool) -> &'static str {
    if remembered {
        tr("已记住", "Remembered")
    } else {
        tr("临时", "Temporary")
    }
}

pub(super) fn link_status(connected: bool, reconnecting: bool) -> &'static str {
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
        panel: &Panel,
        w: &mut Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        let data = &self.devices.data;
        let host = &data.host;
        let colors = crate::theme::colors(cx);
        let visitors = !host.incoming.is_empty() || !host.trusted.is_empty();
        if panel.fingerprints
            && let Some(me) = &host.identity
        {
            body = body.child(surface::control(sharing::identity(me, w, cx), cx));
        }
        if data.outgoing.is_empty() && !visitors {
            return body.child(
                surface::card(cx)
                    .min_h(px(210.))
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
        if !data.outgoing.is_empty() {
            body = body.child(form::section(tr("远程主机", "Remote hosts"), cx));
        }
        for device in &data.outgoing {
            body = body.child(self.host_card(device, panel, w, cx));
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
            body = body.child(cards::visitor_card(
                peer, remembered, connected, panel, w, cx,
            ));
        }
        body
    }

    #[cfg(any(debug_assertions, feature = "device-entry"))]
    pub(in crate::ui) fn device_globe(&self, w: &mut Window, cx: &Cx) -> Div {
        let count = self.devices.count();
        let label = tr("连接与管理设备", "Connect and manage devices");
        row()
            .flex_none()
            .child(
                sidebar_tool(w, cx, "device-globe", Glyph::Globe, label)
                    .tab_index(0)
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
