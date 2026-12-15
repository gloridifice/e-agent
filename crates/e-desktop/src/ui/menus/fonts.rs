use super::*;
use crate::{theme, typography::Typography};
use component::select::{SearchableVec, Select, SelectEvent, SelectState};

pub(crate) type FontPicker = SelectState<SearchableVec<String>>;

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
        let label_width = type_size(
            if narrow && self.language == crate::i18n::Language::Chinese {
                94.
            } else {
                140.
            },
        );
        let step_width = px(52.) + w.rem_size() * 3.75;
        let stack = narrow && w.rem_size() > px(20.);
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
            let t_value = effects::changed(("font-setting-value", id), value, 130., w, cx);
            let mut field = row()
                .gap(px(8.))
                .justify_between()
                .flex_none()
                .when(stack, |r| r.flex_wrap())
                .child(
                    div()
                        .when(id < 2, |r| r.w(label_width))
                        .min_w_0()
                        .child(label),
                );
            if id < 2 {
                let picker = &self.fonts[id];
                let family = if id == 0 {
                    t.regular.clone()
                } else {
                    t.mono.clone()
                };
                let amount = effects::changed(("font-family", id), family, 140., w, cx);
                field = field.child(
                    div()
                        .flex_1()
                        .min_w(px(100.))
                        .opacity(0.65 + 0.35 * amount)
                        .child(
                            Select::new(picker)
                                .accessibility_label(label)
                                .menu_width(px(320.))
                                .menu_max_h(px(280.))
                                .search_placeholder(tr("搜索字体", "Search fonts"))
                                .highlight_matches(true),
                        ),
                );
            }
            let adjust = |delta, w: &mut Window| {
                let (name, icon) = if delta < 0 {
                    ("decrease", Glyph::Minus)
                } else {
                    ("increase", Glyph::Plus)
                };
                button(w, cx, (name, id))
                    .px(px(6.))
                    .aria_label(format!("{label} {}", if delta < 0 { "−" } else { "+" }))
                    .child(glyph(icon, 14.))
                    .on_click(click(cx, move |s, _, cx| {
                        let mut t = typography::current(cx).clone();
                        setting.step(delta, &mut t);
                        s.set_typography(t, cx);
                    }))
            };
            let field = field.child(
                row()
                    .flex_none()
                    .w(step_width)
                    .justify_between()
                    .bg(rgb(colors.panel))
                    .rounded(px(theme::radius(cx).sm.into()))
                    .inset_stroke(cx)
                    .child(adjust(-1, w))
                    .child(
                        div()
                            .text_size(type_size(13.))
                            .text_center()
                            .opacity(0.65 + 0.35 * t_value)
                            .child(format!("{value}{unit}")),
                    )
                    .child(adjust(1, w)),
            );
            if id >= 2 {
                zoom = zoom.child(
                    field
                        .w(relative(if narrow { 1. } else { 0.5 }))
                        .when(!narrow && id % 2 == 0, |r| r.pr(px(18.)))
                        .when(!narrow && id % 2 == 1, |r| r.pl(px(18.))),
                );
            } else {
                fields = fields.child(field);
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
                fields = fields.child(
                    row()
                        .gap(px(8.))
                        .flex_none()
                        .when(!stack, |r| r.pr(step_width + px(8.)))
                        .child(
                            div()
                                .w(label_width)
                                .text_size(type_size(13.))
                                .text_color(rgb(colors.text_secondary))
                                .child(fallback),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .opacity(0.65 + 0.35 * amount)
                                .child(
                                    Select::new(&self.fonts[id + 2])
                                        .accessibility_label(fallback)
                                        .cleanable(true)
                                        .placeholder(tr("系统默认", "System default"))
                                        .menu_max_h(px(260.))
                                        .search_placeholder(tr("搜索字体", "Search fonts"))
                                        .highlight_matches(true),
                                ),
                        ),
                );
            }
        }
        let preview = row()
            .flex_wrap()
            .flex_none()
            .gap(px(18.))
            .px(px(12.))
            .py(px(8.))
            .bg(rgb(colors.panel))
            .rounded(px(theme::radius(cx).sm.into()))
            .inset_stroke(cx)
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
        column()
            .flex_none()
            .gap(px(7.))
            .child(
                settings::section(tr("字体", "Fonts"), cx).child(
                    button(w, cx, "reset-fonts")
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
            .child(settings::section(tr("缩放", "Zoom"), cx).mt(px(7.)))
            .child(zoom)
    }
}
