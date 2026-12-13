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
            self.from.blend(self.to, 1. - (1. - t).powi(3))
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
