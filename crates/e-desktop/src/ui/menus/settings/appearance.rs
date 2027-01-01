use super::*;

impl Desktop {
    pub(in crate::ui::menus) fn theme_picker(&self, w: &mut Window, cx: &Cx) -> Div {
        let colors = theme::colors(cx);
        let radius = theme::radius(cx);
        let mut choices = row().gap(px(12.)).flex_none();
        let stripe = |width, color| {
            div()
                .w(relative(width))
                .h(px(3.))
                .rounded_full()
                .bg(rgb(color))
        };
        for preset in theme::Preset::ALL {
            let c = theme::palette(preset, cx);
            let selected = preset == theme::selected(cx);
            let t = w.with_element_namespace("theme-selected", |w| {
                effects::fade(preset.label(), selected, 150., w, cx)
            });
            let sample = row()
                .w_full()
                .h(px(55.))
                .rounded(px(radius.sm.into()))
                .bg(rgb(c.background))
                .p(px(4.))
                .gap(px(3.))
                .child(
                    column()
                        .h_full()
                        .w(relative(0.24))
                        .rounded(px(radius.xs.into()))
                        .bg(rgb(c.panel))
                        .p(px(4.))
                        .gap(px(4.))
                        .child(stripe(0.56, c.accent))
                        .child(div().h(px(7.)).w_full().rounded(px(2.)).bg(rgb(c.active)))
                        .child(stripe(0.79, c.text_muted)),
                )
                .child(
                    column()
                        .flex_1()
                        .h_full()
                        .rounded(px(radius.xs.into()))
                        .bg(rgb(c.panel))
                        .p(px(5.))
                        .gap(px(4.))
                        .child(stripe(0.4, c.accent))
                        .child(stripe(0.76, c.text_secondary))
                        .child(stripe(0.56, c.text_muted))
                        .child(div().flex_1())
                        .child(
                            row()
                                .rounded(px(4.))
                                .bg(rgb(c.surface))
                                .h(px(11.))
                                .px(px(3.))
                                .justify_end()
                                .child(div().rounded_full().size(px(6.)).bg(rgb(c.accent))),
                        ),
                );
            choices = choices.child(
                ghost_button(w, cx, preset.label())
                    .flex_1()
                    .min_w_0()
                    .flex_col()
                    .gap(px(4.))
                    .p(px(5.))
                    .rounded(px(radius.md.into()))
                    .border_1()
                    .border_color(mix(colors.border, colors.accent, t))
                    .text_color(mix(colors.text, colors.accent, t))
                    .bg(rgb(colors.surface).blend(rgb(colors.accent).opacity(0.06 * t)))
                    .child(sample)
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .px(px(4.))
                            .child(div().min_w_0().truncate().child(preset.label()))
                            .child(
                                div()
                                    .size(px(14.))
                                    .opacity(t)
                                    .child(glyph(Glyph::Check, 14.)),
                            ),
                    )
                    .on_click(click(cx, move |s, _, cx| {
                        if s.setup.is_some() {
                            theme::apply(preset, cx);
                        } else {
                            s.change_theme(preset, cx);
                        }
                    })),
            );
        }
        column()
            .flex_none()
            .gap(px(7.))
            .when(self.setup.is_some(), |body| {
                body.child(e_native_ui::components::form::section(
                    tr("主题", "Theme"),
                    cx,
                ))
            })
            .child(choices)
    }
}
