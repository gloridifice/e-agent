use super::*;
use e_native_ui::theme::{Preset, palette};
use e_runtime::bot::{Profile, Tone};

mod drawing;
use drawing::Face;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mood {
    Idle,
    Think,
    Work,
    Wait,
    Done,
    Error,
    Sleep,
}

pub(crate) fn card(cx: &App) -> Div {
    div()
        .min_w_0()
        .raised(cx)
        .text_color(rgb(crate::theme::colors(cx).text))
}

pub(crate) fn avatar(
    profile: &Profile,
    mood: Mood,
    size: f32,
    _w: &mut Window,
    cx: &mut Cx,
) -> AnyElement {
    let colors = palette(Preset::Ferra, cx);
    let tint = match profile.tone {
        Tone::Accent => colors.accent,
        Tone::Rose => colors.rose,
        Tone::Success => colors.success,
        Tone::Warning => colors.warning,
        Tone::Error => colors.error,
        Tone::Link => colors.link_hover,
        Tone::Mist => colors.mist,
        Tone::Text => colors.text,
    };
    let shape = profile.shape;
    let id = format!("bot-face:{}:{size}:{shape:?}:{tint}", profile.id);
    canvas(
        |_, _, _| (),
        move |bounds, _, w, cx| {
            if !bounds.intersects(&w.content_mask().bounds) {
                return;
            }
            let mut face = Face::new(mood);
            if !cx.reduce_motion() && w.is_window_active() {
                w.with_global_id(id.into(), |id, w| {
                    w.with_element_state(id, |state: Option<Motion>, w| {
                        let mut motion = state.unwrap_or_else(|| Motion::new(mood));
                        motion.animate(&mut face, mood, bounds, w, cx);
                        ((), motion)
                    });
                });
            }
            face.paint(shape, tint, colors.panel, bounds, w);
        },
    )
    .flex_none()
    .size(px(size))
    .into_any_element()
}

struct Motion {
    mood: Mood,
    from: Face,
    previous: Face,
    start: Instant,
    wake: Option<(Instant, Task<()>)>,
}

impl Motion {
    fn new(mood: Mood) -> Self {
        Self {
            mood,
            from: Face::new(mood),
            previous: Face::new(mood),
            start: Instant::now(),
            wake: None,
        }
    }

    fn animate(
        &mut self,
        face: &mut Face,
        mood: Mood,
        bounds: Bounds<Pixels>,
        w: &mut Window,
        cx: &mut App,
    ) {
        if self.mood != mood {
            self.mood = mood;
            self.from = self.previous;
            self.start = Instant::now();
            self.wake = None;
        }
        let t = self.start.elapsed().as_secs_f32();
        let settling = if mood == Mood::Sleep { 0.85 } else { 0.42 };
        let progress = (t / settling).min(1.);
        face.blend(self.from, 1. - (1. - progress).powi(3));
        self.previous = *face;
        let mut moving = progress < 1.;
        let reach = match mood {
            Mood::Idle => 6.,
            Mood::Think => 2.,
            Mood::Work => 2.5,
            Mood::Wait => 4.,
            _ => 0.,
        };
        if reach > 0. {
            let delta = w.mouse_position() - bounds.center();
            let scale = reach / (delta.magnitude() as f32).max(92.);
            let x = f32::from(delta.x) * scale;
            let y = f32::from(delta.y) * scale;
            face.eyes[0] += x;
            face.eyes[1] += y * 0.8;
            face.mouth[0] += x * 0.7;
            face.mouth[1] += y * 0.5;
            let period = if mood == Mood::Work { 5.7 } else { 4.1 };
            let cycle = t % period;
            let blink = (cycle - period + 0.24) / 0.24;
            if blink > 0. {
                face.lids = 0.23
                    + 0.77
                        * ((blink - 0.33).abs() / if blink < 0.33 { 0.33 } else { 0.67 }).min(1.);
                moving = true;
            }
            let mut next = period - 0.24;
            if mood == Mood::Work {
                for (start, end, x) in [
                    (0., 0.34, -4.),
                    (0.74, 0.91, 0.),
                    (1.37, 1.54, 4.),
                    (2.22, 2.51, 0.),
                    (3.5, 3.7, -4.),
                    (3.93, 4.16, 4.),
                    (4.62, 4.79, -2.),
                    (5.19, 5.46, 0.),
                ] {
                    if cycle < start {
                        next = start;
                        break;
                    }
                    let f = ((cycle - start) / (end - start)).min(1.);
                    face.eyes[0] += (x - face.eyes[0]) * f;
                    if f < 1. {
                        moving = true;
                        break;
                    }
                }
            }
            if !moving
                && self
                    .wake
                    .as_ref()
                    .is_none_or(|(deadline, _)| *deadline <= Instant::now())
            {
                let delay = Duration::from_secs_f32((next - cycle).max(0.001));
                self.wake = Some((
                    Instant::now() + delay,
                    w.spawn(cx, async move |cx| {
                        cx.background_executor().timer(delay).await;
                        let _ = cx.update(|w, _| w.refresh());
                    }),
                ));
            }
        } else {
            let (duration, dx, dy) = match mood {
                Mood::Done => (0.58, 0., -9.),
                Mood::Error => (0.44, -4., 2.),
                Mood::Sleep => (1.5, 0., 2.),
                _ => unreachable!(),
            };
            if t < duration {
                let pulse = (std::f32::consts::PI * t / duration).sin();
                face.shift = [dx * (t * 21.).sin() * pulse, dy * pulse];
                moving = true;
            }
        }
        if moving {
            self.wake = None;
            w.request_animation_frame();
        }
    }
}
