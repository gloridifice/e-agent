use super::*;
use e_native_ui::components::motion::entrance;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Devices,
    Connect,
    PairingDetail,
    Catalog,
    History,
    Chat,
    Preview,
}

impl Page {
    fn parent(self, has_hosts: bool) -> Option<Self> {
        match self {
            Self::Devices => None,
            Self::Connect => has_hosts.then_some(Self::Devices),
            Self::PairingDetail => Some(Self::Connect),
            Self::Catalog => Some(Self::Devices),
            Self::Chat | Self::History => Some(Self::Catalog),
            Self::Preview => Some(Self::Chat),
        }
    }
}

#[derive(Default)]
pub(super) struct Navigation {
    page: Option<Page>,
    slide: Option<Slide>,
}

enum Slide {
    Drag(f32),
    Settle {
        from: f32,
        pop: bool,
        start: Instant,
    },
}

impl Slide {
    fn settle(from: f32, pop: bool) -> Self {
        Self::Settle {
            from,
            pop,
            start: Instant::now(),
        }
    }
}

impl Mobile {
    fn page(&self) -> Page {
        if self.reader.project.is_some() {
            self.reader.page()
        } else if self.connect.adding || self.devices.outgoing.is_empty() {
            self.connect.page()
        } else {
            Page::Devices
        }
    }

    fn render_page(&self, page: Page, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let c = theme::colors(cx);
        let content = match page {
            Page::Devices => self.device_list(false, cx),
            Page::Connect | Page::PairingDetail => self.pairing(false, page, w, cx),
            _ => self.workspace(page, w, cx),
        };
        column()
            .size_full()
            .bg(rgb(if page == Page::Devices {
                c.background
            } else {
                c.panel
            }))
            .child(content.id(("phone-page", page as usize)))
    }

    fn finish_back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.reader.project.is_some() {
            self.workspace_back(w, cx);
        } else {
            self.pairing_back(w, cx);
        }
    }

    pub(super) fn back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.navigation.page == Some(self.page())
            && !self.reader.sheet_open()
            && !cx.reduce_motion()
        {
            self.navigation.slide = Some(Slide::settle(0., true));
            cx.notify();
        } else {
            self.finish_back(w, cx);
        }
    }

    fn swipe(&mut self, event: &BackGestureEvent, _: &mut Window, cx: &mut Context<Self>) {
        use BackGesturePhase::*;
        let slide = &mut self.navigation.slide;
        match event.phase {
            Started => *slide = Some(Slide::Drag(0.)),
            _ if !matches!(slide, Some(Slide::Drag(_))) => return,
            Progressed => *slide = Some(Slide::Drag(event.progress)),
            Committed | Cancelled => {
                *slide = Some(Slide::settle(event.progress, event.phase == Committed))
            }
        }
        cx.notify();
    }

    pub(super) fn phone(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let page = self.page();
        let parent = page.parent(!self.devices.outgoing.is_empty());
        let nav = &mut self.navigation;
        if nav.page != Some(page) {
            nav.slide = (parent.is_some() && nav.page == parent).then(|| Slide::settle(1., false));
            nav.page = Some(page);
        }
        let can_back = self.expanded.is_none()
            && parent.is_some()
            && !self.reader.sheet_open()
            && !matches!(self.devices.pairing, Some((_, Pairing::Waiting)) if page == Page::Connect);
        if !can_back || !w.is_window_active() {
            nav.slide = None;
        }
        let offset = match nav.slide {
            None => 0.,
            Some(Slide::Drag(progress)) => {
                if cx.reduce_motion() {
                    0.
                } else {
                    progress
                }
            }
            Some(Slide::Settle { from, pop, start }) => {
                let distance = f32::from(pop) - from;
                let t = entrance(Some(start), 100. + 190. * distance.abs(), w, cx);
                if t >= 1. {
                    nav.slide = None;
                    if pop {
                        cx.defer_in(w, move |this, w, cx| {
                            if this.page() == page && !this.reader.sheet_open() {
                                this.finish_back(w, cx);
                            }
                        });
                    }
                }
                from + distance * t
            }
        };
        // The gesture owner stays fixed at the edge. Only its pages move.
        let mut stack = column().relative().flex_1().overflow_hidden();
        if offset > 0.
            && let Some(parent) = parent
        {
            stack = stack
                .child(
                    self.render_page(parent, w, cx)
                        .absolute()
                        .left(relative(-0.25 * (1. - offset))),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(rgb(0).opacity(0.2 * (1. - offset))),
                );
        }
        stack
            .child(
                self.render_page(page, w, cx)
                    .relative()
                    .left(relative(offset)),
            )
            .when(offset > 0., |v| {
                v.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_back_gesture(cx.listener(Self::swipe)),
                )
            })
            .when(can_back && offset == 0., |v| {
                v.on_back_gesture(cx.listener(Self::swipe))
            })
    }
}
