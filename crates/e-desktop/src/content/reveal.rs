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

// Keep the previous worst-case source budget, shared by replies and nested tables.
const MAX_VIEWS: usize = 96;
const SOURCE_BUDGET: usize = 768 * 1024;

type Reply = (SharedString, Entity<base::TextViewState>);
type ViewKey = (usize, Option<usize>);

#[derive(Default)]
pub(super) struct Replies {
    entries: std::collections::VecDeque<(ViewKey, Reply)>,
    bytes: usize,
}

impl Replies {
    pub(super) fn view(
        &mut self,
        key: ViewKey,
        body: &SharedString,
        window: &mut Window,
        cx: &mut App,
        changed: impl FnOnce(&Entity<base::TextViewState>, Option<&SharedString>, &mut App),
    ) -> Entity<base::TextViewState> {
        let id = key
            .1
            .map_or_else(|| key.0.into(), |offset| ("table", offset).into());
        window.with_global_id(id, |id, w| {
            w.with_element_state(id, |last: Option<Reply>, _| {
                if let Some(reply) = &last
                    && reply.0 == *body
                {
                    return (reply.1.clone(), reply.clone());
                }
                let cached = self
                    .entries
                    .iter()
                    .position(|(k, _)| *k == key)
                    .and_then(|pos| self.entries.remove(pos));
                if let Some((_, reply)) = cached {
                    self.bytes -= reply.0.len();
                    if last.is_none() && reply.0 == *body {
                        self.retain(key, body, &reply.1);
                        return (reply.1.clone(), reply);
                    }
                }
                let state = last
                    .as_ref()
                    .map(|(_, state)| state.clone())
                    .unwrap_or_else(|| cx.new(|cx| base::TextViewState::markdown("", cx)));
                changed(&state, last.as_ref().map(|(text, _)| text), cx);
                self.retain(key, body, &state);
                (state.clone(), (body.clone(), state))
            })
        })
    }

    fn retain(&mut self, key: ViewKey, body: &SharedString, state: &Entity<base::TextViewState>) {
        if body.len() <= SOURCE_BUDGET {
            while self.entries.len() >= MAX_VIEWS || self.bytes + body.len() > SOURCE_BUDGET {
                let (_, (body, _)) = self.entries.pop_front().unwrap();
                self.bytes -= body.len();
            }
            self.bytes += body.len();
            self.entries.push_back((key, (body.clone(), state.clone())));
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ActivityKey {
    token: usize,
    header: bool,
}

impl ActivityKey {
    pub(super) fn item(token: usize) -> Self {
        Self {
            token,
            header: false,
        }
    }

    pub(super) fn step(token: usize) -> Self {
        Self {
            token,
            header: true,
        }
    }
}

struct InkFade {
    index: ActivityKey,
    progress: crate::motion::Transition<f32>,
    amount: f32,
}

pub(crate) struct Reveal {
    pub(super) replies: Entity<Replies>,
    pub key: u64,
    pub(super) activity: SlidingHighlights<ActivityKey>,
    ink: Rc<std::cell::RefCell<Vec<InkFade>>>,
    live: bool,
    previous_token: usize,
}

impl Reveal {
    pub(super) fn activity_style(cx: &App) -> (Rgba, Rgba, Pixels) {
        const SELECTED_ALPHA: f32 = 0.32;
        let colors = crate::theme::colors(cx);
        (
            rgb(colors.activity).opacity(SELECTED_ALPHA * 0.6),
            rgb(colors.panel).blend(rgb(colors.activity).opacity(SELECTED_ALPHA)),
            px(crate::theme::radius(cx).sm.into()),
        )
    }

    pub(super) fn activity_background(&self, index: ActivityKey, selected: bool, cx: &App) -> Rgba {
        let (hover, selection, _) = Self::activity_style(cx);
        let base = rgb(crate::theme::colors(cx).panel);
        if selected {
            selection
        } else if self.activity.hovered() == Some(index) {
            base.blend(hover)
        } else {
            base
        }
    }

    pub fn activity_layer(&self, cx: &App) -> impl IntoElement + use<> {
        let (hover, selection, radius) = Self::activity_style(cx);
        self.activity.layer(hover, selection, radius)
    }

    pub fn new(
        key: u64,
        chat: &crate::desktop::Chat,
        history: bool,
        previous_token: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let owners = &chat.transcript.index;
        let selected = chat.preview.selected.map(|token| {
            if let Some(at) = owners.resolve(token) {
                let rows = &chat.transcript.rows;
                let end = rows.partition_point(|row| row.items.start <= at);
                if let Some(row) = rows[..end].last()
                    && matches!(row.fold, Some(Fold::Step { .. }))
                    && row.items.contains(&at)
                    && chat.panels.active == crate::desktop::PanelTab::Preview
                    && !compact::hidden(&chat.transcript.items[at])
                {
                    return ActivityKey::step(owners.token(row.items.start));
                }
            }
            ActivityKey::item(token)
        });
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
            window.with_element_state(id, |previous: Option<Entity<Replies>>, _| {
                let live = previous.is_some() && !history && !cx.reduce_motion();
                let replies = previous.unwrap_or_else(|| cx.new(|_| Replies::default()));
                replies.update(cx, |cache, _| {
                    cache.entries.retain(|((token, _), (body, _))| {
                        if owners.resolve(*token).is_some() {
                            return true;
                        }
                        cache.bytes -= body.len();
                        false
                    });
                });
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

    pub(super) fn ink(&self, index: ActivityKey) -> f32 {
        self.ink
            .borrow()
            .iter()
            .find(|f| f.index == index)
            .map_or(0., |f| f.amount)
    }

    pub(super) fn reply(
        &self,
        index: usize,
        body: SharedString,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<base::TextViewState> {
        window.with_element_namespace(("reply-last", self.key), |window| {
            self.replies.update(cx, |cache, cx| {
                cache.view((index, None), &body, window, cx, |state, last, cx| {
                    state.update(cx, |state, cx| {
                        let mut motion = base::TextViewMotion::default();
                        let animate = self.live && (last.is_some() || index >= self.previous_token);
                        if animate {
                            motion = motion.with_stream_fade(FADE).with_stream_fade_easing(
                                base::motion::Easing::Custom(Rc::new(opacity)),
                            );
                        }
                        state.set_motion(motion);
                        if animate && last.is_none_or(|s| s.is_empty()) {
                            state.push_str(&body, cx);
                        } else {
                            state.set_text(&body, cx);
                        }
                    });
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
    ) -> activity::ActivityLabel {
        let text = text.into();
        let state = window.with_element_namespace(("text-batches", self.key), |window| {
            window.use_keyed_state(id, cx, |_, _| Label::default())
        });
        state.update(cx, |label, cx| {
            let live = self.live && (label.previous.is_some() || id.1 >= self.previous_token);
            let highlights = label.highlights(&text, live, cx);
            activity::ActivityLabel { text, highlights }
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
    fn highlights(
        &mut self,
        text: &SharedString,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let now = Instant::now();
        if !live {
            self.ranges.clear();
        } else if self.previous.as_ref() != Some(text) {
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
            return Vec::new();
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
        self.ranges
            .iter()
            .map(|(range, at)| {
                let progress = now.duration_since(*at).as_secs_f32() / FADE.as_secs_f32();
                (
                    range.clone(),
                    HighlightStyle {
                        fade_out: Some(1. - opacity(progress)),
                        ..Default::default()
                    },
                )
            })
            .collect()
    }
}
