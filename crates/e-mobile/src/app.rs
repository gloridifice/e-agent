use crate::client::{self, Command, Update};
use e_client::{
    devices::{Pairing, VisitorCommand as Device, VisitorState},
    directory::{ServerId, WorkspaceKey},
};
use e_native_ui::{
    components::{
        action::{Variant, touch_button},
        column, form, input, row,
    },
    theme, typography,
};
use tokio::sync::mpsc;
use yummy_gpui::kit::{component::input::InputState, prelude::FluentBuilder, *};

mod connect;
mod devices;
mod discovery;
mod reader;

fn localized(zh: &'static str, en: &'static str) -> &'static str {
    unsafe extern "C" {
        fn e_prefers_chinese() -> bool;
    }
    if unsafe { e_prefers_chinese() } {
        zh
    } else {
        en
    }
}

pub struct Mobile {
    reader: reader::Reader,
    tx: mpsc::Sender<Command>,
    devices: VisitorState,
    connect: connect::Connect,
    expanded: Option<ServerId>,
    collapsed: std::collections::HashSet<ServerId>,
    sidebar: reader::Sidebar,
    notice: Option<&'static str>,
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let label = label.into();
    touch_button(id, Variant::Default, cx)
        .aria_label(label.clone())
        .child(label)
}

impl Mobile {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, mut updates) = client::start();
        cx.spawn(async move |this, cx| {
            while let Some(update) = updates.recv().await {
                if this
                    .update(cx, |this, cx| {
                        match update {
                            Update::Devices(view) => {
                                this.connect.update(view.pairing, this.devices.pairing);
                                this.collapsed.retain(|id| {
                                    view.outgoing.iter().any(|host| &host.server == id)
                                });
                                if this.expanded.as_ref().is_some_and(|id| {
                                    !view.outgoing.iter().any(|host| &host.server == id)
                                }) {
                                    this.expanded = None;
                                }
                                this.reader.update_catalog(&view.projects);
                                this.devices = view;
                            }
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
                this.connect.discover(false, cx);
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
            connect: connect::Connect::new(window, cx),
            expanded: None,
            collapsed: Default::default(),
            sidebar: reader::Sidebar::default(),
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

    fn banner(&self, text: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        use e_native_ui::{Glyph, components::glyph};
        let c = theme::colors(cx);
        row()
            .flex_shrink_0()
            .pl(px(14.))
            .gap(px(10.))
            .border_b_1()
            .border_color(rgb(c.warning).opacity(0.25))
            .bg(rgb(c.warning).opacity(0.1))
            .text_color(rgb(c.warning))
            .child(glyph(Glyph::TriangleAlert, 18.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .py(px(10.))
                    .text_size(px(14.))
                    .child(text),
            )
            .child(
                row()
                    .id("dismiss-notice")
                    .role(Role::Button)
                    .aria_label("Dismiss")
                    .size(px(44.))
                    .justify_center()
                    .child(glyph(Glyph::Close, 18.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.notice = None;
                        cx.notify();
                    })),
            )
    }
}

impl Render for Mobile {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = theme::colors(cx);
        let inset = w.insets().effective();
        let wide = w.viewport_size().width - inset.left - inset.right >= px(820.);
        let devices_page = self.reader.project.is_none()
            && !self.connect.adding
            && !self.devices.outgoing.is_empty();
        let pairing = (self.reader.project.is_none() || wide)
            && (self.connect.adding || self.devices.outgoing.is_empty())
            && !matches!(self.devices.pairing, Some((_, Pairing::Waiting)));
        self.connect.discover(pairing && w.is_window_active(), cx);
        let reveal =
            e_native_ui::components::motion::changed("devices-reveal", devices_page, 200., w, cx);
        let body = if self.reader.project.is_none() {
            self.devices(false, w, cx).when(devices_page, |page| {
                page.relative().top(px(54. * (1. - reveal))).opacity(reveal)
            })
        } else if wide {
            row()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(
                    column()
                        .w(px(284.))
                        .flex_shrink_0()
                        .border_r_1()
                        .border_color(rgb(c.border).opacity(0.5))
                        .child(self.sidebar(w, cx)),
                )
                .child(self.workspace(w, cx))
        } else {
            self.workspace(w, cx)
        };
        column()
            .size_full()
            .font(typography::regular_font(cx))
            .text_size(px(16.))
            .bg(rgb(if devices_page { c.background } else { c.panel }))
            .text_color(rgb(c.text))
            .pt(inset.top)
            .pb(inset.bottom)
            .pl(inset.left)
            .pr(inset.right)
            .when_some(self.notice, |page, text| page.child(self.banner(text, cx)))
            .child(body)
    }
}
