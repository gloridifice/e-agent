use super::*;
use e_native_ui::{Glyph, components::glyph};
use yummy_gpui::kit::component::Sizable;

pub(super) struct Connect {
    pub adding: bool,
    address: Entity<InputState>,
    password: Entity<InputState>,
    remember: bool,
    help: bool,
    browser: Option<discovery::Browser>,
    nearby: bool,
    request: u64,
    problem: Option<&'static str>,
}

fn pairing_input(secret: bool, w: &mut Window, cx: &mut Context<Mobile>) -> Entity<InputState> {
    use yummy_gpui::kit::component::input::InputEvent;
    let state = cx.new(|cx| {
        InputState::new(w, cx)
            .masked(secret)
            .placeholder(if secret {
                "Code or password"
            } else {
                "192.168.1.10:8443"
            })
    });
    cx.subscribe_in(&state, w, move |this, _, event, w, cx| match event {
        InputEvent::Change if this.connect.problem.take().is_some() => cx.notify(),
        InputEvent::PressEnter { .. } if !secret => {
            this.connect.password.update(cx, |s, cx| s.focus(w, cx));
            w.request_virtual_keyboard();
        }
        InputEvent::PressEnter { .. } => {
            w.blur(cx);
            w.dismiss_virtual_keyboard();
        }
        _ => {}
    })
    .detach();
    state
}

impl Connect {
    pub fn new(w: &mut Window, cx: &mut Context<Mobile>) -> Self {
        Self {
            adding: false,
            address: pairing_input(false, w, cx),
            password: pairing_input(true, w, cx),
            remember: false,
            help: false,
            browser: None,
            nearby: false,
            request: 0,
            problem: None,
        }
    }

    pub fn page(&self) -> Page {
        if self.help || self.nearby {
            Page::PairingDetail
        } else {
            Page::Connect
        }
    }

    pub fn discover(&mut self, active: bool, cx: &mut Context<Mobile>) {
        if active != self.browser.is_some() {
            self.browser = active.then(|| discovery::Browser::new(cx));
        }
    }

    pub fn update(&mut self, next: Option<(u64, Pairing)>, previous: Option<(u64, Pairing)>) {
        if next == previous {
            return;
        }
        self.problem = match next {
            Some((_, Pairing::Incompatible)) => Some("This host uses an incompatible version."),
            Some((_, Pairing::Failed)) => {
                Some("Pairing failed. Check the address and request a new code.")
            }
            Some((_, Pairing::Complete)) => {
                self.adding = false;
                self.remember = false;
                None
            }
            _ => None,
        };
    }
}

pub(super) fn page_title(label: &'static str) -> Div {
    use std::sync::{Arc, LazyLock};
    static MARK: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Svg,
            include_bytes!("../../assets/mark.svg").to_vec(),
        ))
    });
    row()
        .gap(px(10.))
        .child(img(MARK.clone()).size(px(22.)))
        .child(
            div()
                .text_size(px(19.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
}

impl Mobile {
    pub(super) fn add_host(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.connect
            .address
            .update(cx, |s, cx| s.set_value("", w, cx));
        self.connect.adding = true;
        self.connect.nearby = false;
        self.connect.problem = None;
        self.connect.remember = false;
        self.notice = None;
        w.blur(cx);
        w.dismiss_virtual_keyboard();
        cx.notify();
    }

    fn pair(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let form = &mut self.connect;
        let address = form
            .address
            .read(cx)
            .value()
            .trim()
            .parse::<std::net::SocketAddrV4>();
        let Ok(address) = address else {
            form.problem = Some("Enter the LAN IPv4 address and port, e.g. 192.168.1.10:8443");
            cx.notify();
            return;
        };
        let secret = form.password.read(cx).value().to_string();
        if secret.is_empty() {
            form.problem = Some("Enter the host's code or password.");
            cx.notify();
            return;
        }
        w.blur(cx);
        w.dismiss_virtual_keyboard();
        form.password = pairing_input(true, w, cx);
        form.request += 1;
        form.problem = None;
        let command = Device::Pair {
            request: form.request,
            address,
            secret,
            remember: form.remember,
        };
        self.send(Command::Device(command), cx);
    }

    pub(super) fn pairing_back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.connect.nearby || self.connect.help {
            self.connect.nearby = false;
            self.connect.help = false;
        } else {
            self.connect.adding = false;
            self.connect.password = pairing_input(true, w, cx);
        }
        w.blur(cx);
        w.dismiss_virtual_keyboard();
        cx.notify();
    }

    pub(super) fn pairing(
        &self,
        sidebar: bool,
        page: Page,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = theme::colors(cx);
        let form = &self.connect;
        let editing = form.address.focus_handle(cx).is_focused(w)
            || form.password.focus_handle(cx).is_focused(w);
        let waiting = self.devices.pairing.filter(|(_, p)| *p == Pairing::Waiting);
        let help = page == Page::PairingDetail && form.help;
        let show_nearby = page == Page::PairingDetail && form.nearby;
        let back = help || show_nearby || (!self.devices.outgoing.is_empty() && waiting.is_none());
        let nearby = form
            .browser
            .as_ref()
            .map(|b| b.nearby(&self.devices))
            .unwrap_or_default();
        let mut bar = row().flex_none().w_full().min_h(px(56.)).justify_between();
        if back {
            bar = bar.child(
                touch_button("pair-back", Variant::Ghost, cx)
                    .aria_label("Back")
                    .child(glyph(Glyph::ArrowLeft, 18.))
                    .child("Back")
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if sidebar {
                            this.pairing_back(w, cx)
                        } else {
                            this.back(w, cx)
                        }
                    })),
            );
        } else {
            bar = bar.child(page_title("Connect to a host"));
        }
        if editing {
            bar = bar.child(
                touch_button("pair-done", Variant::Ghost, cx)
                    .aria_label("Done")
                    .child("Done")
                    .on_click(|_, w, cx| {
                        w.blur(cx);
                        w.dismiss_virtual_keyboard();
                    }),
            );
        } else if !help && !show_nearby && waiting.is_none() {
            bar = bar.child(
                touch_button("pair-help", Variant::Ghost, cx)
                    .aria_label("Pairing help")
                    .child(glyph(Glyph::Info, 17.))
                    .child("Help")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.connect.help = true;
                        cx.notify();
                    })),
            );
        }
        let mut content = column()
            .w_full()
            .max_w(px(476.))
            .flex_none()
            .gap(px(16.))
            .when(!help, |v| v.mt_auto())
            .when(!help && !show_nearby, |v| v.mb_auto());
        if show_nearby {
            content = content.child(self.lan_devices(nearby, cx));
        } else if help {
            content = content.child(setup(cx));
        } else if let Some((request, _)) = waiting {
            content = content
                .items_center()
                .text_center()
                .child(glyph(Glyph::Hourglass, 26.).text_color(rgb(c.accent)))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(18.))
                        .child("Waiting for host approval"),
                )
                .child(form::secondary_label(
                    format!(
                        "Approve the request on {} to continue.",
                        form.address.read(cx).value().trim()
                    ),
                    cx,
                ))
                .child(
                    row().justify_center().child(
                        button("cancel", "Cancel", cx)
                            .px(px(22.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.send(Command::Device(Device::CancelPair { request }), cx);
                            })),
                    ),
                );
        } else {
            content = content
                .child(form::section(
                    if back {
                        "Connect to a host"
                    } else {
                        "Local network"
                    },
                    cx,
                ))
                .child(self.fields(w, cx))
                .when(!nearby.is_empty(), |page| {
                    let label = format!("{} {}", discovery::label(), nearby.len());
                    page.child(
                        touch_button("nearby", Variant::Default, cx)
                            .aria_label(label.clone())
                            .child(glyph(Glyph::Globe, 18.))
                            .child(div().flex_1().child(label))
                            .child(glyph(Glyph::ChevronRight, 16.))
                            .on_click(cx.listener(|this, _, w, cx| {
                                w.blur(cx);
                                w.dismiss_virtual_keyboard();
                                this.connect.nearby = true;
                                cx.notify();
                            })),
                    )
                });
        }
        column()
            .flex_1()
            .items_center()
            .child(
                row()
                    .w_full()
                    .max_w(px(516.))
                    .px(px(if sidebar { 16. } else { 20. }))
                    .flex_none()
                    .child(bar),
            )
            .child(
                column()
                    .id(if page == Page::PairingDetail {
                        "pairing-detail"
                    } else {
                        "pairing"
                    })
                    .flex_1()
                    .w_full()
                    .overflow_y_scroll()
                    .items_center()
                    .px(px(if sidebar { 16. } else { 20. }))
                    .pt(px(10.))
                    .pb(px(20.))
                    .child(content),
            )
    }

    fn lan_devices(&self, nearby: Vec<discovery::Hint>, cx: &Context<Self>) -> Div {
        let c = theme::colors(cx);
        let mut page = column()
            .gap(px(8.))
            .child(form::section(discovery::label(), cx));
        if nearby.is_empty() {
            return page.child(form::secondary_label(
                "No nearby hosts. Go back to enter an address.",
                cx,
            ));
        }
        for host in nearby {
            let address = host.address.to_string();
            page = page.child(
                touch_button(
                    SharedString::from(format!("host-{}", host.server.fingerprint())),
                    Variant::Ghost,
                    cx,
                )
                .aria_label(format!("{} · {address}", host.name))
                .py(px(10.))
                .gap(px(12.))
                .child(glyph(Glyph::Monitor, 19.))
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .child(div().text_color(rgb(c.text)).truncate().child(host.name))
                        .child(form::secondary_label(address.clone(), cx)),
                )
                .child(glyph(Glyph::ChevronRight, 16.))
                .on_click(cx.listener(move |this, _, w, cx| {
                    let form = &mut this.connect;
                    if form.address.read(cx).value().trim() != address {
                        form.password = pairing_input(true, w, cx);
                        form.remember = false;
                    }
                    form.address
                        .update(cx, |s, cx| s.set_value(address.clone(), w, cx));
                    form.nearby = false;
                    form.problem = None;
                    form.password.update(cx, |s, cx| s.focus(w, cx));
                    w.request_virtual_keyboard();
                    cx.notify();
                })),
            );
        }
        page
    }

    fn fields(&self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let form = &self.connect;
        let c = theme::colors(cx);
        let field = |label: &'static str, icon, state: &Entity<InputState>| {
            let focused = state.focus_handle(cx).is_focused(w);
            form::field(div().text_size(px(15.)).child(label))
                .gap(px(8.))
                .child(input::input(state, cx, |field| {
                    field.aria_label(label).large().min_h(px(44.)).prefix(
                        glyph(icon, 17.).text_color(rgb(if focused {
                            c.accent
                        } else {
                            c.text_secondary
                        })),
                    )
                }))
        };
        column()
            .flex_none()
            .gap(px(18.))
            .child(field("Host address", Glyph::Monitor, &form.address))
            .child(field(
                "Pairing code or password",
                Glyph::Asterisk,
                &form.password,
            ))
            .child(
                column()
                    .flex_none()
                    .child(
                        form::Toggle::new("remember", "Remember this host", form.remember)
                            .on_toggle(
                                w,
                                cx,
                                cx.listener(|this, _, _, cx| {
                                    this.connect.remember = !this.connect.remember;
                                    cx.notify();
                                }),
                            )
                            .min_h(px(44.))
                            .aria_selected(form.remember),
                    )
                    .child(
                        form::description(
                            if form.remember {
                                "Reconnect without a new code if the host allows it."
                            } else {
                                "Temporary access. Pair again after disconnecting."
                            },
                            cx,
                        )
                        .text_size(px(14.)),
                    ),
            )
            .child(
                column()
                    .flex_none()
                    .gap(px(10.))
                    .when_some(form.problem, |r, text| {
                        r.child(
                            div()
                                .min_w_0()
                                .text_size(px(14.))
                                .text_color(rgb(c.error))
                                .child(text),
                        )
                    })
                    .child(
                        touch_button("pair", Variant::Primary, cx)
                            .aria_label("Pair")
                            .w_full()
                            .min_h(px(48.))
                            .child(glyph(Glyph::Link, 17.))
                            .child("Pair")
                            .on_click(cx.listener(|this, _, w, cx| this.pair(w, cx))),
                    ),
            )
    }
}

fn setup(cx: &App) -> Div {
    let c = theme::colors(cx);
    let mut page = column()
        .gap(px(22.))
        .child(form::section("Connect to a host", cx));
    for (icon, label, body) in [
        (
            Glyph::Globe,
            "Use the same network",
            "Connect both devices to the same trusted local network.",
        ),
        (
            Glyph::MonitorUp,
            "Enable sharing",
            "In e Desktop, open Devices and choose Share this PC. Review the projects before you start sharing.",
        ),
        (
            Glyph::Link,
            "Enter the invitation",
            "Choose a LAN device or enter its address and port. Check the address, then enter the code or password shown on the computer.",
        ),
        (
            Glyph::CircleCheck,
            "Approve the request",
            "Tap Pair and approve this device on the computer. Then choose a project to mount.",
        ),
    ] {
        page = page.child(
            row()
                .items_start()
                .gap(px(12.))
                .child(glyph(icon, 19.).text_color(rgb(c.text_secondary)))
                .child(
                    column()
                        .flex_1()
                        .gap(px(5.))
                        .child(div().font_weight(FontWeight::MEDIUM).child(label))
                        .child(form::secondary_label(body, cx).text_size(px(15.))),
                ),
        );
    }
    page
}
