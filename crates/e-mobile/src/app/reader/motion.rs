use super::*;
use e_native_ui::components::motion::entrance;
use std::time::{Duration, Instant};

type Reply = (Source, Entity<base::TextViewState>);

#[derive(Default)]
pub(super) struct Motion {
    live: bool,
    added: HashMap<usize, Instant>,
    queued: Option<(u64, Instant)>,
}

impl Motion {
    pub fn update(&mut self, tokens: std::ops::Range<usize>, previous: &Chat, chat: &Chat) {
        self.live = true;
        let now = Instant::now();
        self.added
            .retain(|_, t| now.duration_since(*t) < Duration::from_millis(250));
        self.added.extend(tokens.map(|token| (token, now)));
        if chat.controller
            && chat.queue.len() > previous.queue.len()
            && let Some(entry) = chat.queue.iter().rev().find(|entry| {
                entry.record.is_none() && !previous.queue.iter().any(|old| old.id == entry.id)
            })
        {
            self.queued = Some((entry.id, now));
        }
    }

    pub fn arrival(&self, token: usize, w: &Window, cx: &App) -> f32 {
        entrance(self.added.get(&token).copied(), 240., w, cx)
    }

    pub fn queue(&self, submission: u64, w: &Window, cx: &App) -> f32 {
        entrance(
            self.queued
                .filter(|(id, _)| *id == submission)
                .map(|(_, t)| t),
            180.,
            w,
            cx,
        )
    }

    pub fn reply(
        &self,
        token: usize,
        source: Source,
        prose: SharedString,
        w: &mut Window,
        cx: &mut App,
    ) -> base::TextView {
        w.with_global_id(("reply", token).into(), |id, w| {
            w.with_element_state(id, |previous: Option<Reply>, _| {
                if let Some((old, state)) = &previous
                    && *old == source
                {
                    return (base::TextView::new(state), (source, state.clone()));
                }
                let first = previous.is_none();
                let state = previous
                    .map(|(_, state)| state)
                    .unwrap_or_else(|| cx.new(|cx| base::TextViewState::markdown("", cx)));
                let animate =
                    self.live && !cx.reduce_motion() && (!first || self.added.contains_key(&token));
                state.update(cx, |state, cx| {
                    let mut motion = base::TextViewMotion::default();
                    if animate {
                        motion = motion
                            .with_stream_fade(Duration::from_millis(185))
                            .with_stream_fade_stagger(Duration::from_millis(14))
                            .with_stream_fade_easing(base::motion::Easing::EaseOut);
                    }
                    state.set_motion(motion);
                    // Initial text passed to set_text is a replacement, not a streamed append.
                    if first && animate {
                        state.push_str(&prose, cx);
                    } else {
                        state.set_text(&prose, cx);
                    }
                });
                (base::TextView::new(&state), (source, state))
            })
        })
    }
}
