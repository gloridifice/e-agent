use super::*;
use crate::notifications::{FADE, Level, MAX_VISIBLE, Toast};

pub(super) fn severity(level: Level, cx: &App) -> (Glyph, u32, &'static str) {
    let colors = crate::theme::colors(cx);
    match level {
        Level::Info => (Glyph::Info, colors.link, tr("提示", "Info")),
        Level::Success => (Glyph::CircleCheck, colors.success, tr("成功", "Success")),
        Level::Warning => (Glyph::TriangleAlert, colors.warning, tr("警告", "Warning")),
        Level::Error => (Glyph::CircleAlert, colors.error, tr("错误", "Error")),
    }
}

impl Desktop {
    pub(super) fn toast_stack(
        &mut self,
        feedback_deadline: Option<Instant>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Div {
        let now = Instant::now();
        let size = w.viewport_size();
        let scale = (f32::from(w.rem_size()) / 16.).max(1.);
        let height = px(76. * scale);
        let gap = px(8.);
        let overlay = self.menu.is_some() || self.devices.open() || self.viewer.is_some();
        let compact_overlay = overlay && size.width < px(800.);
        let width = px(if compact_overlay { 300. } else { 372. } * scale).min(size.width - px(32.));
        // Keep the composer tools and send target reachable below the stack.
        let bottom = self.key_hint_height(w) + px(if overlay { 12. } else { 94. });
        let available = (size.height - bottom - px(54.)).max(px(0.));
        let slots = (f32::from(available + gap) / f32::from(height + gap)) as usize;
        let slots = if width < px(140.) {
            0
        } else {
            slots.min(if compact_overlay { 1 } else { MAX_VISIBLE })
        };
        self.toasts.advance(slots, now);
        let mut layer = div().absolute().inset_0();
        let animate = !cx.reduce_motion();
        if !animate {
            self.toasts.exits.clear();
        }
        let entries = self.toasts.visible();
        let len = entries.len();
        for exit in &self.toasts.exits {
            let t = progress(exit.since, now);
            w.request_animation_frame();
            layer = layer.child(
                toast_contents(&exit.toast, false, w, cx)
                    .absolute()
                    .left(size.width - width - px(16.))
                    .top(
                        size.height - bottom - height - (height + gap) * exit.position as f32
                            + px(4. * t),
                    )
                    .w(width)
                    .h(height)
                    .opacity(1. - t),
            );
        }
        for (i, toast) in entries.enumerate() {
            let t = if animate {
                progress(toast.shown.unwrap_or(now), now)
            } else {
                1.
            };
            if t < 1. {
                w.request_animation_frame();
            }
            let id = toast.id;
            layer = layer.child(
                toast_contents(toast, true, w, cx)
                    .absolute()
                    .left(size.width - width - px(16.))
                    .top(
                        size.height - bottom - height - (height + gap) * (len - 1 - i) as f32
                            + px(4. * (1. - t)),
                    )
                    .w(width)
                    .h(height)
                    .opacity(t)
                    .id(("toast", id))
                    .block_mouse_except_scroll()
                    .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
                    .on_hover(cx.listener(move |s, over: &bool, _, cx| {
                        if s.toasts.hover(id, *over, Instant::now()) {
                            cx.notify();
                        }
                    })),
            );
        }
        self.wake_notifications(
            self.toasts
                .deadline()
                .into_iter()
                .chain(feedback_deadline)
                .min(),
            cx,
        );
        layer
    }
}

fn progress(since: Instant, now: Instant) -> f32 {
    (now.saturating_duration_since(since).as_secs_f32() / FADE.as_secs_f32()).min(1.)
}

fn toast_contents(toast: &Toast, active: bool, w: &mut Window, cx: &Cx) -> Div {
    let colors = crate::theme::colors(cx);
    let (icon, tone, name) = severity(toast.notice.level, cx);
    let title = match &toast.label {
        Some(label) => format!("{name} · {label}"),
        None => name.to_owned(),
    };
    let end = toast
        .notice
        .text
        .char_indices()
        .nth(4096)
        .map_or(toast.notice.text.len(), |(i, _)| i);
    let text = toast.notice.text[..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let id = toast.id;
    let line = w.rem_size() * (17. / 16.);
    let icon_size = 16.;
    let gap = px(8.);
    let close = tr("关闭", "Close");
    let action = if active {
        ghost_button(w, cx, ("toast-close", id))
            .text_size(type_size(12.))
            .line_height(line)
            .child(close)
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_click(click(cx, move |s, _, _| {
                s.toasts.dismiss(id, Instant::now())
            }))
            .into_any_element()
    } else {
        div()
            .flex_none()
            .px(gap)
            .text_color(rgb(colors.text_secondary))
            .child(close)
            .into_any_element()
    };
    column()
        .pl(px(12.))
        .pr(px(6.))
        .pt(px(6.))
        .pb(px(8.))
        .rounded(px(crate::theme::radius(cx).lg.into()))
        .bg(mix(colors.surface, tone, 0.10))
        .inset_stroke(cx)
        .overflow_hidden()
        .child(
            row()
                .flex_none()
                .h(type_size(28.))
                .min_h(px(28.))
                .gap(gap)
                .text_size(type_size(12.))
                .line_height(line)
                .text_color(rgb(tone))
                .child(glyph(icon, icon_size))
                .child(
                    row()
                        .flex_1()
                        .min_w_0()
                        .gap(px(6.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(div().min_w_0().truncate().child(title))
                        .when(toast.count > 1, |row| {
                            row.child(
                                div()
                                    .flex_none()
                                    .rounded_full()
                                    .bg(rgb(tone).opacity(0.14))
                                    .px(px(6.))
                                    .text_size(type_size(11.))
                                    .line_height(type_size(16.))
                                    .child(format!("×{}", toast.count)),
                            )
                        }),
                )
                .child(action),
        )
        .child(
            div()
                .ml(px(icon_size) + gap)
                .mr(px(6.))
                .text_size(type_size(13.))
                .line_height(line)
                .whitespace_normal()
                .text_ellipsis()
                .line_clamp(2)
                .child(text),
        )
}
