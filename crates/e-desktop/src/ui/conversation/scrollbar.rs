use super::*;

impl Chat {
    pub(in crate::ui) fn show_scrollbar(&mut self, key: Key, cx: &mut Cx) {
        self.viewport.scrollbar_timer = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = view.update(cx, |s, cx| {
                if let Some(chat) = s.chats.get_mut(&key) {
                    chat.viewport.scrollbar_timer = None;
                    cx.notify();
                }
            });
        }));
    }
}

pub struct ThumbDrag {
    pub key: Key,
    list: Option<ListState>,
    start: Pixels,
    offset: Pixels,
    max: Pixels,
    travel: Pixels,
}

impl Drop for ThumbDrag {
    fn drop(&mut self) {
        if let Some(list) = &self.list {
            list.scrollbar_drag_ended();
        }
    }
}

impl ThumbDrag {
    pub(in crate::ui) fn update(&self, y: Pixels, desktop: &mut Desktop) {
        let Some(chat) = desktop.chats.get_mut(&self.key) else {
            return;
        };
        let offset =
            (self.offset + self.max * ((y - self.start) / self.travel)).clamp(px(0.), self.max);
        chat.viewport.scrolling_up = self.max - offset > px(chat.viewport.bottom_gap());
        let target = point(px(0.), -offset);
        if let Some(list) = &self.list {
            list.set_offset_from_scrollbar(target);
        } else {
            chat.viewport.scroll.set_offset(target);
        }
    }
}

pub(super) fn overlay(key: Key, chat: &Chat, held: bool, w: &mut Window, cx: &mut Cx) -> Div {
    let viewport = &chat.viewport;
    let (bounds, max) = if let Some(list) = &viewport.list {
        (list.viewport_bounds(), list.max_offset_for_scrollbar().y)
    } else {
        (viewport.scroll.bounds(), viewport.scroll.max_offset().y)
    };
    let height = bounds.size.height;
    let track = height - px(8.);
    if max <= px(0.) || track <= px(24.) {
        return div().absolute();
    }
    let length = (track * (height / (height + max))).max(px(24.));
    let travel = track - length;
    if travel <= px(0.) {
        return div().absolute();
    }
    let offset = (max - px(viewport.bottom_gap())).clamp(px(0.), max);
    let top = px(4.) + travel * (offset / max);
    let id = ElementId::from(("transcript-edge", key));
    let (over, change) = effects::hover_state(&id, w);
    let wide = over || held;
    let visible = wide || viewport.scrollbar_timer.is_some();
    let opacity = e_native_ui::components::motion::scalar_when(
        ("transcript-thumb", key),
        f32::from(visible),
        200.,
        !visible,
        w,
        cx,
    );
    let color = rgb(crate::theme::colors(cx).activity_detail).opacity(opacity * 0.65);
    let begin = cx.listener(move |s, event: &MouseDownEvent, w, cx| {
        s.finish_selection(w, cx);
        let Some(chat) = s.chats.get_mut(&key) else {
            return;
        };
        chat.motion.return_to_bottom = None;
        chat.viewport.deferred_wheel = px(0.);
        chat.motion.flight = None;
        let list = chat.viewport.list.clone();
        if let Some(list) = &list {
            list.scrollbar_drag_started();
        }
        s.drag = Some(Drag::Thumb(ThumbDrag {
            key,
            list,
            start: event.position.y,
            offset,
            max,
            travel,
        }));
        cx.stop_propagation();
        cx.notify();
    });
    let thumb = div()
        .absolute()
        .top(top)
        .h(length)
        .w_full()
        .flex()
        .justify_center()
        .on_mouse_down(MouseButton::Left, begin)
        .child(
            div()
                .rounded_full()
                .h_full()
                .w(px(if wide { 8. } else { 3. }))
                .bg(color),
        );
    div()
        .absolute()
        .right(px(12.))
        .bottom_0()
        .w(px(12.))
        .h(height)
        .child(
            div()
                .id(id)
                .relative()
                .size_full()
                .on_hover(change)
                .child(thumb),
        )
}
