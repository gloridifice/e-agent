use super::*;
use crate::i18n::Language;

impl Desktop {
    pub(super) fn settings_modal(&self, w: &mut Window, cx: &Cx) -> Div {
        let colors = crate::theme::colors(cx);
        let radius = crate::theme::radius(cx);
        let pages = [tr("常规", "General"), tr("外观", "Appearance")];
        let mut nav = column()
            .w(relative(0.29))
            .h_full()
            .bg(rgb(colors.panel))
            .rounded_l(px(radius.xl.into()))
            .p(px(12.))
            .gap(px(5.))
            .child(
                div()
                    .p(px(10.))
                    .mb(px(12.))
                    .text_size(px(18.))
                    .child(tr("设置", "Settings")),
            );
        for (i, label) in pages.iter().enumerate() {
            nav = nav.child(
                button(w, cx, ("settings-page", i))
                    .h(px(34.))
                    .child(*label)
                    .when(i == self.menu_index, |b| {
                        b.bg(rgb(colors.activity)).text_color(rgb(colors.accent))
                    })
                    .on_click(click(cx, move |s, _, _| s.menu_index = i)),
            );
        }
        let mut body = column().flex_1().p(px(22.)).gap(px(18.)).child(
            row()
                .justify_between()
                .child(div().text_size(px(16.)).child(pages[self.menu_index]))
                .child(
                    tool(w, cx, "close-settings", Glyph::Close, tr("关闭", "Close"))
                        .on_click(click(cx, |s, w, cx| s.dismiss_menu(w, cx))),
                ),
        );
        if self.menu_index == 0 {
            let mut languages = row().gap(px(6.));
            for (lang, label) in [
                (Language::Chinese, "简体中文"),
                (Language::English, "English"),
            ] {
                languages = languages.child(
                    button(w, cx, label)
                        .h(px(32.))
                        .gap(px(8.))
                        .when(lang == self.language, |b| {
                            b.bg(rgb(colors.activity)).text_color(rgb(colors.accent))
                        })
                        .child(
                            div()
                                .size(px(14.))
                                .when(lang == self.language, |b| b.child(glyph(Glyph::Check, 14.))),
                        )
                        .child(label)
                        .on_click(click(cx, move |s, w, cx| s.change_language(lang, w, cx))),
                );
            }
            body = body
                .child(
                    column()
                        .gap(px(9.))
                        .child(tr("界面语言", "Display language"))
                        .child(languages)
                        .child(div().text_color(rgb(colors.text_secondary)).child(tr(
                            "仅影响桌面端，不改变终端语言。",
                            "Applies to the desktop only, not the terminal.",
                        ))),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(colors.text_muted))
                        .child(if self.demo {
                            tr(
                                "Ferra  ·  模拟数据，不连接 e-server",
                                "Ferra  ·  Demo, not connected to e-server",
                            )
                        } else {
                            tr(
                                "Ferra  ·  本地 e-server，与终端共用模型配置",
                                "Ferra  ·  Local e-server, model settings shared with the terminal",
                            )
                        }),
                );
        } else {
            let active = self.system_reduced || self.reduced;
            body = body
                .child(
                    row()
                        .justify_between()
                        .child(tr("减少动态效果", "Reduce motion"))
                        .child(
                            button(w, cx, "settings-motion")
                                .when(active, |b| {
                                    b.bg(rgb(colors.activity))
                                        .text_color(rgb(colors.accent))
                                        .child(glyph(Glyph::Check, 14.))
                                })
                                .child(if self.system_reduced {
                                    tr("系统", "System")
                                } else if active {
                                    tr("开启", "On")
                                } else {
                                    tr("关闭", "Off")
                                })
                                .when(!self.system_reduced, |b| {
                                    b.on_click(click(cx, |s, _, cx| {
                                        s.reduced = !s.reduced;
                                        cx.set_reduce_motion(s.reduced);
                                    }))
                                }),
                        ),
                )
                .child(
                    row().child(
                        button(w, cx, "settings-reset")
                            .bg(rgb(colors.panel))
                            .child(tr("恢复默认布局", "Reset layout"))
                            .on_click(click(cx, |s, w, cx| s.execute(Op::Reset, w, cx))),
                    ),
                );
        }
        let view = w.viewport_size();
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x00000080))
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, w, cx| {
                            cx.stop_propagation();
                            s.dismiss_menu(w, cx)
                        }),
                    ),
            )
            .child(
                row()
                    .w(px(620.).min(view.width - px(24.)))
                    .h(px(346.).min(view.height - px(24.)))
                    .rounded(px(radius.xl.into()))
                    .shadow_lg()
                    .overflow_hidden()
                    .bg(rgb(colors.surface))
                    .occlude()
                    .child(nav)
                    .child(body.h_full().id("settings-content").overflow_y_scroll()),
            )
    }
}
