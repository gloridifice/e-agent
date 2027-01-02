use crate::client::{self, Command, Update};
use e_client::{
    devices::{Pairing, VisitorCommand as Device, VisitorState},
    directory::{ServerId, WorkspaceKey},
};
use e_native_ui::{
    components::{
        action::{Variant, touch_button},
        column, form, input, row,
        scroll_edge::ScrollEdge,
    },
    theme, typography,
};
use tokio::sync::mpsc;
use yummy_gpui::kit::{component::input::InputState, prelude::FluentBuilder, *};

mod connect;
mod devices;
mod discovery;
mod navigation;
mod popover;
mod reader;
use navigation::{Navigation, Page};

fn sync_motion(cx: &mut App) {
    unsafe extern "C" {
        fn UIAccessibilityIsReduceMotionEnabled() -> bool;
    }
    cx.set_reduce_motion(unsafe { UIAccessibilityIsReduceMotionEnabled() });
}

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
    navigation: Navigation,
    tx: mpsc::Sender<Command>,
    devices: VisitorState,
    device_scroll: ScrollHandle,
    activity: e_client::activity::View,
    clock: Option<Task<()>>,
    message_clock: e_native_ui::content::activity::AnimationClock,
    connect: connect::Connect,
    expanded: Option<(ServerId, Point<Pixels>)>,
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
        sync_motion(cx);
        let (tx, mut updates) = client::start();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(update) = updates.recv().await {
                if this
                    .update_in(cx, |this, w, cx| {
                        match update {
                            Update::Devices(view) => {
                                this.connect.update(view.pairing, this.devices.pairing);
                                this.collapsed.retain(|id| {
                                    view.outgoing.iter().any(|host| &host.server == id)
                                });
                                if this.expanded.as_ref().is_some_and(|(id, _)| {
                                    !view.outgoing.iter().any(|host| &host.server == id)
                                }) {
                                    this.expanded = None;
                                }
                                this.reader.update_catalog(&view.projects);
                                this.devices = view;
                                this.finish_reconnect(w, cx);
                            }
                            Update::Activity(view) => this.activity = view,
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
                sync_motion(cx);
                this.reader.refresh_titles();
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
            navigation: Navigation::default(),
            tx,
            devices: VisitorState::default(),
            device_scroll: ScrollHandle::default(),
            activity: Default::default(),
            clock: None,
            message_clock: Default::default(),
            connect: connect::Connect::new(window, cx),
            expanded: None,
            collapsed: Default::default(),
            sidebar: reader::Sidebar::default(),
            notice: None,
        }
    }

    fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        self.try_send(command, cx);
    }

    fn try_send(&mut self, command: Command, cx: &mut Context<Self>) -> bool {
        let sent = self.tx.try_send(command).is_ok();
        self.notice = (!sent).then_some("Not sent. Client unavailable or busy.");
        cx.notify();
        sent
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
        self.message_clock.begin_frame(cx);
        let inset = w.insets().effective();
        let wide = w.viewport_size().width - inset.left - inset.right >= px(820.);
        if !w.is_window_active() || self.reader.page() == Page::Preview || cx.reduce_motion() {
            self.reader.stop_motion();
        }
        if wide {
            self.navigation = Navigation::default();
        }
        if w.is_window_active() && self.needs_clock(wide) {
            self.clock.get_or_insert_with(|| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(1))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.clock = None;
                        cx.notify();
                    });
                })
            });
        } else {
            self.clock = None;
        }
        let devices_page = self.reader.project.is_none()
            && !self.connect.adding
            && !self.devices.outgoing.is_empty();
        let pairing = (self.reader.project.is_none() || wide)
            && (self.connect.adding || self.devices.outgoing.is_empty())
            && !matches!(self.devices.pairing, Some((_, Pairing::Waiting)));
        self.connect.discover(pairing && w.is_window_active(), cx);
        let body = if !wide {
            self.phone(w, cx)
        } else if self.reader.project.is_none() {
            self.devices(false, w, cx)
        } else {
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
                .child(self.workspace(self.reader.page(), w, cx))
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
            .children(self.host_menu(w, cx))
    }
}
