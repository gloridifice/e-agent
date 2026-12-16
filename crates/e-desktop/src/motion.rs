pub(crate) use e_desktop::components::motion::{SlidingHighlights, Transition};

impl yummy_gpui::motion::Blend for crate::layout::Rect {
    fn blend(self, end: Self, t: f32) -> Self {
        Self {
            x: self.x.blend(end.x, t),
            y: self.y.blend(end.y, t),
            w: self.w.blend(end.w, t),
            h: self.h.blend(end.h, t),
        }
    }
}
