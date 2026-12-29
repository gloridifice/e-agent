use super::*;
use crate::{theme, typography::Typography};
use component::select::{SearchableVec, SelectEvent, SelectState};
use e_native_ui::components::form::{
    StepValue, StepperIds, description, field, setting_row, stepper,
};
use e_native_ui::components::input::searchable_select;

pub(crate) type FontPicker = e_native_ui::components::input::StringPicker;

#[derive(Clone, Copy)]
enum Setting {
    Regular,
    Mono,
    Global,
    Conversation,
    Preview,
    CodeBlock,
}

impl Setting {
    fn value(self, t: &mut Typography) -> &mut u16 {
        match self {
            Self::Regular => &mut t.regular_px,
            Self::Mono => &mut t.mono_px,
            Self::Global => &mut t.global,
            Self::Conversation => &mut t.conversation,
            Self::Preview => &mut t.preview,
            Self::CodeBlock => &mut t.code_block,
        }
    }
    fn step(self, delta: i16, t: &mut Typography) {
        let step = if matches!(self, Self::Regular | Self::Mono) {
            1
        } else {
            5
        };
        let value = self.value(t);
        *value = value.saturating_add_signed(step * delta);
    }
}

impl Desktop {
    pub(crate) fn font_pickers(
        fonts: Vec<String>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> [Entity<FontPicker>; 4] {
        [0, 1, 2, 3].map(|index| {
            let picker = cx.new(|cx| {
                let mut state = SelectState::new(SearchableVec::new(fonts.clone()), None, w, cx)
                    .searchable(true);
                let t = typography::current(cx);
                let value = [
                    Some(&t.regular),
                    Some(&t.mono),
                    t.regular_fallback.as_ref(),
                    t.mono_fallback.as_ref(),
                ][index]
                    .cloned();
                if let Some(value) = value {
                    state.set_selected_value(&value, w, cx);
                }
                state
            });
            cx.subscribe_in(&picker, w, move |s, _, event, w, cx| {
                let SelectEvent::Confirm(name) = event;
                let mut t = typography::current(cx).clone();
                match (index, name) {
                    (0, Some(value)) => t.regular.clone_from(value),
                    (1, Some(value)) => t.mono.clone_from(value),
                    (2, value) => t.regular_fallback.clone_from(value),
                    (3, value) => t.mono_fallback.clone_from(value),
                    _ => return,
                }
                s.set_typography(t, cx);
                w.focus(&s.focus, cx);
            })
            .detach();
            picker
        })
    }

    pub(super) fn zoom(&mut self, steps: i16, cx: &mut Cx) {
        let mut t = typography::current(cx).clone();
        if steps == 0 {
            t.global = 100;
        } else {
            Setting::Global.step(steps, &mut t);
        }
        self.set_typography(t, cx);
    }

    pub(crate) fn zoom_wheel(&mut self, event: &ScrollEvent, w: &mut Window, cx: &mut Cx) {
        let delta = match event.delta {
            ScrollDelta::Lines(p) => {
                if p.y == 0. {
                    return;
                } else {
                    p.y.signum()
                }
            }
            ScrollDelta::Pixels(p) => f32::from(p.y) / 60.,
        };
        w.prevent_default();
        cx.stop_propagation();
        if self.zoom_delta.signum() != delta.signum() {
            self.zoom_delta = 0.;
        }
        self.zoom_delta += delta;
        let steps = self.zoom_delta.trunc().clamp(-5., 5.) as i16;
        if steps != 0 {
            self.zoom_delta = self.zoom_delta.fract();
            self.zoom(steps, cx);
        }
    }

    pub(super) fn font_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let mut t = typography::current(cx).clone();
        let colors = theme::colors(cx);
        let mut fields = column().flex_none().gap(px(7.));
        let mut zoom = row().flex_wrap().gap_y(px(6.)).w_full().flex_none();
        let step_width = px(56.) + w.rem_size() * 3.75;
        let font_row = |label: Div, controls: Div| {
            if narrow {
                field(label).child(controls)
            } else {
                row()
                    .flex_none()
                    .gap(px(8.))
                    .child(label.w(type_size(140.)))
                    .child(controls.flex_1().min_w_0())
            }
        };
        for (id, (setting, label)) in [
            (Setting::Regular, tr("常规字体", "Regular font")),
            (Setting::Mono, tr("等宽字体", "Monospace")),
            (Setting::Global, tr("全局缩放", "Global zoom")),
            (Setting::Conversation, tr("会话缩放", "Conversation zoom")),
            (Setting::Preview, tr("预览缩放", "Preview zoom")),
            (Setting::CodeBlock, tr("代码块缩放", "Code block zoom")),
        ]
        .into_iter()
        .enumerate()
        {
            let unit = if id < 2 { " px" } else { "%" };
            let value = *setting.value(&mut t);
            let mut controls = if id < 2 {
                row().gap(px(8.)).flex_wrap()
            } else {
                setting_row(label)
            };
            if id < 2 {
                let picker = &self.fonts[id];
                let family = if id == 0 {
                    t.regular.clone()
                } else {
                    t.mono.clone()
                };
                let amount = effects::changed(("font-family", id), family, 140., w, cx);
                controls = controls.child(
                    div()
                        .flex_1()
                        .min_w(px(100.))
                        .opacity(0.65 + 0.35 * amount)
                        .child(searchable_select(
                            picker,
                            label,
                            tr("搜索字体", "Search fonts"),
                            cx,
                            |picker| picker,
                        )),
                );
            }
            let controls = controls.child(
                stepper(
                    StepperIds {
                        value: ("font-setting-value", id).into(),
                        decrease: ("decrease", id).into(),
                        increase: ("increase", id).into(),
                    },
                    label,
                    StepValue {
                        value,
                        unit,
                        range: if id < 2 {
                            Typography::FONT_SIZE
                        } else {
                            Typography::ZOOM
                        },
                    },
                    w,
                    cx,
                    |delta| {
                        click(cx, move |s, _, cx| {
                            let mut t = typography::current(cx).clone();
                            setting.step(delta, &mut t);
                            s.set_typography(t, cx);
                        })
                    },
                )
                .w(step_width),
            );
            if id >= 2 {
                zoom = zoom.child(
                    controls
                        .w(relative(if narrow { 1. } else { 0.5 }))
                        .when(!narrow && id % 2 == 0, |r| r.pr(px(18.)))
                        .when(!narrow && id % 2 == 1, |r| r.pl(px(18.))),
                );
            } else {
                fields = fields.child(font_row(div().child(label), controls));
                let fallback = if id == 0 {
                    tr("常规备用字体", "Regular fallback")
                } else {
                    tr("等宽备用字体", "Mono fallback")
                };
                let family = if id == 0 {
                    t.regular_fallback.clone()
                } else {
                    t.mono_fallback.clone()
                };
                let amount = effects::changed(("font-fallback", id), family, 140., w, cx);
                fields = fields.child(font_row(
                    description(fallback, cx),
                    div()
                        .when(!narrow, |r| r.pr(step_width + px(8.)))
                        .opacity(0.65 + 0.35 * amount)
                        .child(searchable_select(
                            &self.fonts[id + 2],
                            fallback,
                            tr("搜索字体", "Search fonts"),
                            cx,
                            |picker| {
                                picker
                                    .cleanable(true)
                                    .placeholder(tr("系统默认", "System default"))
                            },
                        )),
                ));
            }
        }
        let sample = || {
            column()
                .flex_none()
                .gap(px(6.))
                .px(px(12.))
                .py(px(8.))
                .bg(rgb(colors.background))
                .rounded(px(theme::radius(cx).sm.into()))
        };
        let preview = sample()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(18.))
            .child(
                div()
                    .text_size(type_size(15.))
                    .child(tr("Aa 字体预览", "Aa Preview")),
            )
            .child(
                div()
                    .font(mono_font(cx))
                    .text_size(mono(cx, 13.))
                    .text_color(rgb(colors.text_secondary))
                    .child("iIl1  0O  { }  中文"),
            );
        let pane = |icon, name| {
            sample()
                .flex_1()
                .min_w_0()
                .when(narrow, |d| d.flex_none().w_full())
                .child(
                    row()
                        .gap(px(6.))
                        .text_size(type_size(11.))
                        .text_color(rgb(colors.text_secondary))
                        .child(glyph(icon, 12.))
                        .child(name),
                )
        };
        let conversation = t.conversation as f32 / 100.;
        let chat = pane(Glyph::MessagesSquare, tr("会话", "Chat"))
            .child(div().text_size(type_size(15.) * conversation).child(tr(
                "先把关键词转成小写：",
                "Lowercase the search term first:",
            )))
            .child(
                div()
                    .font(mono_font(cx))
                    .text_size(typography::code_size(cx, 13.) * conversation)
                    .text_color(rgb(colors.accent))
                    .child("let term = query.to_lowercase();"),
            );
        let code = pane(
            Glyph::FileText,
            tr("预览 · search.rs", "Preview · search.rs"),
        )
        .child(
            div()
                .font(mono_font(cx))
                .text_size(mono(cx, 13.) * (t.preview as f32 / 100.))
                .child("title.to_lowercase()\n    .contains(term)"),
        );
        column()
            .flex_none()
            .gap(px(7.))
            .child(
                row().justify_end().child(
                    ghost_button(w, cx, "reset-fonts")
                        .child(glyph(Glyph::RotateCcw, 14.))
                        .child(tr("恢复默认字体和缩放", "Reset fonts and zoom"))
                        .on_click(click(cx, |s, w, cx| {
                            let t = Typography::default();
                            for (picker, value) in s.fonts.iter().zip([&t.regular, &t.mono]) {
                                picker.update(cx, |p, cx| p.set_selected_value(value, w, cx));
                            }
                            for picker in &s.fonts[2..] {
                                picker.update(cx, |p, cx| {
                                    p.set_selected_value(&String::new(), w, cx)
                                });
                            }
                            s.set_typography(t, cx);
                        })),
                ),
            )
            .child(fields)
            .child(preview)
            .child(zoom)
            .child(
                row()
                    .items_stretch()
                    .gap(px(8.))
                    .when(narrow, |r| r.flex_col())
                    .child(chat)
                    .child(code),
            )
    }
}
