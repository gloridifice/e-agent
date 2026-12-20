use super::*;
use e_client::{
    devices::{DeviceCommand as Device, Devices, Pairing, ProjectView},
    directory::{ServerId, WorkspaceKey},
};
use e_desktop::components::{
    action::{Variant, button_with, sized_button},
    form::{self, Toggle},
    surface::ControlSize,
    tooltip,
};
use e_runtime::{lan::discovery, remote::HostCommand as Host};
use std::{
    net::SocketAddrV4,
    time::{SystemTime, UNIX_EPOCH},
};
use yummy_gpui::kit::component::input::InputState;

mod cards;
mod connected;
mod listen;
mod pairing;
mod sharing;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Connect,
    Share,
    Manage,
}

impl Page {
    const ALL: [Self; 3] = [Self::Connect, Self::Share, Self::Manage];

    fn item(self) -> (Glyph, &'static str) {
        match self {
            Self::Connect => (Glyph::Globe, tr("连接设备", "Connect")),
            Self::Share => (Glyph::MonitorUp, tr("共享本机", "Share this PC")),
            Self::Manage => (Glyph::MonitorSmartphone, tr("设备管理", "Devices")),
        }
    }
}

#[derive(Default)]
pub(crate) struct DeviceState {
    pub(crate) data: Devices,
    pub(crate) sharing: Option<crate::settings::LanSharing>,
    panel: Option<Panel>,
    serial: u64,
    deadline: Option<(u64, Instant)>,
}

impl DeviceState {
    pub(crate) fn open(&self) -> bool {
        self.panel.is_some()
    }

    fn request(&mut self) -> u64 {
        self.serial += 1;
        self.serial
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
    page: Page,
    entering: bool,
    fingerprints: bool,
    collapsed: std::collections::HashSet<ServerId>,
    scroll: ScrollHandle,
    name: Entity<InputState>,
    listen: Entity<InputState>,
    custom: Entity<InputState>,
    issuing: Option<u64>,
    code: Option<(u64, String)>,
    expiry: Option<Task<()>>,
    address: Entity<InputState>,
    target: Option<SocketAddrV4>,
    pair_request: Option<u64>,
    password: Entity<InputState>,
    remember: bool,
    error: Option<&'static str>,
}

fn secret(w: &mut Window, cx: &mut Cx) -> Entity<InputState> {
    cx.new(|cx| InputState::new(w, cx).masked(true))
}

impl Panel {
    fn reset_target(&mut self, w: &mut Window, cx: &mut Cx) {
        self.target = None;
        self.password = secret(w, cx);
        self.remember = false;
        self.error = None;
    }
}

fn controls() -> Div {
    row().flex_none().flex_wrap().gap(px(8.))
}

fn inline_details(name: &str, detail: impl Into<SharedString>, cx: &App) -> Div {
    row()
        .min_w_0()
        .flex_wrap()
        .gap_x(px(10.))
        .gap_y(px(2.))
        .child(div().max_w_full().child(name.to_owned()))
        .child(form::description(detail, cx).max_w_full())
}

fn device_card(
    id: impl Into<ElementId>,
    name: &str,
    detail: String,
    w: &mut Window,
    cx: &Cx,
) -> Stateful<Div> {
    sized_button(w, cx, id, Variant::Default, ControlSize::Large)
        .tab_index(0)
        .w_full()
        .justify_start()
        .py(px(9.))
        .gap(px(10.))
        .child(glyph(Glyph::Monitor, 17.))
        .tooltip(cards::detail_tip(format!("{name} · {detail}")))
        .child(cards::identity(name, detail, cx))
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
        let forgotten = match &cmd {
            Device::Forget(id) => Some(id.clone()),
            _ => None,
        };
        if self.dispatch(Command::Device(cmd))
            && let Some(id) = forgotten
        {
            self.forget_visibility(&id);
        }
    }

    pub(crate) fn register_local_projects(&mut self) -> bool {
        if self.demo || !self.loaded {
            return false;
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
        self.dispatch(Command::Device(Device::Host(Host::Register { paths })))
    }

    pub(crate) fn update_devices(&mut self, data: Devices, cx: &mut Cx) {
        let challenge = data.host.listening.and(data.host.challenge);
        if self.devices.deadline.map(|(id, _)| id) != challenge.map(|status| status.generation) {
            self.devices.deadline = challenge.map(|status| {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default();
                let remaining = Duration::from_millis(status.expires_at_ms).saturating_sub(now);
                (
                    status.generation,
                    Instant::now() + remaining.min(Duration::from_secs(300)),
                )
            });
            if let Some(panel) = &mut self.devices.panel {
                panel.code = None;
                panel.expiry = None;
            }
        }
        if data.host.listening.is_none()
            && let Some(panel) = &mut self.devices.panel
        {
            panel.issuing = None;
        }
        if let (Some(address), Some(peer)) = (data.host.listening, &data.host.identity)
            && self.devices.data.host.listening.is_none()
        {
            self.save_lan_sharing(
                crate::settings::LanSharing {
                    enabled: true,
                    address,
                    name: peer.name.clone(),
                },
                cx,
            );
        }
        self.devices.data = data;
        self.schedule_pairing_countdown(cx);
    }

    pub(crate) fn report_device_or_desktop_error(&mut self, msg: String) {
        if let Some(panel) = &mut self.devices.panel {
            panel.issuing = None;
        }
        self.error = Some(msg);
    }

    fn cancel_device_pairing(&mut self) {
        if let Some(request) = self
            .devices
            .panel
            .as_mut()
            .and_then(|p| p.pair_request.take())
        {
            self.device_command(Device::CancelPair { request });
        }
    }

    pub(crate) fn pairing_unavailable(&mut self, request: u64) {
        if self
            .devices
            .panel
            .as_ref()
            .is_some_and(|p| p.pair_request == Some(request))
        {
            self.devices.data.pairing = Some((request, Pairing::Failed));
        }
    }

    pub(crate) fn open_devices(&mut self, w: &mut Window, cx: &mut Cx) {
        self.cancel_device_pairing();
        self.voice.disarm_space();
        self.menu = None;
        self.context_menu = None;
        self.navigation = None;
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        let d = &self.devices.data;
        let saved = self.devices.sharing.as_ref();
        self.devices.panel = Some(Panel {
            focus,
            opened: Instant::now(),
            page: if !d.host.pending.is_empty()
                || self.devices.count() > 0
                || !d.projects.is_empty()
                || !d.outgoing.is_empty()
            {
                Page::Manage
            } else if d.host.listening.is_some() {
                Page::Share
            } else {
                Page::Connect
            },
            entering: false,
            fingerprints: false,
            collapsed: Default::default(),
            scroll: ScrollHandle::new(),
            name: cx.new(|cx| {
                InputState::new(w, cx).default_value(
                    saved
                        .map(|s| s.name.clone())
                        .or_else(|| d.host.identity.as_ref().map(|p| p.name.clone()))
                        .unwrap_or_else(|| {
                            if self.demo {
                                "Studio-PC".into()
                            } else {
                                discovery::local_name()
                            }
                        }),
                )
            }),
            listen: listen::field(
                d.host.listening.or_else(|| saved.map(|s| s.address)),
                self.demo,
                w,
                cx,
            ),
            custom: secret(w, cx),
            code: None,
            issuing: None,
            expiry: None,
            address: cx.new(|cx| InputState::new(w, cx)),
            password: secret(w, cx),
            target: None,
            pair_request: None,
            remember: false,
            error: None,
        });
        self.register_local_projects();
        self.schedule_pairing_countdown(cx);
        if self
            .devices
            .panel
            .as_ref()
            .is_some_and(|p| p.page == Page::Connect)
        {
            self.device_command(Device::Discover);
        }
    }

    fn close_devices(&mut self, w: &mut Window, cx: &mut Cx) {
        self.cancel_device_pairing();
        self.devices.panel = None;
        w.focus(&self.focus, cx);
    }

    fn device_page(&mut self, page: Page, w: &mut Window, cx: &mut Cx) {
        if self
            .devices
            .panel
            .as_ref()
            .is_none_or(|panel| panel.page == page)
        {
            return;
        }
        self.cancel_device_pairing();
        let panel = self.devices.panel.as_mut().unwrap();
        panel.page = page;
        panel.entering = false;
        panel.scroll = ScrollHandle::new();
        panel.code = None;
        panel.issuing = None;
        panel.expiry = None;
        panel.custom = secret(w, cx);
        panel.reset_target(w, cx);
        w.focus(&panel.focus, cx);
        self.schedule_pairing_countdown(cx);
        if page == Page::Connect {
            self.device_command(Device::Discover);
        }
    }

    pub(crate) fn device_key(&mut self, event: &KeystrokeEvent, w: &mut Window, cx: &mut Cx) {
        let Some(panel) = self.devices.panel.as_ref() else {
            return;
        };
        let m = event.keystroke.modifiers;
        match event.keystroke.key.as_str() {
            "escape" => self.close_devices(w, cx),
            "tab" if m.control => {
                let pages = Page::ALL;
                let delta = if m.shift { pages.len() - 1 } else { 1 };
                self.device_page(pages[(panel.page as usize + delta) % pages.len()], w, cx);
            }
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
        let pending = self.devices.data.host.pending.len();
        let (width, height, rail, compact) = self.sidebar_dialog_size(w);
        let hint_height = self.key_hint_height(w);
        let t = e_desktop::components::motion::entrance(Some(p.opened), 150., w, cx);
        let nav = column()
            .flex_none()
            .w(rail)
            .p(px(if compact { 8. } else { 12. }))
            .bg(rgb(colors.panel))
            .rounded_l(px(crate::theme::radius(cx).xl.into()))
            .when(!compact, |nav| {
                nav.child(
                    div()
                        .mx(px(9.))
                        .mt(px(6.))
                        .mb(px(18.))
                        .text_size(type_size(16.))
                        .child(tr("局域网", "Local network")),
                )
            })
            .child(e_desktop::components::navigation::navigation(
                "device-nav",
                Page::ALL.map(Page::item),
                p.page as usize,
                compact,
                w,
                cx,
                cx.listener(|s, index: &usize, w, cx| {
                    cx.stop_propagation();
                    s.device_page(Page::ALL[*index], w, cx);
                    cx.notify();
                }),
            ))
            .when(self.demo && !compact, |nav| {
                nav.child(div().flex_1()).child(
                    form::description(tr("模拟模式 · 不联网", "Demo · Offline"), cx)
                        .p(px(8.))
                        .text_size(type_size(12.)),
                )
            });
        let header = row()
            .flex_none()
            .gap(px(6.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(type_size(18.))
                    .child(p.page.item().1),
            )
            .when(
                p.page == Page::Manage
                    && (self.devices.data.host.identity.is_some()
                        || !self.devices.data.outgoing.is_empty()
                        || !self.devices.data.host.incoming.is_empty()
                        || !self.devices.data.host.trusted.is_empty()),
                |r| {
                    r.child(
                        ghost_button(w, cx, "device-fingerprints")
                            .tab_index(0)
                            .child(glyph(
                                if p.fingerprints {
                                    Glyph::EyeOff
                                } else {
                                    Glyph::Info
                                },
                                14.,
                            ))
                            .child(if p.fingerprints {
                                tr("隐藏指纹", "Hide fingerprints")
                            } else {
                                tr("显示指纹", "Show fingerprints")
                            })
                            .on_click(click(cx, |s, _, _| {
                                if let Some(panel) = &mut s.devices.panel {
                                    panel.fingerprints = !panel.fingerprints;
                                }
                            })),
                    )
                },
            )
            .when(pending > 0 && p.page != Page::Manage, |r| {
                r.child(action(
                    "device-pending",
                    tr("查看请求", "Requests"),
                    Variant::Primary,
                    w,
                    cx,
                    |s, w, cx| s.device_page(Page::Manage, w, cx),
                ))
            })
            .child(
                ghost_button(w, cx, "devices-close")
                    .tab_index(0)
                    .child(glyph(Glyph::Close, 14.))
                    .tooltip(tooltip(tr("关闭 (Esc)", "Close (Esc)")))
                    .on_click(click(cx, Self::close_devices)),
            );
        let mut body = column()
            .id(("devices-page", p.page as usize))
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&p.scroll)
            .gap(px(8.))
            .pb(px(8.));
        if self.demo && compact {
            body = body.child(form::description(
                tr("模拟模式 · 不联网", "Demo · Offline"),
                cx,
            ));
        }
        body = match p.page {
            Page::Connect => self.pairing_panel(body, p, w, cx),
            Page::Share => self.sharing_panel(body, p, w, cx),
            Page::Manage => self.connected_panel(body, p, w, cx),
        };
        let mut panel = column()
            .flex_1()
            .min_w_0()
            .px(px(if compact { 14. } else { 24. }))
            .py(px(16.))
            .gap(px(14.))
            .text_size(type_size(14.))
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
            .pb(hint_height)
            .justify_center()
            .child(
                form::dialog_backdrop(t)
                    .bottom(hint_height)
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, w, cx| {
                            cx.stop_propagation();
                            s.close_devices(w, cx);
                            cx.notify();
                        }),
                    ),
            )
            .child(
                form::dialog(width, height, t, cx)
                    .items_stretch()
                    .id("devices")
                    .track_focus(&p.focus)
                    .tab_group()
                    .tab_stop(false)
                    .occlude()
                    .child(nav)
                    .child(panel.child(body))
                    .child(form::dialog_stroke(cx)),
            )
    }
}
