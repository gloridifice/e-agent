use super::*;
use e_frontend::key_mapping::Action;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum PageTarget {
    Projects,
    Transcript(Key),
    Decision(Key, u64),
    Preview(Key, Option<usize>),
}

pub(crate) struct Paging {
    target: PageTarget,
    remaining: f32,
    last: Instant,
}

enum Viewport<'a> {
    Plain(&'a ScrollHandle),
    Virtual(&'a ListState),
}

impl Viewport<'_> {
    fn page(&self) -> f32 {
        let bounds = match self {
            Self::Plain(handle) => handle.bounds(),
            Self::Virtual(list) => list.viewport_bounds(),
        };
        f32::from(bounds.size.height) * 0.9
    }

    fn bounded(&self, distance: f32) -> f32 {
        let (top, max) = match self {
            Self::Plain(handle) => (-handle.offset().y, handle.max_offset().y),
            Self::Virtual(list) => {
                // Unmeasured rows above the viewport don't contribute to the range yet.
                if distance < 0. && list.logical_scroll_top().item_ix > 0 {
                    return distance;
                }
                (
                    -list.scroll_px_offset_for_scrollbar().y,
                    list.max_offset_for_scrollbar().y,
                )
            }
        };
        distance.clamp(-f32::from(top).max(0.), f32::from(max - top).max(0.))
    }

    fn jump(&self, end: bool) {
        match self {
            Self::Plain(handle) => {
                let mut offset = handle.offset();
                offset.y = if end { -handle.max_offset().y } else { px(0.) };
                handle.set_offset(offset);
            }
            Self::Virtual(list) if end => list.set_follow_mode(FollowMode::Tail),
            Self::Virtual(list) => list.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            }),
        }
    }

    fn scroll(&self, distance: f32) {
        match self {
            Self::Plain(handle) => {
                let mut offset = handle.offset();
                offset.y = (offset.y - px(distance)).clamp(-handle.max_offset().y, px(0.));
                handle.set_offset(offset);
            }
            Self::Virtual(list) => {
                if distance > 0.
                    && list.max_offset_for_scrollbar().y + list.scroll_px_offset_for_scrollbar().y
                        <= px(distance + 0.01)
                {
                    list.set_follow_mode(FollowMode::Tail);
                } else if distance < 0. && list.is_following_tail() {
                    // Tail is anchored at the end sentinel, not the first visible row.
                    list.scroll_by(px(distance) - list.viewport_bounds().size.height);
                } else {
                    list.scroll_by(px(distance));
                }
            }
        }
    }
}

impl Desktop {
    fn page_viewport(&self, target: PageTarget) -> Option<Viewport<'_>> {
        match target {
            PageTarget::Projects if self.current == 0 => {
                Some(Viewport::Plain(&self.project_scroll))
            }
            PageTarget::Decision(k, nonce) if k == self.current => {
                let session = &self.chats.get(&k)?.session;
                (session.decision.as_ref()?.0 == nonce)
                    .then_some(Viewport::Plain(&session.review_scroll))
            }
            PageTarget::Preview(k, selected) if k == self.current => {
                let chat = self.chats.get(&k)?;
                (chat.preview.selected == selected).then_some(Viewport::Plain(&chat.preview.detail))
            }
            PageTarget::Transcript(k) if k == self.current => {
                let chat = self.chats.get(&k)?;
                Some(
                    chat.viewport
                        .list
                        .as_ref()
                        .map_or(Viewport::Plain(&chat.viewport.scroll), Viewport::Virtual),
                )
            }
            _ => None,
        }
    }

    pub(super) fn navigate_page(&mut self, target: PageTarget, action: Action, cx: &mut Cx) {
        if let PageTarget::Transcript(k) = target
            && let Some(chat) = self.chats.get_mut(&k)
        {
            chat.show_scrollbar(k, cx);
            chat.viewport.manual_scroll = true;
            chat.viewport.deferred_wheel = px(0.);
            chat.viewport.scrolling_up = matches!(action, Action::MoveStart | Action::PageUp);
            chat.motion.flight = None;
            chat.motion.return_to_bottom = None;
        }
        let previous = self.paging.take();
        let Some(view) = self.page_viewport(target) else {
            return;
        };
        let step = match action {
            Action::MoveStart => return view.jump(false),
            Action::MoveEnd => return view.jump(true),
            Action::PageUp => -view.page(),
            _ => view.page(),
        };
        let pending = previous.filter(|p| p.target == target && p.remaining * step > 0.);
        let remaining = view.bounded(step + pending.as_ref().map_or(0., |p| p.remaining));
        if cx.reduce_motion() {
            view.scroll(step);
        } else if remaining == 0. {
            if step > 0. {
                view.jump(true);
            }
        } else {
            self.paging = Some(Paging {
                target,
                remaining,
                last: pending.map_or_else(|| cx.background_executor().now(), |p| p.last),
            });
        }
    }

    pub(super) fn tick_paging(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(mut motion) = self.paging.take() else {
            return;
        };
        let Some(view) = self.page_viewport(motion.target) else {
            return;
        };
        let now = cx.background_executor().now();
        let dt = now.duration_since(motion.last).as_secs_f32();
        let remaining = view.bounded(motion.remaining);
        if remaining == 0. || view.page() <= 0. {
            if motion.remaining > 0. {
                view.jump(true);
            }
            return;
        }
        // exp(-15 * 0.2) leaves about 5% of the distance after 200 ms.
        let mut rest = remaining * (-15. * dt).exp();
        if rest.abs() < 0.5 || cx.reduce_motion() {
            rest = 0.;
        }
        let mut delta = remaining - rest;
        if matches!(view, Viewport::Virtual(_)) {
            // Allow layout to measure another page before a large accumulated seek.
            delta = delta.max(-view.page());
        }
        view.scroll(delta);
        if delta < 0.
            && let PageTarget::Transcript(k) = motion.target
        {
            self.chats.get_mut(&k).unwrap().viewport.scrolling_up = true;
        }
        motion.remaining = remaining - delta;
        if motion.remaining != 0. {
            motion.last = now;
            self.paging = Some(motion);
            w.request_animation_frame();
        } else if let PageTarget::Transcript(k) = motion.target {
            self.chats.get_mut(&k).unwrap().show_scrollbar(k, cx);
        }
    }
}
