pub(crate) use e_native_ui::components::motion::{SlidingHighlights, Transition};
use std::time::Instant;
use yummy_gpui::kit::*;

pub(crate) fn slide_label<T>(
    label: &T,
    previous: Option<(&T, Instant)>,
    render: impl Fn(&T) -> Div,
    window: &Window,
) -> Div {
    if let Some((old, at)) = previous {
        let t = at.elapsed().as_secs_f32() / 0.24;
        if t < 1. {
            window.request_animation_frame();
            let p = t * t * (3. - 2. * t);
            return div()
                .relative()
                .overflow_hidden()
                .min_w_0()
                .child(render(label).relative().top(px(5. * (1. - p))).opacity(p))
                .child(
                    render(old)
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(-5. * p))
                        .opacity(1. - p),
                );
        }
    }
    render(label)
}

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
