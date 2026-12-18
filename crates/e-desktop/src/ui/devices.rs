use super::*;
use e_client::{
    devices::{DeviceCommand as Device, Devices, ProjectView},
    directory::{ServerId, WorkspaceKey},
};
use e_desktop::components::{
    action::{Variant, button_with},
    form::{self, Toggle},
    tooltip,
};
use e_runtime::remote::HostCommand as Host;
use std::net::SocketAddrV4;
use yummy_gpui::kit::component::input::InputState;

mod connected;
mod pairing;

#[derive(Default)]
pub(crate) struct DeviceState {
    pub(crate) data: Devices,
    panel: Option<Panel>,
}

impl DeviceState {
    pub(crate) fn open(&self) -> bool {
        self.panel.is_some()
    }

    fn count(&self) -> usize {
        self.data
            .host
            .incoming
            .iter()
            .map(|p| p.fingerprint.as_str())
            .chain(
                self.data
                    .outgoing
                    .iter()
                    .filter(|v| v.connected && !v.reconnecting)
                    .map(|v| v.server.fingerprint()),
            )
            .collect::<std::collections::HashSet<_>>()
            .len()
    }
}

struct Panel {
    focus: FocusHandle,
    opened: Instant,
    connected: bool,
    scroll: ScrollHandle,
    name: Entity<InputState>,
    listen: Entity<InputState>,
    custom: Entity<InputState>,
    waiting_code: bool,
    code: Option<String>,
    expiry: Option<Task<()>>,
    address: Entity<InputState>,
    pin: Entity<InputState>,
    verified: Option<(SocketAddrV4, ServerId)>,
    password: Entity<InputState>,
    remember: bool,
    error: Option<&'static str>,
}

fn secret(w: &mut Window, cx: &mut Cx) -> Entity<InputState> {
    cx.new(|cx| InputState::new(w, cx).masked(true))
}

impl Panel {
    fn clear_code(&mut self) {
        self.code = None;
        self.waiting_code = false;
        self.expiry = None;
    }

    fn reset_target(&mut self, w: &mut Window, cx: &mut Cx) {
        self.verified = None;
        self.password = secret(w, cx);
        self.remember = false;
        self.error = None;
    }
}

fn controls() -> Div {
    row().flex_none().flex_wrap().gap(px(8.))
}

fn action(
    id: impl Into<ElementId>,
    label: &'static str,
    variant: Variant,
    w: &mut Window,
    cx: &Cx,
    run: impl Fn(&mut Desktop, &mut Window, &mut Cx) + 'static,
) -> Stateful<Div> {
    button_with(w, cx, id, variant)
        .tab_index(0)
        .child(label)
        .on_click(click(cx, run))
}

fn command(
    id: impl Into<ElementId>,
    label: &'static str,
    variant: Variant,
    w: &mut Window,
    cx: &Cx,
    make: impl Fn() -> Device + 'static,
) -> Stateful<Div> {
    action(id, label, variant, w, cx, move |s, _, _| {
        s.device_command(make())
    })
}

impl Desktop {
    fn device_command(&mut self, cmd: Device) {
        if let Some(panel) = &mut self.devices.panel {
            panel.error = None;
        }
        self.dispatch(Command::Device(cmd));
    }

    pub(crate) fn register_local_projects(&mut self) {
        if self.demo || !self.loaded {
            return;
        }
        let paths =
            self.projects
                .iter()
                .filter(|path| {
                    path.is_absolute()
                        && !self
                            .temporary_root
                            .as_ref()
                            .is_some_and(|root| path.starts_with(root))
                        && !self.chats.values().any(|c| {
                            c.session.info.temporary && path.starts_with(&c.session.info.cwd)
                        })
                })
                .cloned()
                .collect();
        self.device_command(Device::Host(Host::Register { paths }));
    }

    pub(crate) fn update_devices(&mut self, data: Devices) {
        if let Some(panel) = self.devices.panel.as_mut()
            && (data.host.listening.is_none()
                || (!data.host.challenge_active && !panel.waiting_code))
        {
            panel.clear_code();
        }
        self.devices.data = data;
    }

    pub(crate) fn report_device_or_desktop_error(&mut self, msg: String) {
        if let Some(panel) = &mut self.devices.panel
            && panel.waiting_code
        {
            panel.clear_code();
        }
        self.error = Some(msg);
    }

    fn open_devices(&mut self, w: &mut Window, cx: &mut Cx) {
        self.cancel_voice();
        self.menu = None;
        self.context_menu = None;
        self.navigation = None;
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        let d = &self.devices.data;
        self.devices.panel = Some(Panel {
            focus,
            opened: Instant::now(),
            connected: !d.host.pending.is_empty()
                || self.devices.count() > 0
                || !d.projects.is_empty(),
            scroll: ScrollHandle::new(),
            name: cx.new(|cx| {
                InputState::new(w, cx).default_value(
                    d.host
                        .identity
                        .as_ref()
                        .map(|p| p.name.clone())
                        .unwrap_or_default(),
                )
            }),
            listen: cx.new(|cx| InputState::new(w, cx)),
            custom: secret(w, cx),
            code: None,
            waiting_code: false,
            expiry: None,
            address: cx.new(|cx| InputState::new(w, cx)),
            pin: cx.new(|cx| InputState::new(w, cx)),
            password: secret(w, cx),
            verified: None,
            remember: false,
            error: None,
        });
        self.register_local_projects();
    }

    fn close_devices(&mut self, w: &mut Window, cx: &mut Cx) {
        self.devices.panel = None;
        w.focus(&self.focus, cx);
    }

    fn device_page(&mut self, connected: bool, w: &mut Window, cx: &mut Cx) {
        let Some(panel) = self.devices.panel.as_mut() else {
            return;
        };
        if panel.connected == connected {
            return;
        }
        panel.connected = connected;
        panel.scroll = ScrollHandle::new();
        panel.clear_code();
        panel.custom = secret(w, cx);
        panel.reset_target(w, cx);
        w.focus(&panel.focus, cx);
    }

    pub(crate) fn device_key(&mut self, event: &KeystrokeEvent, w: &mut Window, cx: &mut Cx) {
        let Some(panel) = self.devices.panel.as_ref() else {
            return;
        };
        let m = event.keystroke.modifiers;
        match event.keystroke.key.as_str() {
            "escape" => self.close_devices(w, cx),
            "tab" if m.control => self.device_page(!panel.connected, w, cx),
            "tab" => {
                if m.shift {
                    w.focus_prev(cx);
                } else {
                    w.focus_next(cx);
                }
                if !panel.focus.contains_focused(w, cx) {
                    w.focus(&panel.focus, cx);
                    w.focus_next(cx);
                }
            }
            key @ ("pageup" | "pagedown") => {
                let mut offset = panel.scroll.offset();
                offset.y +=
                    panel.scroll.bounds().size.height * if key == "pageup" { 0.9 } else { -0.9 };
                panel.scroll.set_offset(offset);
            }
            _ if !panel.focus.contains_focused(w, cx) => w.focus(&panel.focus, cx),
            _ => return,
        }
        cx.stop_propagation();
        w.prevent_default();
        cx.notify();
    }

    pub(super) fn device_panel(&self, w: &mut Window, cx: &Cx) -> Div {
        let p = self.devices.panel.as_ref().unwrap();
        let colors = crate::theme::colors(cx);
        let size = w.viewport_size();
        let width = (size.width - px(24.)).min(rems(40.).to_pixels(w.rem_size()));
        let height = (size.height - px(64.)).min(px(720.));
        let t = e_desktop::components::motion::entrance(Some(p.opened), 150., w, cx);
        let pending = self.devices.data.host.pending.len();
        let tabs = form::Segments::new("device-tabs", usize::from(p.connected), w);
        let connected = tr("已连接", "Connected");
        let header = row()
            .w_full()
            .flex_none()
            .gap(px(6.))
            .child(
                tabs.container(cx)
                    .flex_1()
                    .min_w_0()
                    .child(
                        tabs.item(0, "connection-new", tr("新建连接", "New connection"), cx)
                            .tab_index(0)
                            .focus_visible(move |b| b.bg(rgb(colors.hover)))
                            .on_click(click(cx, |s, w, cx| s.device_page(false, w, cx))),
                    )
                    .child(
                        tabs.item(
                            1,
                            "connection-list",
                            if pending > 0 {
                                format!("{connected} · {pending} !")
                            } else {
                                connected.into()
                            },
                            cx,
                        )
                        .tab_index(0)
                        .focus_visible(move |b| b.bg(rgb(colors.hover)))
                        .on_click(click(cx, |s, w, cx| s.device_page(true, w, cx))),
                    ),
            )
            .child(
                ghost_button(w, cx, "devices-close")
                    .tab_index(0)
                    .child(glyph(Glyph::Close, 14.))
                    .tooltip(tooltip(tr("关闭 (Esc)", "Close (Esc)")))
                    .on_click(click(cx, Self::close_devices)),
            );
        let mut body = column()
            .id(("devices-page", usize::from(p.connected)))
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&p.scroll)
            .gap(px(10.))
            .pb(px(8.));
        if self.demo {
            body = body.child(form::description(
                tr(
                    "模拟模式不会连接网络。",
                    "Demo mode does not use the network.",
                ),
                cx,
            ));
        }
        if let Some(me) = &self.devices.data.host.identity {
            let pin = me.fingerprint.clone();
            body = body
                .child(
                    form::setting_row(tr("本机指纹", "This device’s fingerprint")).child(action(
                        "device-copy-pin",
                        tr("复制指纹", "Copy fingerprint"),
                        Variant::Ghost,
                        w,
                        cx,
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(pin.clone()));
                        },
                    )),
                )
                .child(pairing::fingerprint(&me.fingerprint, cx));
        }
        body = if p.connected {
            self.connected_panel(body, w, cx)
        } else {
            self.pairing_panel(body, p, w, cx)
        };
        let mut panel = form::dialog(width, height, t, cx)
            .id("devices")
            .track_focus(&p.focus)
            .tab_group()
            .tab_stop(false)
            .occlude()
            .flex_col()
            .p(px(14.))
            .gap(px(12.))
            .child(header);
        if let Some(msg) = &self.error {
            panel = panel.child(
                row()
                    .w_full()
                    .text_color(rgb(colors.error))
                    .child(div().flex_1().child(msg.clone()))
                    .child(
                        ghost_button(w, cx, "device-dismiss")
                            .tab_index(0)
                            .child(tr("关闭", "Dismiss"))
                            .on_click(click(cx, |s, _, _| s.error = None)),
                    ),
            );
        }
        if let Some(msg) = p.error {
            panel = panel.child(div().w_full().text_color(rgb(colors.error)).child(msg));
        }
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .child(form::dialog_backdrop(t).occlude().on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| {
                    cx.stop_propagation();
                    s.close_devices(w, cx);
                    cx.notify();
                }),
            ))
            .child(panel.child(body).child(form::dialog_stroke(cx)))
    }
}
