mod highlights;
pub(crate) use highlights::SlidingHighlights;

use crate::layout::Rect;
use std::time::Instant;
use yummy_gpui::kit::Window;

pub trait Blend: Copy {
    fn blend(self, end: Self, t: f32) -> Self;
}
impl Blend for f32 {
    fn blend(self, end: Self, t: f32) -> Self {
        self + (end - self) * t
    }
}
impl Blend for Rect {
    fn blend(self, end: Self, t: f32) -> Self {
        Self {
            x: self.x.blend(end.x, t),
            y: self.y.blend(end.y, t),
            w: self.w.blend(end.w, t),
            h: self.h.blend(end.h, t),
        }
    }
}

/// A single clock drives both edges, including when a new target interrupts a slide.
pub struct SlidingFill {
    from: Rect,
    to: Rect,
    start: Instant,
}

impl SlidingFill {
    pub fn new(rect: Rect) -> Self {
        Self {
            from: rect,
            to: rect,
            start: Instant::now(),
        }
    }

    pub fn sample(&mut self, goal: Rect, animate: bool, window: &Window) -> Rect {
        if !animate {
            self.from = goal;
            self.to = goal;
            return goal;
        }
        if self.from == self.to && goal == self.to {
            return goal;
        }
        let now = Instant::now();
        let ms = (now - self.start).as_secs_f32() * 1000.;
        let a = self.from;
        let b = self.to;
        let dx = (b.x + b.w * 0.5) - (a.x + a.w * 0.5);
        let horizontal = (a.y - b.y).abs() < 0.5 && dx.abs() > 0.5;
        let duration = if horizontal { 250. } else { 150. };
        let current = if ms >= duration || a == b {
            self.from = b;
            b
        } else if horizontal {
            let leading = ease(ms / 200.);
            let trailing = ease((ms - 50.) / 200.);
            let (left, right) = if dx < 0. {
                (leading, trailing)
            } else {
                (trailing, leading)
            };
            let x = a.x.blend(b.x, left);
            Rect {
                x,
                w: (a.x + a.w).blend(b.x + b.w, right) - x,
                ..b
            }
        } else {
            a.blend(b, ease(ms / 150.))
        };
        if goal != self.to {
            self.from = current;
            self.to = goal;
            self.start = now;
        }
        if self.from != self.to {
            window.request_animation_frame();
        }
        current
    }
}

fn ease(t: f32) -> f32 {
    1. - (1. - t.clamp(0., 1.)).powi(3)
}

pub struct Transition<T> {
    from: T,
    to: T,
    start: Instant,
}
impl<T: Blend + PartialEq> Transition<T> {
    pub fn new(value: T) -> Self {
        Self {
            from: value,
            to: value,
            start: Instant::now(),
        }
    }
    pub fn sample(&mut self, goal: T, ms: f32, animate: bool, window: &mut Window) -> T {
        if !animate {
            self.from = goal;
            self.to = goal;
            return goal;
        }
        let t = (self.start.elapsed().as_secs_f32() * 1000. / ms).min(1.);
        let current = if t >= 1. {
            self.to
        } else {
            self.from.blend(self.to, ease(t))
        };
        if goal != self.to {
            self.from = current;
            self.to = goal;
            self.start = Instant::now();
        }
        if current != goal {
            window.request_animation_frame();
        }
        current
    }
}
