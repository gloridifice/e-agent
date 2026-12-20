use crate::client::{self, Command, Update};
use e_client::{
    devices::{Pairing, VisitorCommand as Device, VisitorState},
    directory::WorkspaceKey,
};
use e_native_ui::{
    components::{column, input, row},
    theme, typography,
};
use tokio::sync::mpsc;
use yummy_gpui::kit::{component::input::InputState, prelude::FluentBuilder, *};

mod reader;

pub struct Mobile {
    reader: reader::Reader,
    tx: mpsc::Sender<Command>,
    devices: VisitorState,
    address: Entity<InputState>,
    password: Entity<InputState>,
    remember: bool,
    request: u64,
    notice: Option<&'static str>,
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let label = label.into();
    let c = theme::colors(cx);
    row()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .min_h(px(44.))
        .min_w(px(44.))
        .px(px(12.))
        .rounded(px(12.))
        .bg(rgb(c.surface))
        .text_color(rgb(c.accent))
        .justify_center()
        .active(move |s| s.bg(rgb(c.active)))
        .child(label)
}

fn section(cx: &App) -> Div {
    column()
        .flex_shrink_0()
        .gap(px(10.))
        .p(px(16.))
        .rounded(px(18.))
        .bg(rgb(theme::colors(cx).panel))
}

impl Mobile {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, mut updates) = client::start();
        cx.spawn(async move |this, cx| {
            while let Some(update) = updates.recv().await {
                if this
                    .update(cx, |this, cx| {
                        match update {
                            Update::Devices(view) => this.devices = view,
                            Update::Error(error) => this.notice = Some(error),
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.observe_window_activation(window, |this, w, cx| {
            if w.is_window_active() {
                let _ = this.tx.try_send(Command::Refresh);
                this.reader.resume();
            } else {
                w.blur(cx);
                w.dismiss_virtual_keyboard();
            }
            cx.notify();
        })
        .detach();
        Self {
            reader: reader::Reader::new(window, cx),
            tx,
            devices: VisitorState::default(),
            address: cx.new(|cx| InputState::new(window, cx)),
            password: cx.new(|cx| InputState::new(window, cx).masked(true)),
            remember: false,
            request: 0,
            notice: None,
        }
    }

    fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        self.notice = self
            .tx
            .try_send(command)
            .err()
            .map(|_| "Not sent. Client unavailable or busy.");
        cx.notify();
    }

    fn pair(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Ok(address) = self
            .address
            .read(cx)
            .value()
            .trim()
            .parse::<std::net::SocketAddrV4>()
        else {
            self.notice = Some("Enter the LAN IPv4 address and port, e.g. 192.168.1.10:8443");
            cx.notify();
            return;
        };
        let secret = self.password.read(cx).value().to_string();
        if secret.is_empty() {
            self.notice = Some("Enter the host's code or password.");
            cx.notify();
            return;
        }
        w.blur(cx);
        self.password = cx.new(|cx| InputState::new(w, cx).masked(true));
        w.dismiss_virtual_keyboard();
        self.request += 1;
        self.send(
            Command::Device(Device::Pair {
                request: self.request,
                address,
                secret,
                remember: self.remember,
            }),
            cx,
        );
    }

    fn devices(&self, cx: &mut Context<Self>) -> Div {
        let c = theme::colors(cx);
        let mut page = column()
            .flex_1()
            .id("devices")
            .overflow_y_scroll()
            .p(px(16.))
            .gap(px(14.))
            .child(
                row()
                    .justify_between()
                    .child(div().text_size(px(26.)).child("Devices"))
                    .child(button("done", "Done", cx).on_click(|_, w, cx| {
                        w.blur(cx);
                        w.dismiss_virtual_keyboard();
                    })),
            );
        for (i, host) in self.devices.outgoing.iter().enumerate() {
            let server = host.server.clone();
            let active = host.connected || host.reconnecting;
            let status = if host.connected {
                "Online"
            } else if host.reconnecting {
                "Connecting…"
            } else {
                "Offline"
            };
            let mut card = section(cx)
                .child(host.name.clone())
                .child(format!("{} · {status}", host.address))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(c.text_secondary))
                        .child(host.server.fingerprint().to_string()),
                )
                .child(
                    row()
                        .gap(px(8.))
                        .when(active || host.trusted, |r| {
                            r.child(
                                button(
                                    ("link", i),
                                    if active { "Disconnect" } else { "Reconnect" },
                                    cx,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.send(
                                            Command::Device(if active {
                                                Device::Disconnect(server.clone())
                                            } else {
                                                Device::Retry(server.clone())
                                            }),
                                            cx,
                                        )
                                    },
                                )),
                            )
                        })
                        .when(!active, |r| {
                            let server = host.server.clone();
                            r.child(button(("forget", i), "Forget", cx).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.send(Command::Device(Device::Forget(server.clone())), cx)
                                },
                            )))
                        }),
                );
            for (j, project) in self
                .devices
                .projects
                .iter()
                .enumerate()
                .filter(|(_, p)| p.key.server == host.server)
            {
                let key = project.key.clone();
                card = card.child(
                    row()
                        .gap(px(6.))
                        .child(
                            div().flex_1().min_w_0().child(
                                if project.path.is_some() && host.connected {
                                    let project = project.clone();
                                    button(("browse", j), project.label.clone(), cx)
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            this.browse(project.clone(), w, cx)
                                        }))
                                        .into_any_element()
                                } else if host.connected
                                    && host
                                        .available
                                        .iter()
                                        .any(|workspace| workspace.id.0 == key.workspace)
                                {
                                    let mount = key.clone();
                                    button(
                                        ("remount", j),
                                        format!("Remount · {}", project.label),
                                        cx,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.send(
                                            Command::Device(Device::Attach(mount.clone())),
                                            cx,
                                        )
                                    }))
                                    .into_any_element()
                                } else {
                                    div()
                                        .child(format!("{} · Offline", project.label))
                                        .into_any_element()
                                },
                            ),
                        )
                        .child(button(("remove", j), "Remove", cx).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.send(Command::Device(Device::Remove(key.clone())), cx)
                            },
                        ))),
                );
            }
            for (j, workspace) in host.available.iter().enumerate() {
                let key = WorkspaceKey {
                    server: host.server.clone(),
                    workspace: workspace.id.0.clone(),
                };
                if !self.devices.projects.iter().any(|p| p.key == key) {
                    card = card.child(
                        button(
                            SharedString::from(format!("mount-{i}-{j}")),
                            format!("Mount · {}", workspace.name),
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.send(Command::Device(Device::Attach(key.clone())), cx)
                        })),
                    );
                }
            }
            page = page.child(card);
        }
        let mut connect = section(cx).child(div().text_size(px(20.)).child("Connect to a host"));
        if let Some((request, Pairing::Waiting)) = self.devices.pairing {
            connect = connect.child("Waiting for host approval…").child(
                button("cancel", "Cancel", cx).on_click(cx.listener(move |this, _, _, cx| {
                    this.send(Command::Device(Device::CancelPair { request }), cx)
                })),
            );
        } else {
            connect = connect
                .child("LAN address · IPv4:port")
                .child(input::input(&self.address, cx).h(px(44.)))
                .child("Pairing code or password")
                .child(input::input(&self.password, cx).h(px(44.)))
                .child(
                    row()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            button(
                                "remember",
                                if self.remember {
                                    "✓ Remember"
                                } else {
                                    "Temporary"
                                },
                                cx,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.remember = !this.remember;
                                cx.notify();
                            })),
                        )
                        .child(
                            button("pair", "Pair", cx)
                                .on_click(cx.listener(|this, _, w, cx| this.pair(w, cx))),
                        ),
                )
                .when(
                    matches!(
                        self.devices.pairing,
                        Some((_, Pairing::Failed | Pairing::Incompatible))
                    ),
                    |p| p.child("Pairing failed. Check host version and request a new code."),
                );
        }
        column().flex_1().child(page.child(connect))
    }
}

impl Render for Mobile {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = theme::colors(cx);
        let inset = w.insets().effective();
        column()
            .size_full()
            .font(typography::regular_font(cx))
            .text_size(px(16.))
            .bg(rgb(c.background))
            .text_color(rgb(c.text))
            .pt(inset.top)
            .pb(inset.bottom)
            .pl(inset.left)
            .pr(inset.right)
            .when_some(self.notice, |page, text| {
                page.child(div().p(px(12.)).text_color(rgb(c.warning)).child(text))
            })
            .child(if self.reader.project.is_none() {
                self.devices(cx)
            } else if w.viewport_size().width >= px(820.) {
                row()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(column().w(px(336.)).child(self.devices(cx)))
                    .child(self.workspace(w, cx))
            } else {
                self.workspace(w, cx)
            })
    }
}
