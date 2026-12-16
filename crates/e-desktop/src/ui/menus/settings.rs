use super::*;
use crate::{i18n::Language, theme};
use e_desktop::components::{
    form::{
        ChoiceGroup, ChoiceIndicator, choice_button, description, dialog, dialog_backdrop,
        dialog_stroke, secondary_label, section, setting_row, toggle,
    },
    input::{input, textarea},
};
mod shortcuts;
mod voice;
pub(crate) use shortcuts::ShortcutMenu;

pub(super) const AGENTS: usize = 6;

pub(super) fn pages() -> [(Glyph, &'static str); 7] {
    [
        (Glyph::Settings, tr("常规", "General")),
        (Glyph::Palette, tr("外观", "Appearance")),
        (Glyph::TextCursor, tr("输入", "Input")),
        (Glyph::Keyboard, tr("键盘快捷键", "Keyboard Shortcuts")),
        (Glyph::Mic, tr("语音输入", "Voice Input")),
        (Glyph::Terminal, tr("终端", "Terminal")),
        (Glyph::PanelLeft, tr("Agent 管理", "Agents")),
    ]
}

impl Desktop {
    fn settings_size(&self, w: &Window) -> (Pixels, Pixels, Pixels, bool) {
        let view = w.viewport_size();
        let width = px(900.).min(view.width - px(24.)).max(px(0.));
        let height = px(700.)
            .min(view.height - self.key_hint_height(w) - px(24.))
            .max(px(0.));
        let compact = width < px(760.) || w.rem_size() > px(21.);
        let rail = if compact {
            px(58.)
        } else if self.language == Language::English {
            px(72.) + w.rem_size() * 9.
        } else {
            px(200.)
        };
        (width, height, rail, compact)
    }

    pub(in crate::ui) fn settings_exit(&self, page: usize, t: f32, w: &Window, cx: &App) -> Div {
        let (width, height, rail, compact) = self.settings_size(w);
        let colors = theme::colors(cx);
        let title = pages()[page].1;
        row()
            .absolute()
            .inset_0()
            .pb(self.key_hint_height(w))
            .justify_center()
            .child(dialog_backdrop(t).bottom(self.key_hint_height(w)))
            .child(
                dialog(width, height, t, cx)
                    .items_start()
                    .opacity(t)
                    .child(div().h_full().w(rail).flex_none().bg(rgb(colors.panel)))
                    .child(
                        div()
                            .px(px(if compact { 14. } else { 24. }))
                            .py(px(16.))
                            .text_size(type_size(18.))
                            .child(title),
                    )
                    .child(dialog_stroke(cx)),
            )
    }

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
                )
            }
        }
    }

    fn theme_picker(&self, w: &mut Window, cx: &Cx) -> Div {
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
                button(w, cx, preset.label())
                    .flex_1()
                    .min_w_0()
                    .flex_col()
                    .gap(px(4.))
                    .p(px(5.))
                    .rounded(px(radius.md.into()))
                    .border_1()
                    .border_color(mix(colors.border, colors.accent, t))
                    .text_color(mix(colors.text, colors.accent, t))
                    .bg(rgb(colors.accent).opacity(0.06 * t))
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
                    .on_click(click(cx, move |s, _, cx| s.change_theme(preset, cx))),
            );
        }
        column()
            .flex_none()
            .gap(px(7.))
            .child(section(tr("主题", "Theme"), cx))
            .child(choices)
    }

    fn agent_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        let colors = theme::colors(cx);
        let mut body = column().flex_none().gap(px(14.)).child(secondary_label(
            tr(
                "桌面端与终端共用。停用后不再自动检查模型，不影响已有会话。",
                "Shared with the terminal. Disabled agents skip model discovery. Existing conversations stay available.",
            ),
            cx,
        ));
        for id in BackendId::ALL {
            let enabled = self.models.iter().any(|route| route.backend == id);
            let label = match id {
                BackendId::Pi => "Pi",
                BackendId::Dsh => "DSH",
                BackendId::Codex => "Codex",
                BackendId::Antigravity => "Antigravity",
                _ => id.display_name(),
            };
            body = body.child(
                row()
                    .min_h(px(32.))
                    .gap(px(10.))
                    .child(
                        agent_mark(id)
                            .size(type_size(16.))
                            .text_color(rgb(colors.text_secondary)),
                    )
                    .child(div().flex_1().child(label))
                    .child(toggle(id.name(), label, enabled, w, cx).on_click(click(
                        cx,
                        move |s, _, _| {
                            s.dispatch(Command::SetAgent(id, !enabled));
                        },
                    ))),
            );
        }
        body
    }

    fn appearance(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let hints = tr("显示快捷键提示栏", "Show keyboard shortcut hints");
        let rotate = tr("旋转附件卡片", "Rotate attachment cards");
        let align = tr("水平对齐附件编号", "Align attachment badges");
        let label = tr("减少动态效果", "Reduce motion");
        let motion = toggle(
            "settings-motion",
            label,
            self.system_reduced || self.reduced,
            w,
            cx,
        )
        .when(self.system_reduced, |b| b.cursor_default().opacity(0.6))
        .when(!self.system_reduced, |b| {
            b.on_click(click(cx, |s, _, cx| {
                s.reduced = !s.reduced;
                cx.set_reduce_motion(s.reduced);
            }))
        });
        column()
            .flex_none()
            .gap(px(14.))
            .child(self.theme_picker(w, cx))
            .child(
                setting_row(hints).min_h(px(28.)).child(
                    toggle("settings-key-hints", hints, self.show_key_hints, w, cx)
                        .on_click(click(cx, |s, _, _| s.show_key_hints = !s.show_key_hints)),
                ),
            )
            .child(self.font_settings(narrow, w, cx))
            .child(
                column()
                    .flex_none()
                    .gap(px(6.))
                    .child(section(tr("附件", "Attachments"), cx))
                    .child(
                        setting_row(rotate).min_h(px(28.)).child(
                            toggle(
                                "settings-rotate-attachments",
                                rotate,
                                self.attachment_style.rotate_attachments,
                                w,
                                cx,
                            )
                            .on_click(click(cx, |s, _, _| {
                                s.attachment_style.rotate_attachments =
                                    !s.attachment_style.rotate_attachments;
                            })),
                        ),
                    )
                    .child(
                        setting_row(align).min_h(px(28.)).child(
                            toggle(
                                "settings-align-badges",
                                align,
                                self.attachment_style.align_attachment_badges,
                                w,
                                cx,
                            )
                            .on_click(click(cx, |s, _, _| {
                                s.attachment_style.align_attachment_badges =
                                    !s.attachment_style.align_attachment_badges;
                            })),
                        ),
                    ),
            )
            .child(
                column()
                    .flex_none()
                    .gap(px(6.))
                    .child(section(tr("其他", "Other"), cx))
                    .child(
                        setting_row(label).min_h(px(28.)).child(
                            row()
                                .gap(px(8.))
                                .when(self.system_reduced, |r| {
                                    r.text_color(rgb(c.text_secondary))
                                        .child(tr("跟随系统", "System"))
                                })
                                .child(motion),
                        ),
                    )
                    .child(
                        setting_row(tr("工作区布局", "Workspace layout")).child(
                            button(w, cx, "settings-reset")
                                .child(glyph(Glyph::RotateCcw, 14.))
                                .child(tr("恢复默认布局", "Reset layout"))
                                .on_click(click(cx, |s, w, cx| s.execute(Op::Reset, w, cx))),
                        ),
                    ),
            )
    }

    fn general_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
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
        let choices = ChoiceGroup::new(
            "settings-languages",
            Some(usize::from(self.language == Language::English)),
            w,
        );
        let mut languages = choices.container(row().flex_wrap().gap(px(6.)), cx);
        for (lang, label) in [
            (Language::Chinese, "简体中文"),
            (Language::English, "English"),
        ] {
            languages = languages.child(
                choices
                    .item(
                        usize::from(lang == Language::English),
                        row().id(label).min_h(px(32.)).px(px(8.)).gap(px(8.)),
                        label,
                        ChoiceIndicator::Check,
                        cx,
                    )
                    .on_click(click(cx, move |s, w, cx| s.change_language(lang, w, cx))),
            );
        }
        column()
            .flex_none()
            .gap(px(10.))
            .child(section(tr("界面语言", "Display language"), cx))
            .child(languages)
            .child(description(
                tr(
                    "仅影响桌面端，不改变终端语言。",
                    "Applies to the desktop only, not the terminal.",
                ),
                cx,
            ))
            .child(section(tr("临时会话目录", "Temporary session directory"), cx).mt(px(10.)))
            .child(description(
                self.temporary_root
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| {
                        tr(
                            "默认：e 缓存目录 / temporary-sessions",
                            "Default: e cache / temporary-sessions",
                        )
                        .into()
                    }),
                cx,
            ))
            .child(
                row()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        button(w, cx, "choose-temporary")
                            .bg(rgb(c.panel))
                            .child(tr("选择目录", "Choose directory"))
                            .on_click(click(cx, |_, w, cx| {
                                let pick = cx.prompt_for_paths(PathPromptOptions {
                                    files: false,
                                    directories: true,
                                    multiple: false,
                                    prompt: Some(
                                        tr("临时会话目录", "Temporary session directory").into(),
                                    ),
                                });
                                cx.spawn_in(w, async move |view, cx| {
                                    let Ok(result) = pick.await else { return };
                                    let _ = view.update_in(cx, |s, _, cx| {
                                        match result {
                                            Ok(Some(paths)) => {
                                                if let Some(path) = paths.into_iter().next() {
                                                    s.temporary_root = Some(path);
                                                }
                                            }
                                            Err(e) => s.error = Some(e.to_string()),
                                            _ => {}
                                        }
                                        cx.notify();
                                    });
                                })
                                .detach();
                            })),
                    )
                    .child(
                        button(w, cx, "reset-temporary")
                            .child(tr("恢复默认", "Restore default"))
                            .on_click(click(cx, |s, _, _| s.temporary_root = None)),
                    ),
            )
            .child(description(
                tr(
                    "仅影响以后新建的临时会话。",
                    "Applies only to new temporary sessions.",
                ),
                cx,
            ))
            .child(section(tr("服务", "Service"), cx).mt(px(10.)))
            .child(service)
    }

    fn input_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let current = if self.demo {
            tr("当前值（仅演示）", "Current (demo only)")
        } else {
            tr("当前值（与终端共用）", "Current (shared with terminal)")
        };
        let label = tr(
            "显示图片缩略图（仅桌面端）",
            "Image thumbnails (desktop only)",
        );
        let threshold = tr("转为文本文件的阈值（字节）", "Text file threshold (bytes)");
        let help = tr(
            "超过此 UTF-8 字节数的粘贴内容会保存为临时文本文件。0 表示关闭。",
            "Pastes above this UTF-8 byte count become temporary text files. Set to 0 to disable.",
        );
        column()
            .flex_none()
            .gap(px(10.))
            .child(section(tr("粘贴", "Paste"), cx))
            .child(
                setting_row(threshold).flex_wrap().gap(px(8.)).child(
                    row()
                        .gap(px(8.))
                        .child(
                            div()
                                .w(px(140.))
                                .child(input(&self.paste_limit).context_menu(text_context(cx))),
                        )
                        .child(
                            button(w, cx, "settings-paste-apply")
                                .bg(rgb(c.panel))
                                .child(tr("应用", "Apply"))
                                .on_click(click(cx, |s, _, cx| s.apply_paste_limit(cx))),
                        ),
                ),
            )
            .child(
                column()
                    .gap(px(4.))
                    .text_size(type_size(13.))
                    .text_color(rgb(c.text_secondary))
                    .child(help)
                    .child(format!("{current}: {}", self.paste_file_bytes)),
            )
            .when_some(self.error.clone(), |r, error| {
                r.child(div().text_color(rgb(c.error)).child(error))
            })
            .child(section(tr("图片", "Images"), cx).mt(px(10.)))
            .child(
                setting_row(div().flex_1().child(label)).gap(px(8.)).child(
                    toggle(
                        "settings-thumbnails",
                        label,
                        self.attachment_style.thumbnails,
                        w,
                        cx,
                    )
                    .on_click(click(cx, |s, _, _| {
                        s.attachment_style.thumbnails = !s.attachment_style.thumbnails;
                    })),
                ),
            )
    }

    fn terminal_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        use crate::shell::ShellKind;
        let mut choices = row().flex_wrap().gap(px(8.));
        for shell in ShellKind::ALL {
            let label = shell.label();
            choices = choices.child(
                choice_button(label, label, self.shell.shell == shell, w, cx).on_click(click(
                    cx,
                    move |s, w, cx| {
                        s.shell.shell = shell;
                        w.focus(&s.focus, cx);
                    },
                )),
            );
        }
        let help = tr(
            "仅对新终端生效。自动检测依次尝试 PowerShell 7、Windows PowerShell 和 CMD。",
            "Applies to new terminals only. Auto tries PowerShell 7, Windows PowerShell, then CMD.",
        );
        column()
            .flex_none()
            .gap(px(12.))
            .child(section(tr("默认 Shell", "Default shell"), cx))
            .child(choices)
            .child(secondary_label(help, cx))
            .when(self.shell.shell == ShellKind::Custom, |body| {
                body.child(section(tr("可执行文件路径", "Executable path"), cx))
                    .child(input(&self.shell.executable))
                    .child(section(
                        tr("启动参数（每行一个）", "Arguments (one per line)"),
                        cx,
                    ))
                    .child(textarea(&self.shell.args))
            })
    }

    pub(super) fn settings_modal(&self, progress: f32, w: &mut Window, cx: &Cx) -> Div {
        let colors = theme::colors(cx);
        let radius = theme::radius(cx);
        let page = if self.text_menu.is_some() {
            2
        } else {
            self.menu_index
        };
        let pages = pages();
        let (width, height, rail, compact) = self.settings_size(w);
        let inset = px(if compact { 14. } else { 24. });
        let content_width = width - rail - inset * 2.;
        let highlights = crate::motion::SlidingHighlights::new("settings-nav", Some(page), w);
        let mut nav = column()
            .relative()
            .flex_none()
            .w(rail)
            .h_full()
            .bg(rgb(colors.panel))
            .rounded_l(px(radius.xl.into()))
            .p(px(if compact { 8. } else { 12. }))
            .gap(px(4.))
            .child(highlights.layer(
                rgb(colors.hover).opacity(NAV_HOVER),
                rgb(colors.activity),
                px(radius.sm.into()),
            ))
            .when(!compact, |n| {
                n.child(
                    div()
                        .p(px(10.))
                        .mb(px(10.))
                        .text_size(type_size(18.))
                        .child(tr("设置", "Settings")),
                )
            });
        for (i, (icon, label)) in pages.iter().enumerate() {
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
            let label = *label;
            nav = nav.child(
                highlights
                    .item(i, row().id(("settings-page", i)))
                    .cursor_pointer()
                    .flex_shrink_0()
                    .min_h(px(36.))
                    .px(px(9.))
                    .gap(px(9.))
                    .aria_label(label)
                    .text_size(type_size(13.))
                    .line_height(relative(1.22))
                    .text_color(ink)
                    .child(glyph(*icon, 16.))
                    .when(compact, |r| {
                        r.justify_center().tooltip(move |w, cx| {
                            component::tooltip::Tooltip::new(label).build(w, cx)
                        })
                    })
                    .when(!compact, |r| r.child(div().min_w_0().child(label)))
                    .on_click(click(cx, move |s, w, cx| {
                        w.focus(&s.focus, cx);
                        s.shortcuts.capture = None;
                        s.menu_index = i;
                    })),
            );
        }
        let page_fade = effects::changed("settings-page-change", page, 150., w, cx);
        let mut body = column()
            .opacity(0.65 + 0.35 * page_fade)
            .flex_1()
            .h_full()
            .px(inset)
            .py(px(16.))
            .gap(px(12.))
            .text_size(type_size(14.))
            .child(
                row()
                    .flex_none()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(type_size(18.))
                            .child(pages[page].1),
                    )
                    .child(
                        tool(w, cx, "close-settings", Glyph::Close, tr("关闭", "Close"))
                            .on_click(click(cx, |s, w, cx| s.dismiss_menu(w, cx))),
                    ),
            );
        if page == 3 {
            body = body.child(self.shortcut_editor(content_width < w.rem_size() * 26., w, cx));
        } else {
            let contents = match page {
                0 => self.general_settings(w, cx),
                1 => self.appearance(content_width < w.rem_size() * 35., w, cx),
                4 => self.voice_settings(w, cx),
                5 => self.terminal_settings(w, cx),
                AGENTS => self.agent_settings(w, cx),
                _ => self.input_settings(w, cx),
            };
            body = body.child(
                column()
                    .id(("settings-content", page))
                    .flex_1()
                    .overflow_y_scroll()
                    .child(contents),
            );
        }
        row()
            .absolute()
            .inset_0()
            .pb(self.key_hint_height(w))
            .justify_center()
            .child(
                dialog_backdrop(progress)
                    .bottom(self.key_hint_height(w))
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
                dialog(width, height, progress, cx)
                    .opacity(0.65 + 0.35 * progress)
                    .occlude()
                    .child(nav)
                    .child(body)
                    .child(dialog_stroke(cx)),
            )
            .when(page == 3, |root| root.children(self.shortcut_popup(w, cx)))
    }
}
