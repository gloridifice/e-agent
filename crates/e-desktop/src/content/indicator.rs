use super::*;

use std::{
    cell::{Cell, RefCell},
    f32::consts::TAU,
    time::{Duration, Instant},
};

struct Wakeup {
    at: Instant,
    _task: Task<()>,
}

#[derive(Clone)]
pub(crate) struct AnimationClock {
    pub(super) now: Instant,
    epoch: Instant,
    reduced: bool,
    requested: Rc<Cell<bool>>,
    countdown: Rc<RefCell<Option<Wakeup>>>,
}

impl Default for AnimationClock {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            now,
            epoch: now,
            reduced: false,
            requested: Default::default(),
            countdown: Default::default(),
        }
    }
}

impl AnimationClock {
    pub fn begin_frame(&mut self, cx: &App) {
        self.now = Instant::now();
        self.reduced = cx.reduce_motion();
        self.requested.set(false);
        self.countdown.borrow_mut().take();
    }

    pub(super) fn moving(&self) -> bool {
        !self.reduced
    }

    pub(super) fn sweep_phase(&self) -> f32 {
        self.phase(self.epoch, Duration::from_millis(2500))
    }

    pub(super) fn phase(&self, start: Instant, period: Duration) -> f32 {
        if self.reduced {
            return 0.;
        }
        (self.now.saturating_duration_since(start).as_secs_f64() / period.as_secs_f64()).fract()
            as f32
    }

    pub(super) fn countdown(&self, row: Div, end: Instant) -> Div {
        let remaining = end.saturating_duration_since(self.now);
        if remaining.is_zero() {
            return row;
        }
        // The displayed time rounds up. Wake when it drops to the next whole second.
        let nanos = remaining.subsec_nanos();
        let at = self.now
            + if nanos == 0 {
                Duration::from_secs(1)
            } else {
                Duration::from_nanos(nanos.into())
            };
        self.wake_at(row, at)
    }

    pub(super) fn wake_after(&self, row: Div, after: Duration) -> Div {
        self.wake_at(row, self.now + after)
    }

    fn wake_at(&self, row: Div, at: Instant) -> Div {
        let countdown = self.countdown.clone();
        row.on_prepaint(move |bounds, w, cx| {
            if !bounds.intersects(&w.content_mask().bounds)
                || countdown
                    .borrow()
                    .as_ref()
                    .is_some_and(|wake| wake.at <= at)
            {
                return;
            }
            let task = w.spawn(cx, async move |cx| {
                cx.background_executor()
                    .timer(at.saturating_duration_since(Instant::now()))
                    .await;
                let _ = cx.update(|w, _| w.refresh());
            });
            countdown.replace(Some(Wakeup { at, _task: task }));
        })
    }

    // Measuring virtual rows must not schedule animation for offscreen content.
    pub(super) fn animate(&self, slot: Div) -> Div {
        let requested = self.requested.clone();
        slot.on_prepaint(move |bounds, w, _| {
            if bounds.intersects(&w.content_mask().bounds) && !requested.replace(true) {
                w.request_animation_frame();
            }
        })
    }
}

pub(super) trait MessageIndicator {
    fn render(&self, clock: &AnimationClock, cx: &App) -> AnyElement;
}

pub(super) struct Symbol(pub &'static str);

impl MessageIndicator for Symbol {
    fn render(&self, _: &AnimationClock, _: &App) -> AnyElement {
        div().text_center().child(self.0).into_any_element()
    }
}

pub(super) struct WorkingIndicator;

impl WorkingIndicator {
    fn spinner(clock: &AnimationClock, draw: impl FnOnce(f32) -> Div) -> Div {
        let angle = TAU * clock.phase(clock.epoch, Duration::from_millis(1257));
        draw(angle).when(clock.moving(), |icon| clock.animate(icon))
    }

    pub(super) fn badge(clock: &AnimationClock, cx: &App) -> Div {
        Self::spinner(clock, |angle| activity::spinner_at_size(angle, 8., cx))
    }
}

pub(super) fn marker(icon: Icon, badge: Option<(Div, Rgba)>) -> Div {
    h_flex()
        .justify_center()
        .relative()
        .flex_none()
        .size(px(14.))
        .child(icon)
        .when_some(badge, |icon, (badge, background)| {
            icon.child(
                badge
                    .absolute()
                    .right(px(-3.))
                    .bottom(px(-3.))
                    .size(px(10.))
                    .rounded_full()
                    .bg(background),
            )
        })
}

impl MessageIndicator for WorkingIndicator {
    fn render(&self, clock: &AnimationClock, cx: &App) -> AnyElement {
        Self::spinner(clock, |angle| activity::spinner(angle, cx)).into_any_element()
    }
}
