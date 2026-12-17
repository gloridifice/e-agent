use super::*;
use e_desktop::components::action::{TOOL_HEIGHT, TOOL_INSET, composer_button};
use std::f32::consts::TAU;

#[derive(Clone)]
pub(in crate::ui) struct VoicePreview {
    started: Instant,
    seconds: u64,
    level: Option<f32>,
    processing: bool,
    pub(in crate::ui) label: SharedString,
}

impl VoicePreview {
    pub(super) fn new(demo: bool) -> Self {
        let label = if demo {
            tr("模拟听写", "Simulated dictation")
        } else {
            tr("正在开启麦克风…", "Starting microphone…")
        };
        Self {
            started: Instant::now(),
            seconds: 0,
            level: demo.then_some(0.),
            processing: false,
            label: label.into(),
        }
    }

    pub(in crate::ui) fn recording(&self) -> bool {
        !self.processing
    }

    pub(super) fn level(&mut self, level: f32) {
        if self.level.is_none() {
            self.label = tr("正在聆听…", "Listening…").into();
        }
        self.seconds = self.started.elapsed().as_secs();
        self.level = Some(level);
    }

    pub(super) fn partial(&mut self, text: String) {
        if !text.trim().is_empty() {
            self.label = text.into();
        }
    }

    pub(super) fn transcribing(&mut self) {
        self.processing = true;
        self.label = tr("正在识别…", "Transcribing…").into();
    }

    pub(super) fn refining(&mut self) {
        self.processing = true;
        self.label = tr("正在润色…", "Refining…").into();
    }

    pub(in crate::ui) fn strip(&self, k: Key, w: &mut Window, cx: &Cx) -> Div {
        let colors = crate::theme::colors(cx);
        let coral = rgb(colors.link_hover);
        let level = if self.processing {
            0.
        } else {
            self.level.unwrap_or_default()
        };
        let amplitude = effects::scalar(
            ("voice-level", k),
            (level - 0.02).max(0.).sqrt(),
            105.,
            w,
            cx,
        );
        let phase = if cx.reduce_motion() {
            0.
        } else {
            if amplitude > 0.01 {
                w.request_animation_frame();
            }
            self.started.elapsed().as_secs_f32() * TAU
        };
        let seconds = self.seconds;
        let inset = InputSize::default().input_px();
        row()
            .min_w_0()
            .pl(inset)
            .pr(px(TOOL_INSET) - inset)
            .gap(px(14.))
            .opacity(effects::entrance(Some(self.started), 150., w, cx))
            .child(
                div()
                    .flex_shrink_0()
                    .font(mono_font(cx))
                    .text_size(mono(cx, 12.))
                    .text_color(coral)
                    .child(format!("{:02}:{:02}", seconds / 60, seconds % 60)),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| paint_wave(bounds, amplitude, phase, coral, w),
                )
                .min_w_0()
                .flex_1()
                .h(px(TOOL_HEIGHT)),
            )
            .child(
                composer_button(w, cx, ("cancel-voice", k))
                    .flex_shrink_0()
                    .child(tr("取消", "Cancel"))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(click(cx, |s, _, _| s.cancel_voice())),
            )
    }
}

fn paint_wave(bounds: Bounds<Pixels>, amplitude: f32, phase: f32, coral: Rgba, w: &mut Window) {
    let width = f32::from(bounds.size.width);
    if width < 1. {
        return;
    }
    let steps = (width / 2.).ceil() as usize;
    let cycles = (width / 55.).clamp(3., 12.);
    let mut ribbon = PathBuilder::default();
    let mut wash = PathBuilder::default();
    let mut lower = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let u = i as f32 / steps as f32;
        let taper = (u * TAU * 0.5).sin().powi(2);
        let x = u * TAU * cycles;
        let wave = 0.64 * (x - phase).sin()
            + 0.24 * (1.55 * x + phase * 0.7).sin()
            + 0.12 * (0.48 * x - phase * 1.3).sin();
        let offset = wave * amplitude * (1.5 + 10. * taper);
        let half = 0.75 + taper * (0.6 + 1.7 * amplitude);
        let center = point(
            bounds.left() + px(u * width),
            bounds.center().y + px(offset),
        );
        let top = center - point(px(0.), px(half));
        if i == 0 {
            ribbon.move_to(top);
            wash.move_to(center);
        } else {
            ribbon.line_to(top);
            wash.line_to(center);
        }
        lower.push(center + point(px(0.), px(half)));
    }
    wash.line_to(bounds.bottom_right());
    wash.line_to(bounds.bottom_left());
    wash.close();
    if let Ok(path) = wash.build() {
        w.paint_path(
            path,
            linear_gradient(
                180.,
                linear_color_stop(coral.opacity(0.18), 0.),
                linear_color_stop(coral.opacity(0.), 1.),
            ),
        );
    }
    for p in lower.into_iter().rev() {
        ribbon.line_to(p);
    }
    ribbon.close();
    if let Ok(path) = ribbon.build() {
        w.paint_path(path, coral);
    }
}
