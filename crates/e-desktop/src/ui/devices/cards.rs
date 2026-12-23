use super::{
    connected::{link_status, persistence},
    pairing::fingerprint,
    *,
};
use e_client::devices::VisitorView;
use e_native_ui::components::{action::tool_with_hover, surface};
use e_runtime::remote::Peer;

const GAP: f32 = 6.;
const MONITOR: f32 = 18.;
const DISCLOSURE_REM: f32 = 0.875;
const HEADER_GAP_REM: f32 = 0.5;

pub(super) fn card(cx: &App) -> yummy_gpui::Panel {
    surface::panel(cx)
        .bg(surface::control_fill(cx, 0.))
        .flex_none()
}

fn device_card(cx: &App) -> yummy_gpui::Panel {
    card(cx).text_color(rgb(crate::theme::colors(cx).text_secondary))
}

pub(super) fn identity(name: &str, detail: String, cx: &App) -> Div {
    row()
        .flex_1()
        .min_w_0()
        .gap(px(8.))
        .child(
            div()
                .flex_none()
                .max_w(relative(0.7))
                .text_size(type_size(13.))
                .truncate()
                .text_color(rgb(crate::theme::colors(cx).text))
                .child(name.to_owned()),
        )
        .child(form::description(detail, cx).min_w_0().truncate())
}

pub(super) fn detail_tip(label: String) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |w, cx| {
        component::tooltip::Tooltip::new(label.clone())
            .max_w(w.viewport_size().width * 0.85)
            .build(w, cx)
    }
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
        .gap(px(GAP))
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
}

fn device_icon(disclosure: bool, cx: &App) -> Div {
    row()
        .flex_none()
        .gap_2()
        .when(!disclosure, |icon| {
            icon.child(
                row().w_3p5().justify_center().child(
                    div()
                        .size(px(5.))
                        .rounded_full()
                        .bg(rgb(crate::theme::colors(cx).text_muted)),
                ),
            )
        })
        .child(glyph(Glyph::Monitor, MONITOR))
}

impl Desktop {
    pub(super) fn host_card(
        &self,
        host: &VisitorView,
        panel: &Panel,
        w: &mut Window,
        cx: &Cx,
    ) -> AnyElement {
        let pin = host.server.fingerprint();
        let online = host.connected && !host.reconnecting;
        let expanded = online && !panel.collapsed.contains(&host.server);
        let detail = format!("{} · {}", host.address, persistence(host.trusted));
        let id = format!("device-details-{pin}");
        let height = px(effects::row_height(w));
        let summary = panel
            .card_row(format!("host-line-{pin}"), w, cx)
            .id(id.clone())
            .flex_1()
            .min_w_0()
            .h(height)
            .gap(px(GAP))
            .tooltip(detail_tip(format!("{} · {detail}", host.name)))
            .child(device_icon(online, cx))
            .child(identity(&host.name, detail, cx))
            .child(connection(host.connected, host.reconnecting, cx));
        let bark = rgb(crate::theme::colors(cx).activity_detail);
        let mut header = panel
            .card_row(format!("host-actions-{pin}"), w, cx)
            .gap(px(4.));
        let server = host.server.clone();
        if host.connected || host.reconnecting {
            header = header.child(icon_command(
                format!("disconnect-{pin}"),
                Glyph::Unplug,
                tr("断开连接", "Disconnect"),
                w,
                cx,
                move || Device::Disconnect(server.clone()),
            ));
        } else if host.trusted {
            header = header.child(icon_command(
                format!("reconnect-{pin}"),
                Glyph::RefreshCw,
                tr("重新连接", "Reconnect"),
                w,
                cx,
                move || Device::Retry(server.clone()),
            ));
        }
        let forget = host.server.clone();
        header = header.child(icon_command(
            format!("forget-{pin}"),
            Glyph::Trash,
            tr("忘记设备", "Forget device"),
            w,
            cx,
            move || Device::Forget(forget.clone()),
        ));
        let title = column()
            .flex_1()
            .child(summary)
            .when(panel.fingerprints, |g| {
                g.child(fingerprint(pin, cx).px(px(GAP)).py(px(4.)))
            });
        if !online {
            return device_card(cx)
                .child(row().gap_2().child(title).child(header))
                .into_any_element();
        }
        let target = host.server.clone();
        let group = disclosure(id, title, expanded, cx, move |s, open| {
            if let Some(p) = &mut s.devices.panel {
                if open {
                    p.collapsed.remove(&target);
                } else {
                    p.collapsed.insert(target.clone());
                }
            }
        })
        .bg(surface::control_fill(cx, 0.))
        .actions(header);
        let arrow = w.rem_size() * DISCLOSURE_REM;
        let indent = arrow + w.rem_size() * HEADER_GAP_REM;
        let guide = || div().absolute().left(arrow * 0.5 - px(0.5));
        let mut projects = column().w_full().flex_none();
        if host.available.is_empty() {
            projects = projects.child(
                form::description(tr("没有获准访问的项目。", "No authorized projects."), cx)
                    .pl(indent + px(MONITOR + GAP))
                    .truncate(),
            );
        }
        for (index, workspace) in host.available.iter().enumerate() {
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
                .h(height)
                .w_full()
                .pl(indent)
                .gap(px(GAP))
                .when(index + 1 < host.available.len(), |r| {
                    r.child(guide().top_0().w(px(1.)).h_full().bg(bark))
                })
                .child(
                    guide()
                        .top_0()
                        .w(indent - arrow * 0.5 - px(3.))
                        .h(relative(0.5))
                        .border_l_1()
                        .border_b_1()
                        .border_color(bark)
                        .rounded_bl(px(6.)),
                )
                .child(
                    row()
                        .flex_none()
                        .w(px(MONITOR))
                        .justify_center()
                        .child(glyph(Glyph::Folder, 16.)),
                )
                .child(
                    identity(&workspace.name, workspace.path.clone(), cx)
                        .id(format!("path-{id}"))
                        .tooltip(detail_tip(format!(
                            "{} · {}",
                            workspace.name, workspace.path
                        ))),
                );
            projects = projects.child(if expanded {
                line.child(icon_command(id, icon, label, w, cx, move || {
                    if attached {
                        Device::Remove(key.clone())
                    } else {
                        Device::Attach(key.clone())
                    }
                }))
            } else {
                line.child(row().size(px(24.)).justify_center().child(glyph(icon, 14.)))
            });
        }
        group.child(projects).into_any_element()
    }
}

pub(super) fn visitor_card(
    peer: &Peer,
    remembered: bool,
    connected: bool,
    panel: &Panel,
    w: &mut Window,
    cx: &Cx,
) -> yummy_gpui::Panel {
    let pin = &peer.fingerprint;
    let kind = persistence(remembered);
    let mut header = panel
        .card_row(format!("visitor-line-{pin}"), w, cx)
        .h(px(effects::row_height(w)))
        .gap(px(GAP))
        .child(device_icon(false, cx))
        .child(
            identity(&peer.name, kind.into(), cx)
                .id(format!("visitor-{pin}"))
                .tooltip(detail_tip(format!("{} · {kind}", peer.name))),
        )
        .child(connection(connected, false, cx));
    if connected {
        let end = pin.clone();
        header = header.child(icon_command(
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
    header = header.child(icon_command(
        format!("revoke-{pin}"),
        Glyph::Ban,
        tr("撤销访问", "Revoke access"),
        w,
        cx,
        move || {
            Device::Host(Host::Revoke {
                fingerprint: revoke.clone(),
            })
        },
    ));
    device_card(cx).child(header).when(panel.fingerprints, |g| {
        g.child(fingerprint(pin, cx).px(px(GAP)).py(px(4.)))
    })
}
