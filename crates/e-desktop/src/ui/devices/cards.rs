use super::{
    connected::{link_status, persistence},
    pairing::fingerprint,
    *,
};
use chrono::{DateTime, Local};
use e_client::devices::VisitorView;
use e_native_ui::components::action::tool_with_hover;
use e_runtime::remote::Peer;

const ICON: f32 = 16.;
const GAP: f32 = 10.;
const TITLE_INSET: f32 = surface::ICON_SIZE + GAP + ICON + GAP;

fn detail_tip(label: String) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |w, cx| {
        component::tooltip::Tooltip::new(label.clone())
            .max_w(w.viewport_size().width * 0.85)
            .build(w, cx)
    }
}

pub(super) fn project_label(name: &str, path: &str, cx: &App) -> Div {
    row()
        .min_w_0()
        .gap(px(GAP))
        .child(glyph(Glyph::Folder, ICON))
        .child(
            column()
                .id("project-details")
                .flex_1()
                .gap(px(2.))
                .child(
                    div()
                        .truncate()
                        .text_ellipsis_middle()
                        .child(name.to_owned()),
                )
                .child(
                    form::description(path.to_owned(), cx)
                        .text_size(type_size(12.))
                        .truncate()
                        .text_ellipsis_middle(),
                )
                .tooltip(detail_tip(format!("{name} · {path}"))),
        )
}

fn connection(connected: bool, reconnecting: bool, cx: &App) -> Div {
    let c = crate::theme::colors(cx);
    let ink = if reconnecting {
        c.warning
    } else if connected {
        c.success
    } else {
        c.text_secondary
    };
    row()
        .flex_none()
        .gap(px(6.))
        .text_color(rgb(ink))
        .text_size(type_size(13.))
        .child(div().size(px(6.)).rounded_full().bg(rgb(ink)))
        .child(link_status(connected, reconnecting))
}

fn icon_command(
    id: String,
    icon: Glyph,
    label: &'static str,
    w: &mut Window,
    cx: &Cx,
    make: impl Fn() -> Device + 'static,
) -> IconButton {
    let c = crate::theme::colors(cx);
    let ink = match icon {
        Glyph::Trash | Glyph::Ban | Glyph::Minus | Glyph::Unplug => c.error,
        _ => c.accent,
    };
    tool_with_hover(w, cx, id, icon, label, ink)
        .map_button(|b| b.tab_index(0))
        .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {
            cx.stop_propagation();
            if let ClickEvent::Keyboard(key) = event {
                let Some(panel) = &s.devices.panel else {
                    return;
                };
                if !key.bounds.is_contained_within(&panel.scroll.bounds()) {
                    reveal_bounds(&panel.scroll, key.bounds);
                    cx.notify();
                    return;
                }
            }
            s.device_command(make());
            cx.notify();
        }))
}

fn reveal_bounds(scroll: &ScrollHandle, bounds: Bounds<Pixels>) -> bool {
    let view = scroll.bounds();
    let dy = (view.top() + px(4.) - bounds.top()).max(px(0.))
        + (view.bottom() - px(4.) - bounds.bottom()).min(px(0.));
    if dy != px(0.) {
        scroll.set_offset(scroll.offset() + point(px(0.), dy));
    }
    dy != px(0.)
}

struct DeviceRow<'a> {
    name: &'a str,
    pin: &'a str,
    detail: String,
    connected: bool,
    reconnecting: bool,
    expandable: Option<&'a ServerId>,
}

impl Panel {
    fn card_row(&self, id: String, w: &mut Window, cx: &App) -> Div {
        let (focus, entered) = w.with_global_id(id.into(), |key, w| {
            w.with_element_state(
                key,
                |state: Option<(FocusHandle, Option<FocusHandle>)>, w| {
                    let (focus, previous) = state.unwrap_or_else(|| (cx.focus_handle(), None));
                    let current = w.focused(cx).filter(|_| focus.contains_focused(w, cx));
                    let entered = current.is_some() && current != previous;
                    ((focus.clone(), entered), (focus, current))
                },
            )
        });
        row()
            .relative()
            .flex_none()
            .track_focus(&focus)
            .tab_stop(false)
            .when(entered && w.last_input_was_keyboard(), |line| {
                let scroll = self.scroll.clone();
                line.on_children_prepainted(move |children, w, _| {
                    let Some(bounds) = children.into_iter().reduce(|a, b| a.union(&b)) else {
                        return;
                    };
                    if reveal_bounds(&scroll, bounds) {
                        w.request_animation_frame();
                    }
                })
            })
    }

    fn device_card(
        &self,
        id: String,
        device: DeviceRow<'_>,
        actions: Div,
        w: &mut Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        let c = crate::theme::colors(cx);
        let tip = format!("{} · {}", device.name, device.detail);
        let marker = row()
            .flex_none()
            .w(px(surface::ICON_SIZE))
            .justify_center()
            .when(device.expandable.is_none(), |slot| {
                slot.child(div().size(px(5.)).rounded_full().bg(rgb(c.text_muted)))
            })
            .when_some(device.expandable, |slot, server| {
                let arrow = if self.collapsed.contains(server) {
                    Glyph::ChevronRight
                } else {
                    Glyph::ChevronDown
                };
                slot.child(glyph(arrow, 14.).text_color(rgb(c.accent)))
            });
        let title = row()
            .id("device-summary")
            .interactive_row(cx)
            .flex_1()
            .min_w_0()
            .gap(px(GAP))
            .when_some(device.expandable, |row, server| {
                let target = server.clone();
                row.tab_index(0)
                    .aria_label(device.name.to_owned())
                    .cursor_pointer()
                    .hover(|r| r.bg(rgb(c.hover)))
                    .focus_visible(|r| r.bg(rgb(c.hover)))
                    .on_click(click(cx, move |s, _, _| {
                        if let Some(p) = &mut s.devices.panel
                            && !p.collapsed.remove(&target)
                        {
                            p.collapsed.insert(target.clone());
                        }
                    }))
            })
            .child(marker)
            .child(glyph(Glyph::Monitor, ICON))
            .child(
                column()
                    .id("identity")
                    .flex_1()
                    .gap(px(2.))
                    .child(div().truncate().child(device.name.to_owned()))
                    .child(form::description(device.detail, cx).truncate())
                    .tooltip(detail_tip(tip)),
            );
        let header = self
            .card_row(format!("{id}-line"), w, cx)
            .gap(px(12.))
            .child(title)
            .child(connection(device.connected, device.reconnecting, cx))
            .child(actions.min_w(px(80.)).justify_end());
        surface::card(cx)
            .id(id)
            .gap(px(4.))
            .child(header)
            .when(self.fingerprints, |card| {
                card.child(fingerprint(device.pin, cx).pl(px(TITLE_INSET)).pb(px(4.)))
            })
    }
}

impl Desktop {
    pub(super) fn host_card(
        &self,
        host: &VisitorView,
        panel: &Panel,
        w: &mut Window,
        cx: &Cx,
    ) -> Div {
        let pin = host.server.fingerprint();
        let online = host.connected && !host.reconnecting;
        let mut actions = row().flex_none().gap(px(4.));
        let server = host.server.clone();
        if host.connected || host.reconnecting {
            actions = actions.child(icon_command(
                format!("disconnect-{pin}"),
                Glyph::Unplug,
                tr("断开连接", "Disconnect"),
                w,
                cx,
                move || Device::Disconnect(server.clone()),
            ));
        } else if host.trusted {
            actions = actions.child(icon_command(
                format!("reconnect-{pin}"),
                Glyph::RefreshCw,
                tr("重新连接", "Reconnect"),
                w,
                cx,
                move || Device::Retry(server.clone()),
            ));
        }
        let forget = host.server.clone();
        actions = actions.child(icon_command(
            format!("forget-{pin}"),
            Glyph::Trash,
            tr("忘记设备", "Forget device"),
            w,
            cx,
            move || Device::Forget(forget.clone()),
        ));
        let device = DeviceRow {
            name: &host.name,
            pin,
            detail: format!("{} · {}", host.address, persistence(host.trusted)),
            connected: host.connected,
            reconnecting: host.reconnecting,
            expandable: online.then_some(&host.server),
        };
        let group =
            surface::list().child(panel.device_card(format!("host-{pin}"), device, actions, w, cx));
        if !online || panel.collapsed.contains(&host.server) {
            return group;
        }
        let mut projects = surface::card(cx).when(host.available.is_empty(), |card| {
            card.child(form::description(
                tr("没有获准访问的项目。", "No authorized projects."),
                cx,
            ))
        });
        for workspace in &host.available {
            let key = WorkspaceKey {
                server: host.server.clone(),
                workspace: workspace.id.0.clone(),
            };
            let attached = self.devices.data.projects.iter().any(|p| p.key == key);
            let (icon, label) = if attached {
                (Glyph::Minus, tr("移除项目", "Remove project"))
            } else {
                (Glyph::Plus, tr("添加项目", "Add project"))
            };
            let id = format!("mount-{pin}-{}", key.workspace);
            let line = panel
                .card_row(format!("project-line-{id}"), w, cx)
                .id(format!("project-{id}"))
                .gap(px(12.))
                .py(px(4.))
                .child(project_label(&workspace.name, &workspace.path, cx).flex_1())
                .child(icon_command(id, icon, label, w, cx, move || {
                    if attached {
                        Device::Remove(key.clone())
                    } else {
                        Device::Attach(key.clone())
                    }
                }));
            projects = projects.child(line);
        }
        group.child(surface::branch(projects, cx))
    }
}

pub(super) fn visitor_card(
    peer: &Peer,
    remembered: bool,
    connected: bool,
    panel: &Panel,
    w: &mut Window,
    cx: &Cx,
) -> Stateful<Div> {
    let pin = &peer.fingerprint;
    let mut actions = row().flex_none().gap(px(4.));
    if connected {
        let end = pin.clone();
        actions = actions.child(icon_command(
            format!("end-{pin}"),
            Glyph::Unplug,
            tr("断开连接", "Disconnect"),
            w,
            cx,
            move || {
                Device::Host(Host::Disconnect {
                    fingerprint: end.clone(),
                })
            },
        ));
    }
    let revoke = pin.clone();
    actions = actions.child(icon_command(
        format!("revoke-{pin}"),
        Glyph::Trash,
        tr("撤销访问", "Revoke access"),
        w,
        cx,
        move || {
            Device::Host(Host::Revoke {
                fingerprint: revoke.clone(),
            })
        },
    ));
    let block = pin.clone();
    actions = actions.child(icon_command(
        format!("block-{pin}"),
        Glyph::Ban,
        tr("加入黑名单并撤销访问", "Block and revoke access"),
        w,
        cx,
        move || {
            Device::Host(Host::Block {
                target: BlockTarget::Visitor(block.clone()),
            })
        },
    ));
    let device = DeviceRow {
        name: &peer.name,
        pin,
        detail: persistence(remembered).into(),
        connected,
        reconnecting: false,
        expandable: None,
    };
    panel.device_card(format!("visitor-{pin}"), device, actions, w, cx)
}

impl Desktop {
    pub(super) fn blocked_panel(
        &self,
        mut body: Stateful<Div>,
        panel: &Panel,
        w: &mut Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        let mut blocked: Vec<_> = self.devices.data.host.blocked.iter().collect();
        blocked.sort_by_key(|entry| std::cmp::Reverse(entry.blocked_at_ms));
        body = body.child(form::description(tr(
            "黑名单中的设备无法访问本机。解除后，对方需要重新配对。",
            "Blocked devices cannot access this computer. After you unblock a device, it must pair again.",
        ), cx));
        if blocked.is_empty() {
            return body.child(
                surface::card(cx)
                    .min_h(px(172.))
                    .items_center()
                    .justify_center()
                    .child(
                        glyph(Glyph::Ban, 24.)
                            .text_color(rgb(crate::theme::colors(cx).text_secondary)),
                    )
                    .child(tr("黑名单为空", "No blocked devices")),
            );
        }
        for entry in blocked {
            let pin = &entry.peer.fingerprint;
            let target = pin.clone();
            let date = DateTime::from_timestamp_millis(entry.blocked_at_ms as i64)
                .map(|time| {
                    time.with_timezone(&Local)
                        .format("%Y-%m-%d %H:%M")
                        .to_string()
                })
                .unwrap_or_else(|| "—".into());
            let label = format!("{} {date}", tr("加入时间", "Blocked on"));
            let header = panel
                .card_row(format!("blocked-line-{pin}"), w, cx)
                .gap(px(12.))
                .child(
                    surface::leading(
                        glyph(Glyph::Monitor, ICON),
                        column()
                            .child(entry.peer.name.clone())
                            .child(form::description(label, cx)),
                    )
                    .flex_1(),
                )
                .child(command(
                    format!("unblock-{pin}"),
                    tr("解除黑名单", "Unblock"),
                    Variant::Default,
                    w,
                    cx,
                    move || {
                        Device::Host(Host::Unblock {
                            fingerprint: target.clone(),
                        })
                    },
                ));
            body = body.child(
                surface::card(cx)
                    .id(format!("blocked-{pin}"))
                    .py(px(12.))
                    .child(header)
                    .child(fingerprint(pin, cx).pl(px(34.))),
            );
        }
        body
    }
}
