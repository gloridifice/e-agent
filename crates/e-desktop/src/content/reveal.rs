use super::*;
use std::{
    ops::Range,
    time::{Duration, Instant},
};

const FADE: Duration = Duration::from_millis(120);
const TICK: Duration = Duration::from_millis(33);

fn opacity(t: f32) -> f32 {
    // Other animations can repaint the window between text ticks.
    let steps = FADE.as_secs_f32() / TICK.as_secs_f32();
    let t = (t * steps).floor() / steps;
    1. - (1. - t).powi(2)
}

#[derive(Clone, Copy)]
pub(crate) struct Reveal {
    pub key: u64,
    live: bool,
}

impl Reveal {
    pub fn new(key: u64, history: bool, window: &mut Window, cx: &App) -> Self {
        let mounted = window.with_global_id(("visible-chat", key).into(), |id, window| {
            window.with_element_state(id, |previous: Option<()>, _| (previous.is_some(), ()))
        });
        Self {
            key,
            live: mounted && !history && !cx.reduce_motion(),
        }
    }

    pub(super) fn reply(
        self,
        index: usize,
        body: SharedString,
        window: &mut Window,
        cx: &mut App,
    ) -> base::TextView {
        let state = window.with_element_namespace(("reply-stream", self.key), |window| {
            window.use_keyed_state(index, cx, |_, cx| base::TextViewState::markdown("", cx))
        });
        window.with_element_namespace(("reply-last", self.key), |window| {
            window.with_global_id(index.into(), |id, window| {
                window.with_element_state(id, |last: Option<SharedString>, _| {
                    if last.as_ref() != Some(&body) {
                        state.update(cx, |state, cx| {
                            let mut motion = base::TextViewMotion::default();
                            if self.live {
                                motion = motion.with_stream_fade(FADE).with_stream_fade_easing(
                                    base::motion::Easing::Custom(Rc::new(opacity)),
                                );
                            }
                            state.set_motion(motion);
                            if self.live && last.as_ref().is_none_or(|s| s.is_empty()) {
                                state.push_str(&body, cx);
                            } else {
                                state.set_text(&body, cx);
                            }
                        });
                    }
                    ((), body)
                })
            })
        });
        base::TextView::new(&state)
    }

    pub(super) fn label(
        self,
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        fade_first: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> StyledText {
        let text = text.into();
        let state = window.with_element_namespace(("text-batches", self.key), |window| {
            window.use_keyed_state(id, cx, |_, _| Label::default())
        });
        state.update(cx, |label, cx| {
            label.render(text, self.live, fade_first, cx)
        })
    }
}

#[derive(Default)]
struct Label {
    previous: Option<SharedString>,
    ranges: Vec<(Range<usize>, Instant)>,
    tick: Option<Task<()>>,
}

impl Label {
    fn render(
        &mut self,
        text: SharedString,
        live: bool,
        fade_first: bool,
        cx: &mut Context<Self>,
    ) -> StyledText {
        let now = Instant::now();
        if !live {
            self.ranges.clear();
        } else if self.previous.as_ref() != Some(&text) {
            let old = self.previous.as_deref().unwrap_or_default();
            if !text.starts_with(old) {
                self.ranges.clear();
            } else if (fade_first || self.previous.is_some()) && text.len() > old.len() {
                self.ranges.push((old.len()..text.len(), now));
            }
        }
        self.previous = Some(text.clone());
        self.ranges.retain(|(_, at)| now.duration_since(*at) < FADE);
        if self.ranges.is_empty() {
            return StyledText::new(text);
        }
        if self.tick.is_none() {
            self.tick = Some(cx.spawn(async |view, cx| {
                cx.background_executor().timer(TICK).await;
                let _ = view.update(cx, |label, cx| {
                    label.tick = None;
                    cx.notify();
                });
            }));
        }
        StyledText::new(text).with_highlights(self.ranges.iter().map(|(range, at)| {
            let progress = now.duration_since(*at).as_secs_f32() / FADE.as_secs_f32();
            (
                range.clone(),
                HighlightStyle {
                    fade_out: Some(1. - opacity(progress)),
                    ..Default::default()
                },
            )
        }))
    }
}
