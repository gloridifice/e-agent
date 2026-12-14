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

    pub(super) fn font_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        let mut t = typography::current(cx).clone();
        let colors = theme::colors(cx);
        let mut fields = column().flex_none().gap(px(9.));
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
            let mut field = row()
                .gap(px(8.))
                .justify_between()
                .flex_none()
                .child(div().min_w_0().truncate().child(label));
            if id < 2 {
                let picker = &self.fonts[id];
                field = field.child(
                    div().flex_1().min_w_0().child(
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
            fields = fields.child(
                field.child(
                    row()
                        .flex_none()
                        .bg(rgb(colors.panel))
                        .rounded(px(theme::radius(cx).sm.into()))
                        .child(adjust(-1, w))
                        .child(
                            div()
                                .min_w(type_size(56.))
                                .text_center()
                                .child(format!("{value}{unit}")),
                        )
                        .child(adjust(1, w)),
                ),
            );
            if id < 2 {
                let fallback = if id == 0 {
                    tr("常规备用字体", "Regular fallback")
                } else {
                    tr("等宽备用字体", "Mono fallback")
                };
                fields = fields.child(
                    row()
                        .gap(px(8.))
                        .flex_none()
                        .child(div().text_color(rgb(colors.text_secondary)).child(fallback))
                        .child(
                            div().flex_1().min_w_0().child(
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
        fields.child(
            row()
                .flex_wrap()
                .justify_between()
                .gap(px(5.))
                .child(
                    row()
                        .gap(px(12.))
                        .text_size(type_size(15.))
                        .child("Aa 字体")
                        .child(
                            div()
                                .font(mono_font(cx))
                                .text_size(mono(cx, 13.))
                                .child("iIl1 0O {} 中文"),
                        ),
                )
                .child(
                    button(w, cx, "reset-fonts")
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
    }
}
