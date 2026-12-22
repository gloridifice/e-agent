use super::*;
use crate::motion::SlidingHighlights;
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

type Reply = (SharedString, Entity<base::TextViewState>);
type Replies = Rc<std::cell::RefCell<std::collections::VecDeque<(usize, Reply)>>>;

struct InkFade {
    index: usize,
    progress: crate::motion::Transition<f32>,
    amount: f32,
}

pub(crate) struct Reveal {
    replies: Replies,
    pub key: u64,
    pub(super) activity: SlidingHighlights<usize>,
    ink: Rc<std::cell::RefCell<Vec<InkFade>>>,
    live: bool,
    previous_token: usize,
}

impl Reveal {
    pub fn activity_layer(&self, cx: &App) -> impl IntoElement + use<> {
        const SELECTED_ALPHA: f32 = 0.32;
        let colors = crate::theme::colors(cx);
        self.activity.layer(
            rgb(colors.activity).opacity(SELECTED_ALPHA * 0.6),
            rgb(colors.panel).blend(rgb(colors.activity).opacity(SELECTED_ALPHA)),
            px(crate::theme::radius(cx).sm.into()),
        )
    }

    pub fn new(
        key: u64,
        selected: Option<usize>,
        history: bool,
        previous_token: usize,
        owners: &Index,
        window: &mut Window,
        cx: &App,
    ) -> Self {
        let activity =
            SlidingHighlights::new(("activity-highlights", key), selected, window).outset_y(px(2.));
        let hovered = activity.hovered();
        let ink = window.with_global_id(("activity-ink", key).into(), |id, window| {
            window.with_element_state(
                id,
                |state: Option<Rc<std::cell::RefCell<Vec<InkFade>>>>, window| {
                    let state = state.unwrap_or_default();
                    let mut fades = state.borrow_mut();
                    if let Some(index) = hovered
                        && !fades.iter().any(|f| f.index == index)
                    {
                        fades.push(InkFade {
                            index,
                            progress: crate::motion::Transition::new(0.),
                            amount: 0.,
                        });
                    }
                    fades.retain_mut(|f| {
                        let over = hovered == Some(f.index);
                        f.amount =
                            f.progress
                                .sample(f32::from(over), 150., !cx.reduce_motion(), window);
                        over || f.amount > 0.
                    });
                    drop(fades);
                    (state.clone(), state)
                },
            )
        });
        window.with_global_id(("visible-chat", key).into(), |id, window| {
            window.with_element_state(id, |previous: Option<Replies>, _| {
                let live = previous.is_some() && !history && !cx.reduce_motion();
                let replies = previous.unwrap_or_default();
                replies
                    .borrow_mut()
                    .retain(|(token, _)| owners.resolve(*token).is_some());
                (
                    Self {
                        key,
                        activity,
                        ink,
                        live,
                        previous_token,
                        replies: replies.clone(),
                    },
                    replies,
                )
            })
        })
    }

    pub(super) fn ink(&self, index: usize) -> f32 {
        self.ink
            .borrow()
            .iter()
            .find(|f| f.index == index)
            .map_or(0., |f| 0.5 * f.amount)
    }

    pub(super) fn reply(
        &self,
        index: usize,
        body: SharedString,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<base::TextViewState> {
        window.with_element_namespace(("reply-last", self.key), |window| {
            window.with_global_id(index.into(), |id, window| {
                window.with_element_state(id, |last: Option<Reply>, window| {
                    if let Some(reply) = &last
                        && reply.0 == body
                    {
                        return (reply.1.clone(), reply.clone());
                    }
                    let mut replies = self.replies.borrow_mut();
                    if let Some(pos) = replies.iter().position(|(i, _)| *i == index)
                        && let Some((_, reply)) = replies.remove(pos)
                        && last.is_none()
                        && reply.0 == body
                    {
                        replies.push_back((index, reply.clone()));
                        return (reply.1.clone(), reply);
                    }
                    let state = last
                        .as_ref()
                        .map(|(_, state)| state.clone())
                        .unwrap_or_else(|| {
                            window.with_element_namespace(("reply-stream", self.key), |window| {
                                window.use_keyed_state(index, cx, |_, cx| {
                                    base::TextViewState::markdown("", cx)
                                })
                            })
                        });
                    state.update(cx, |state, cx| {
                        let mut motion = base::TextViewMotion::default();
                        let animate = self.live && (last.is_some() || index >= self.previous_token);
                        if animate {
                            motion = motion.with_stream_fade(FADE).with_stream_fade_easing(
                                base::motion::Easing::Custom(Rc::new(opacity)),
                            );
                        }
                        state.set_motion(motion);
                        if animate && last.as_ref().is_none_or(|(s, _)| s.is_empty()) {
                            state.push_str(&body, cx);
                        } else {
                            state.set_text(&body, cx);
                        }
                    });
                    if body.len() <= 8192 {
                        if replies.len() >= 96 {
                            replies.pop_front();
                        }
                        replies.push_back((index, (body.clone(), state.clone())));
                    }
                    (state.clone(), (body, state))
                })
            })
        })
    }

    pub(super) fn tool_summary(
        &self,
        group: usize,
        latest: Option<usize>,
        label: ToolSummaryLabel,
        animate: bool,
        window: &mut Window,
        render: impl Fn(&ToolSummaryLabel) -> Div,
    ) -> Div {
        window.with_element_namespace(("tool-summary", self.key), |window| {
            window.with_global_id(group.into(), |id, window| {
                window.with_element_state(id, |previous: Option<ToolSummary>, window| {
                    let outgoing = previous.and_then(|previous| {
                        if !animate || !self.live {
                            None
                        } else if previous.latest == latest {
                            previous.outgoing
                        } else if previous.label != label
                            && latest.is_none_or(|latest| latest >= self.previous_token)
                        {
                            Some((previous.label, Instant::now()))
                        } else {
                            None
                        }
                    });
                    let view = crate::motion::slide_label(
                        &label,
                        outgoing.as_ref().map(|(old, at)| (old, *at)),
                        render,
                        window,
                    );
                    (
                        view,
                        ToolSummary {
                            latest,
                            label,
                            outgoing,
                        },
                    )
                })
            })
        })
    }

    pub(super) fn label(
        &self,
        id: (&'static str, usize),
        text: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) -> StyledText {
        let text = text.into();
        let state = window.with_element_namespace(("text-batches", self.key), |window| {
            window.use_keyed_state(id, cx, |_, _| Label::default())
        });
        state.update(cx, |label, cx| {
            let live = self.live && (label.previous.is_some() || id.1 >= self.previous_token);
            label.render(text, live, cx)
        })
    }
}

struct ToolSummary {
    latest: Option<usize>,
    label: ToolSummaryLabel,
    outgoing: Option<(ToolSummaryLabel, Instant)>,
}

#[derive(Default)]
struct Label {
    previous: Option<SharedString>,
    ranges: Vec<(Range<usize>, Instant)>,
    tick: Option<Task<()>>,
}

impl Label {
    fn render(&mut self, text: SharedString, live: bool, cx: &mut Context<Self>) -> StyledText {
        let now = Instant::now();
        if !live {
            self.ranges.clear();
        } else if self.previous.as_ref() != Some(&text) {
            let old = self.previous.as_deref().unwrap_or_default();
            if !text.starts_with(old) {
                self.ranges.clear();
            } else if text.len() > old.len() {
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
