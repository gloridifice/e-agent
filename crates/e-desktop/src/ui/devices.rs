use super::*;
use e_client::{
    devices::{DeviceCommand as Device, Devices, Pairing, ProjectView},
    directory::{ServerId, WorkspaceKey},
};
use e_native_ui::components::{
    action::Variant,
    form::{self, Toggle},
    navigation::{NavigationLayout, NavigationRow, navigation_rows},
    settings as surface, tooltip,
};
use e_runtime::{
    lan::discovery,
    remote::{BlockTarget, HostCommand as Host},
};
use std::{
    net::SocketAddrV4,
    time::{SystemTime, UNIX_EPOCH},
};
use yummy_gpui::kit::component::input::{InputEvent, InputState};

mod cards;
mod connected;
mod consent;
mod listen;
mod pairing;
mod sharing;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Connect,
    Share,
    Manage,
    Blocked,
}

impl Page {
    const ALL: [Self; 4] = [Self::Connect, Self::Share, Self::Manage, Self::Blocked];

    fn item(self) -> (Glyph, &'static str) {
        match self {
            Self::Connect => (Glyph::Globe, tr("连接设备", "Connect")),
            Self::Share => (Glyph::MonitorUp, tr("共享本机", "Share this PC")),
            Self::Manage => (Glyph::MonitorSmartphone, tr("设备管理", "Devices")),
            Self::Blocked => (Glyph::Ban, tr("黑名单", "Blocklist")),
        }
    }
}

#[derive(Default)]
pub(crate) struct DeviceState {
    pub(crate) data: Devices,
    pub(crate) sharing: Option<crate::settings::LanSharing>,
    panel: Option<Panel>,
    review: Option<consent::Review>,
    serial: u64,
    deadline: Option<(u64, Instant)>,
}

impl DeviceState {
    pub(crate) fn open(&self) -> bool {
        self.panel.is_some() || self.reviewing()
    }

    pub(super) fn reviewing(&self) -> bool {
        self.review.is_some()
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
    share_collapsed: bool,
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
    error: Option<FieldError>,
}

struct FieldError {
    field: EntityId,
    message: &'static str,
    _until_edit: Subscription,
}

impl FieldError {
    fn new(input: &Entity<InputState>, message: &'static str, cx: &mut Cx) -> Self {
        let until_edit = cx.subscribe(input, |s, field, event, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(p) = &mut s.devices.panel
                && p.error
                    .as_ref()
                    .is_some_and(|e| e.field == field.entity_id())
            {
                p.error = None;
                cx.notify();
            }
        });
        Self {
            field: input.entity_id(),
            message,
            _until_edit: until_edit,
        }
    }
}

fn secret(w: &mut Window, cx: &mut Cx) -> Entity<InputState> {
    cx.new(|cx| InputState::new(w, cx).masked(true))
}

impl Panel {
    fn feedback(&self, input: &Entity<InputState>, cx: &App) -> Option<Div> {
        self.error
            .as_ref()
            .filter(|e| e.field == input.entity_id())
            .map(|e| {
                form::description(e.message, cx)
                    .ml(surface::label_offset())
                    .text_color(rgb(crate::theme::colors(cx).error))
            })
    }

    fn input_row(
        &self,
        input: &Entity<InputState>,
        icon: Glyph,
        label: &'static str,
        hint: &'static str,
        narrow: bool,
        cx: &App,
    ) -> Div {
        let field = text_input(input, hint, InputSize::Small, cx, |i| {
            i.aria_label(label).tab_index(0)
        })
        .flat()
        .h(surface::CONTROL_HEIGHT);
        column()
            .flex_none()
            .gap(px(4.))
            .child(surface::field_row(icon, label, field, narrow))
            .children(self.feedback(input, cx))
    }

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

fn empty_card(icon: Glyph, title: &'static str, cx: &App) -> Div {
    surface::card(cx)
        .min_h(px(172.))
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(glyph(icon, 24.).text_color(rgb(crate::theme::colors(cx).text_secondary)))
        .child(title)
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

fn action(
    id: impl Into<ElementId>,
    label: &'static str,
    variant: Variant,
    w: &mut Window,
    cx: &Cx,
    run: impl Fn(&mut Desktop, &mut Window, &mut Cx) + 'static,
) -> Stateful<Div> {
    surface::button_with(w, cx, id, variant)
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
            self.forget_remote_preferences(&id);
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

    pub(crate) fn finish_failed_device_operation(&mut self) {
        if let Some(review) = &mut self.devices.review {
            review.sending = false;
        }
        if let Some(panel) = &mut self.devices.panel {
            panel.issuing = None;
        }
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
            page: if self.devices.count() > 0 || !d.projects.is_empty() || !d.outgoing.is_empty() {
                Page::Manage
            } else if d.host.listening.is_some() {
                Page::Share
            } else {
                Page::Connect
            },
            entering: false,
            fingerprints: false,
            share_collapsed: false,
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

    pub(super) fn device_panel(&self, w: &mut Window, cx: &Cx) -> Option<Div> {
        let p = self.devices.panel.as_ref()?;
        let (width, height, rail, compact) = self.sidebar_dialog_size(w);
        let hint_height = self.key_hint_height(w);
        let t = e_native_ui::components::motion::entrance(Some(p.opened), 150., w, cx);
        let layout = surface::SettingsPage::new(width, height, rail, compact);
        let nav = layout
            .rail(tr("局域网", "Local network"))
            .child(navigation_rows(
                "device-nav",
                Page::ALL.map(|page| {
                    let (icon, label) = page.item();
                    NavigationRow {
                        icon,
                        label,
                        nested: false,
                        expanded: None,
                    }
                }),
                p.page as usize,
                NavigationLayout::Tree { compact },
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
        let icons_only = layout.body_width < w.rem_size() * 28.;
        let header = surface::header(p.page.item().1)
            .when(p.page == Page::Connect, |bar| {
                bar.child(self.pairing_actions(p, icons_only, w, cx))
            })
            .when(
                p.page == Page::Manage
                    && (self.devices.data.host.identity.is_some()
                        || !self.devices.data.outgoing.is_empty()
                        || !self.devices.data.host.incoming.is_empty()
                        || !self.devices.data.host.trusted.is_empty()),
                |r| {
                    let (icon, name) = if p.fingerprints {
                        (Glyph::EyeOff, tr("隐藏指纹", "Hide fingerprints"))
                    } else {
                        (Glyph::Eye, tr("显示指纹", "Show fingerprints"))
                    };
                    r.child(
                        surface::header_action(
                            w,
                            cx,
                            "device-fingerprints",
                            icon,
                            name,
                            icons_only,
                        )
                        .tab_index(0)
                        .on_click(click(cx, |s, _, _| {
                            if let Some(panel) = &mut s.devices.panel {
                                panel.fingerprints = !panel.fingerprints;
                            }
                        })),
                    )
                },
            );
        let close = tool(
            w,
            cx,
            "devices-close",
            Glyph::Close,
            tr("关闭 (Esc)", "Close (Esc)"),
        )
        .map_button(|b| b.tab_index(0))
        .on_click(click(cx, Self::close_devices));
        let mut body = column()
            .id(("devices-page", p.page as usize))
            .flex_1()
            .min_h_0()
            .row_gutter()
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
            Page::Connect => {
                self.pairing_panel(body, p, layout.body_width < w.rem_size() * 34., w, cx)
            }
            Page::Share => self.sharing_panel(body, p, layout.body_width, w, cx),
            Page::Manage => self.connected_panel(body, p, w, cx),
            Page::Blocked => self.blocked_panel(body, p, w, cx),
        };
        let panel = surface::page_body(header.child(close));
        Some(
            row()
                .absolute()
                .inset_0()
                .pb(hint_height)
                .justify_center()
                .child(
                    dialog_backdrop(t, hint_height, w, cx)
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
                    layout
                        .surface(t, nav, panel.child(body), cx)
                        .id("devices")
                        .track_focus(&p.focus)
                        .tab_group()
                        .tab_stop(false)
                        .occlude(),
                ),
        )
    }
}
