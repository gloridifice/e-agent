use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Instant};

use yummy_gpui::kit::{component::h_flex, prelude::*, *};

use super::{ACTIVITY_PADDING, Glyph, activity_icon, glyph, indicator};
use crate::{theme::colors, typography::text as type_size};

const SECONDS: f32 = 0.225;

#[derive(Default)]
pub(crate) struct Motion {
    sources: Sources,
    active: HashMap<String, (Bounds<Pixels>, Instant)>,
}

type Sources = Rc<RefCell<HashMap<String, Bounds<Pixels>>>>;

#[derive(Clone, Default)]
pub(crate) struct Frame {
    sources: Sources,
    flights: HashMap<String, Flight>,
}

#[derive(Clone, Copy)]
pub(super) struct Flight {
    source: Bounds<Pixels>,
    progress: f32,
}

impl Motion {
    pub(crate) fn begin(&mut self, tasks: Vec<String>) {
        let now = Instant::now();
        let mut sources = self.sources.borrow_mut();
        for id in tasks {
            if let Some(bounds) = sources.remove(&id) {
                self.active.insert(id, (bounds, now));
            }
        }
    }

    pub(crate) fn cancel(&mut self) {
        self.active.clear();
        self.sources.borrow_mut().clear();
    }

    pub(crate) fn frame(&mut self, enabled: bool, w: &mut Window) -> Frame {
        if !enabled {
            self.cancel();
        }
        self.sources.borrow_mut().clear();
        let now = Instant::now();
        self.active
            .retain(|_, (_, start)| (now - *start).as_secs_f32() < SECONDS);
        if !self.active.is_empty() {
            w.request_animation_frame();
        }
        Frame {
            sources: self.sources.clone(),
            flights: self
                .active
                .iter()
                .map(|(id, (source, start))| {
                    (
                        id.clone(),
                        Flight {
                            source: *source,
                            progress: (now - *start).as_secs_f32() / SECONDS,
                        },
                    )
                })
                .collect(),
        }
    }
}

impl Frame {
    pub(crate) fn capture(&self, id: String) -> Canvas<()> {
        let sources = self.sources.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                if within(bounds, w.content_mask().bounds) {
                    sources.borrow_mut().insert(id, bounds);
                }
            },
        )
    }

    pub(crate) fn flying(&self, id: &str) -> bool {
        self.flights.contains_key(id)
    }

    pub(super) fn flight(&self, task: Option<&str>) -> Option<Flight> {
        self.flights.get(task?).copied()
    }
}

fn within(bounds: Bounds<Pixels>, clip: Bounds<Pixels>) -> bool {
    bounds.left() >= clip.left()
        && bounds.top() >= clip.top()
        && bounds.right() <= clip.right()
        && bounds.bottom() <= clip.bottom()
}

pub(crate) fn arrow(color: u32) -> Div {
    h_flex()
        .flex_none()
        .justify_center()
        .text_color(rgb(color))
        .child("↩︎")
}

#[derive(Clone, Copy)]
pub(crate) enum Marker {
    Agent,
    Command,
    Watch,
}

impl Marker {
    pub(crate) fn for_task(command: bool, watch: bool) -> Self {
        if watch {
            Self::Watch
        } else if command {
            Self::Command
        } else {
            Self::Agent
        }
    }
}

pub(crate) fn marker(source: Marker, color: u32, cx: &App) -> Div {
    let icon = match source {
        Marker::Agent => return arrow(color),
        Marker::Command => Glyph::Terminal,
        Marker::Watch => Glyph::Eye,
    };
    let palette = colors(cx);
    let badge = arrow(color).text_size(px(9.)).line_height(px(10.));
    let source = glyph(icon, 12.)
        .relative()
        .left(px(-1.5))
        .top(px(-3.5))
        .text_color(rgb(palette.text_muted));
    h_flex()
        .flex_none()
        .justify_center()
        .child(indicator::marker(source, Some((badge, rgb(palette.panel)))))
}

fn head(label: String, source: Marker, color: u32, cx: &App) -> Div {
    h_flex()
        .min_w_0()
        .text_size(type_size(12.))
        .child(activity_icon(marker(source, color, cx), cx))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(rgb(colors(cx).text))
                .child(label),
        )
}

impl Flight {
    pub(super) fn summary(self) -> f32 {
        ((self.progress - 0.55) / 0.45).clamp(0., 1.)
    }
}

pub(super) fn result_head(
    label: String,
    source: Marker,
    color: u32,
    flight: Option<Flight>,
    cx: &App,
) -> Div {
    let layout = head(label.clone(), source, color, cx);
    let Some(flight) = flight else { return layout };
    div().relative().min_w_0().child(layout.opacity(0.)).child(
        canvas(
            move |bounds, w, cx| {
                let clip = w.content_mask().bounds;
                let mut origin = bounds.origin;
                if within(flight.source, clip) && within(bounds, clip) {
                    let from = point(
                        flight.source.left() + px(ACTIVITY_PADDING),
                        flight.source.center().y - bounds.size.height * 0.5,
                    );
                    let progress = 1. - (1. - flight.progress).powi(2);
                    origin = from + (origin - from) * progress;
                }
                let mut header = head(label, source, color, cx).into_any_element();
                header.prepaint_as_root(origin, bounds.size.map(AvailableSpace::Definite), w, cx);
                header
            },
            |_, mut header, w, cx| header.paint(w, cx),
        )
        .absolute()
        .inset_0(),
    )
}
