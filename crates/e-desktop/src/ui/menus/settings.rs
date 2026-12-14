use super::*;
mod shortcuts;
use crate::{i18n::Language, theme};

impl Desktop {
    pub(super) fn apply_paste_limit(&mut self, cx: &mut Cx) {
        let text = self.paste_limit.read(cx).value();
        match text.trim().parse::<usize>() {
            Ok(bytes) if i64::try_from(bytes).is_ok() => {
                self.dispatch(Command::PasteLimit(bytes));
            }
            _ => {
                self.error = Some(
                    tr(
                        "请输入有效的非负整数字节数",
                        "Enter a valid nonnegative byte count",
                    )
                    .into(),
                );
            }
        }
    }

    fn theme_picker(&self, w: &mut Window, cx: &Cx) -> Div {
        let colors = theme::colors(cx);
        let radius = theme::radius(cx);
        let mut choices = row().gap(px(10.));
        let stripe = |width, height, color| {
            div()
                .w(relative(width))
                .h(px(height))
                .rounded_full()
                .bg(rgb(color))
        };
        for preset in theme::Preset::ALL {
            let c = theme::palette(preset, cx);
            let selected = preset == theme::selected(cx);
            let sample = row()
                .w_full()
                .h(px(48.))
                .rounded(px(radius.sm.into()))
                .bg(rgb(c.background))
                .p(px(5.))
                .gap(px(4.))
                .child(
                    div()
                        .h_full()
                        .w(relative(0.23))
                        .rounded(px(radius.xs.into()))
                        .bg(rgb(c.panel)),
                )
                .child(
                    column()
                        .flex_1()
                        .h_full()
                        .rounded(px(radius.xs.into()))
                        .bg(rgb(c.panel))
                        .justify_center()
                        .px(px(7.))
                        .gap(px(5.))
                        .child(stripe(0.52, 4., c.accent))
                        .child(stripe(0.83, 3., c.text_secondary))
                        .child(stripe(0.68, 3., c.text_secondary)),
                );
            choices = choices.child(
                button(w, cx, preset.label())
                    .flex_1()
                    .min_w_0()
                    .flex_col()
                    .min_h(px(88.))
                    .p(px(6.))
                    .rounded(px(radius.md.into()))
                    .border_1()
                    .border_color(rgb(if selected {
                        colors.accent
                    } else {
                        colors.border
                    }))
                    .when(selected, |b| {
                        b.text_color(rgb(colors.accent))
                            .bg(rgb(colors.accent).opacity(0.07))
                    })
                    .child(sample)
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .px(px(3.))
                            .child(preset.label())
                            .when(selected, |r| r.child(glyph(Glyph::Check, 14.))),
                    )
                    .on_click(click(cx, move |s, _, cx| s.change_theme(preset, cx))),
            );
        }
        column()
            .flex_none()
            .gap(px(9.))
            .child(tr("主题", "Theme"))
            .child(choices)
    }

    pub(super) fn settings_modal(&self, w: &mut Window, cx: &Cx) -> Div {
        let colors = crate::theme::colors(cx);
        let radius = crate::theme::radius(cx);
        let page = if self.text_menu.is_some() {
            2
        } else {
            self.menu_index
        };
        let pages = [
            tr("常规", "General"),
            tr("外观", "Appearance"),
            tr("输入", "Input"),
            tr("键盘快捷键", "Keyboard Shortcuts"),
        ];
        let highlights = crate::motion::SlidingHighlights::new("settings-nav", Some(page), w);
        let mut nav = column()
            .relative()
            .w(relative(0.29))
            .h_full()
            .bg(rgb(colors.panel))
            .rounded_l(px(radius.xl.into()))
            .p(px(12.))
            .gap(px(5.))
            .child(highlights.layer(
                rgb(colors.hover).opacity(NAV_HOVER),
                rgb(colors.activity),
                px(radius.sm.into()),
            ))
            .child(
                div()
                    .p(px(10.))
                    .mb(px(12.))
                    .text_size(type_size(18.))
                    .child(tr("设置", "Settings")),
            );
        for (i, label) in pages.iter().enumerate() {
            let over = effects::fade(
                ("settings-hover", i),
                highlights.hovered() == Some(i),
                150.,
                w,
                cx,
            );
            let active = effects::fade(("settings-active", i), i == page, 150., w, cx);
            let ink = mix(colors.text_secondary, colors.text, over)
                .blend(rgb(colors.accent).opacity(active));
            nav = nav.child(
                highlights
                    .item(i, row().id(("settings-page", i)))
                    .cursor_pointer()
                    .flex_shrink_0()
                    .min_h(px(34.))
                    .px(px(8.))
                    .text_size(type_size(13.))
                    .line_height(relative(1.22))
                    .text_color(ink)
                    .child(*label)
                    .on_click(click(cx, move |s, w, cx| {
                        w.focus(&s.focus, cx);
                        s.shortcuts.capture = None;
                        s.menu_index = i;
                    })),
            );
        }
        let mut body = column().flex_1().p(px(22.)).gap(px(18.)).child(
            row()
                .justify_between()
                .child(div().text_size(type_size(16.)).child(pages[page]))
                .child(
                    tool(w, cx, "close-settings", Glyph::Close, tr("关闭", "Close"))
                        .on_click(click(cx, |s, w, cx| s.dismiss_menu(w, cx))),
                ),
        );
        if page == 0 {
            let service = if self.demo {
                tr(
                    "模拟数据，不连接 e-server",
                    "Demo, not connected to e-server",
                )
            } else {
                tr(
                    "本地 e-server，与终端共用模型配置",
                    "Local e-server, model settings shared with the terminal",
                )
            };
            let mut languages = row().gap(px(6.));
            for (lang, label) in [
                (Language::Chinese, "简体中文"),
                (Language::English, "English"),
            ] {
                languages = languages.child(
                    button(w, cx, label)
                        .min_h(px(32.))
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
                        .text_size(type_size(12.))
                        .text_color(rgb(colors.text_muted))
                        .child(format!("{}  ·  {service}", theme::selected(cx).label())),
                );
        } else if page == 1 {
            let active = self.system_reduced || self.reduced;
            body = body
                .child(self.theme_picker(w, cx))
                .child(self.font_settings(w, cx))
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
        } else if page == 3 {
            body = body.child(self.shortcut_editor(w, cx));
        } else {
            let current = if self.demo {
                tr("当前值（仅演示）", "Current (demo only)")
            } else {
                tr("当前值（与终端共用）", "Current (shared with terminal)")
            };
            let editor = Input::new(&self.paste_limit).context_menu(text_context(cx));
            body = body
                .child(column().gap(px(9.))
                    .child(tr("粘贴转文本文件阈值（字节）", "Text file paste threshold (bytes)"))
                    .child(row().gap(px(8.))
                        .child(div().w(px(200.)).child(editor))
                        .child(button(w, cx, "settings-paste-apply")
                            .bg(rgb(colors.panel))
                            .child(tr("应用", "Apply"))
                            .on_click(click(cx, |s, _, cx| s.apply_paste_limit(cx)))))
                    .child(div().text_color(rgb(colors.text_secondary)).child(tr(
                        "超过此 UTF-8 字节数的粘贴内容会保存为临时文本文件。0 表示关闭。",
                        "Pastes above this UTF-8 byte count become temporary text files. Set to 0 to disable.",
                    )))
                    .child(div().text_color(rgb(colors.text_secondary)).child(format!("{current}: {}", self.paste_file_bytes))))
                .child(row().justify_between()
                    .child(tr("显示图片缩略图（仅桌面端）", "Image thumbnails (desktop only)"))
                    .child(button(w, cx, "settings-thumbnails")
                        .when(self.thumbnails, |b| b.bg(rgb(colors.activity)).text_color(rgb(colors.accent)).child(glyph(Glyph::Check, 14.)))
                        .child(if self.thumbnails { tr("开启", "On") } else { tr("关闭", "Off") })
                        .on_click(click(cx, |s, _, _| s.thumbnails = !s.thumbnails))));
        }
        if page == 2
            && let Some(error) = &self.error
        {
            body = body.child(div().text_color(rgb(colors.error)).child(error.clone()));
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
                    .w(px(800.).min(view.width - px(24.)))
                    .h(px(660.).min(view.height - px(24.)))
                    .rounded(px(radius.xl.into()))
                    .shadow_lg()
                    .overflow_hidden()
                    .bg(rgb(colors.surface))
                    .occlude()
                    .child(nav)
                    .child(
                        body.h_full()
                            .id(("settings-content", page))
                            .when(page != 3, |v| v.overflow_y_scroll()),
                    ),
            )
    }
}
