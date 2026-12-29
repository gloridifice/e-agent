use super::*;
use crate::{i18n::Language, theme};
use e_native_ui::components::{
    action::{Variant, button_with},
    form::{
        Segments, Toggle, choice_button, choice_buttons, description, dialog, dialog_stroke, field,
        secondary_label, section, setting_row,
    },
    input::{form_textarea, input},
};
mod alerts;
mod prompts;
mod shortcuts;
mod updates;
mod voice;
pub(crate) use shortcuts::ShortcutMenu;

pub(super) const AGENTS: usize = 6;

pub(super) const PROMPTS: usize = 7;

pub(super) const UPDATES: usize = 8;

pub(super) fn pages() -> [(Glyph, &'static str); 9] {
    [
        (Glyph::Settings, tr("常规", "General")),
        (Glyph::Palette, tr("外观", "Appearance")),
        (Glyph::TextCursor, tr("输入", "Input")),
        (Glyph::Keyboard, tr("键盘快捷键", "Keyboard Shortcuts")),
        (Glyph::Mic, tr("语音输入", "Voice Input")),
        (Glyph::Terminal, tr("终端", "Terminal")),
        (Glyph::PanelLeft, tr("Agent 管理", "Agents")),
        (Glyph::FileText, tr("提示词注入管理", "Prompt Injection")),
        (Glyph::RefreshCw, tr("更新", "Updates")),
    ]
}

fn settings_surfaces(cx: &App) -> (u32, u32) {
    let colors = theme::colors(cx);
    if theme::is_light(cx) {
        (colors.surface, colors.panel)
    } else {
        (colors.panel, colors.surface)
    }
}

impl Desktop {
    pub(in crate::ui) fn settings_exit(&self, page: usize, t: f32, w: &Window, cx: &App) -> Div {
        let (width, height, rail, compact) = self.sidebar_dialog_size(w);
        let (rail_bg, body_bg) = settings_surfaces(cx);
        let title = pages()[page].1;
        row()
            .absolute()
            .inset_0()
            .pb(self.key_hint_height(w))
            .justify_center()
            .child(dialog_backdrop(t, self.key_hint_height(w), w, cx))
            .child(
                dialog(width, height, t, cx)
                    .bg(rgb(body_bg))
                    .items_start()
                    .opacity(t)
                    .child(div().h_full().w(rail).flex_none().bg(rgb(rail_bg)))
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
                self.paste_limit_error = None;
                self.dispatch(Command::PasteLimit(bytes));
            }
            _ => {
                self.paste_limit_error = Some(tr(
                    "请输入有效的非负整数字节数",
                    "Enter a valid nonnegative byte count",
                ));
            }
        }
    }

    pub(super) fn theme_picker(&self, w: &mut Window, cx: &Cx) -> Div {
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
                Toggle::new(id.name(), label, enabled)
                    .content(
                        row()
                            .gap(px(10.))
                            .child(
                                agent_mark(id)
                                    .size(type_size(16.))
                                    .text_color(rgb(colors.text_secondary)),
                            )
                            .child(label),
                    )
                    .on_toggle(
                        w,
                        cx,
                        click(cx, move |s, _, _| {
                            s.dispatch(Command::SetAgent(id, !enabled));
                        }),
                    ),
            );
        }
        body
    }

    fn appearance(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let choices = Segments::new("tool-call-mode", usize::from(self.compact_tool_calls), w);
        let mut modes = choices.container(cx);
        for (i, compact) in [false, true].into_iter().enumerate() {
            let label = super::activity_mode_label(compact);
            modes = modes.child(
                choices
                    .item(i, ("tool-call-option", i), label, cx)
                    .on_click(click(cx, move |s, w, _| {
                        s.set_compact_tool_calls(compact, w)
                    })),
            );
        }
        let hints = tr("显示快捷键提示栏", "Show keyboard shortcut hints");
        let rotate = tr("旋转附件卡片", "Rotate attachment cards");
        let align = tr("水平对齐附件编号", "Align attachment badges");
        let label = tr("减少动态效果", "Reduce motion");
        let motion = Toggle::new(
            "settings-motion",
            label,
            self.system_reduced || self.reduced,
        )
        .disabled(self.system_reduced)
        .content(
            row()
                .flex_wrap()
                .gap(px(8.))
                .justify_between()
                .child(label)
                .when(self.system_reduced, |r| {
                    r.child(description(tr("跟随系统", "System"), cx))
                }),
        )
        .on_toggle(
            w,
            cx,
            click(cx, |s, _, cx| {
                s.reduced = !s.reduced;
                cx.set_reduce_motion(s.reduced);
            }),
        );
        column()
            .flex_none()
            .gap(px(14.))
            .child(self.theme_picker(w, cx))
            .child(
                Toggle::new("settings-key-hints", hints, self.show_key_hints).on_toggle(
                    w,
                    cx,
                    click(cx, |s, _, _| s.show_key_hints = !s.show_key_hints),
                ),
            )
            .child(
                column()
                    .flex_none()
                    .gap(px(6.))
                    .child(section(tr("条目显示模式", "Activity display"), cx))
                    .child(modes)
                    .child(description(
                        if self.compact_tool_calls {
                            tr(
                                "按顺序合并相邻的同类操作，显示累计耗时。点击条目查看明细。",
                                "Group consecutive actions of the same kind and show their total time. Click a step for details.",
                            )
                        } else {
                            tr(
                                "显示全部条目，长分组结束后折叠中间部分。",
                                "Show all activity, then fold the middle of long groups.",
                            )
                        },
                        cx,
                    ))
                    .when(!self.compact_tool_calls, |group| {
                        group.child(
                            Toggle::new(
                                "settings-activity-icons",
                                tr("显示操作图标", "Show activity icons"),
                                self.show_activity_icons,
                            )
                            .on_toggle(
                                w,
                                cx,
                                click(cx, |s, _, _| s.show_activity_icons = !s.show_activity_icons),
                            ),
                        )
                    }),
            )
            .child(self.font_settings(narrow, w, cx))
            .child(
                column()
                    .flex_none()
                    .gap(px(6.))
                    .child(section(tr("附件", "Attachments"), cx))
                    .child(
                        Toggle::new(
                            "settings-rotate-attachments",
                            rotate,
                            self.attachment_style.rotate_attachments,
                        )
                        .on_toggle(
                            w,
                            cx,
                            click(cx, |s, _, _| {
                                s.attachment_style.rotate_attachments =
                                    !s.attachment_style.rotate_attachments;
                            }),
                        ),
                    )
                    .child(
                        Toggle::new(
                            "settings-align-badges",
                            align,
                            self.attachment_style.align_attachment_badges,
                        )
                        .on_toggle(
                            w,
                            cx,
                            click(cx, |s, _, _| {
                                s.attachment_style.align_attachment_badges =
                                    !s.attachment_style.align_attachment_badges;
                            }),
                        ),
                    ),
            )
            .child(
                column()
                    .flex_none()
                    .gap(px(6.))
                    .child(section(tr("其他", "Other"), cx))
                    .child(motion),
            )
            .child(
                column()
                    .flex_none()
                    .gap(px(6.))
                    .child(section(tr("工作区布局", "Workspace layout"), cx))
                    .child(
                        Toggle::new(
                            "settings-align-chat",
                            tr(
                                "侧边栏展开时左对齐会话",
                                "Left-align conversations when the sidebar is expanded",
                            ),
                            self.align_chat_with_sidebar,
                        )
                        .on_toggle(w, cx, click(cx, |s, _, _| {
                            s.align_chat_with_sidebar = !s.align_chat_with_sidebar;
                        })),
                    )
                    .child(
                        row().child(
                            button(w, cx, "settings-reset")
                                .child(glyph(Glyph::RotateCcw, 14.))
                                .child(tr("恢复默认布局", "Reset layout"))
                                .on_click(click(cx, |s, w, cx| s.execute(Op::Reset, w, cx))),
                        ),
                    ),
            )
    }

    fn general_settings(&self, w: &mut Window, cx: &Cx) -> Div {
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
        let can_edit = self.permission_level.is_some()
            && (self.demo
                || self.chats.get(&self.current).is_some_and(|chat| {
                    chat.remote.is_none() && chat.session.controller && chat.session.connected
                }));
        let mut permissions = choice_buttons();
        for level in PERMISSION_LEVELS {
            permissions = permissions.child(
                choice_button(
                    level.name(),
                    permission_label(level),
                    self.permission_level == Some(level),
                    w,
                    cx,
                )
                .when(can_edit, |b| {
                    b.on_click(click(cx, move |s, _, _| {
                        if s.permission_level != Some(level) {
                            s.dispatch(Command::SetPermissionLevel(s.current, level));
                        }
                    }))
                })
                .when(!can_edit, |b| b.opacity(0.5).cursor_default()),
            );
        }
        let mut languages = choice_buttons();
        for (lang, label) in [
            (Language::Chinese, "简体中文"),
            (Language::English, "English"),
        ] {
            languages = languages.child(
                choice_button(label, label, lang == self.language, w, cx)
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
            .child(self.alert_settings(w, cx))
            .child(section(tr("隐私", "Privacy"), cx).mt(px(10.)))
            .child(
                Toggle::new(
                    "settings-mask-sensitive-previews",
                    tr("隐私内容遮蔽", "Mask sensitive previews"),
                    self.mask_sensitive_previews,
                )
                .on_toggle(w, cx, click(cx, |s, w, cx| {
                    s.mask_sensitive_previews = !s.mask_sensitive_previews;
                    if s.mask_sensitive_previews {
                        base::TextSelection::clear(w, cx);
                        for chat in s.chats.values_mut() {
                            chat.preview.sensitive_revealed = false;
                        }
                    }
                })),
            )
            .child(description(
                tr(
                    "遮蔽标记为敏感的工具预览。单击可查看，切换预览后重新遮蔽。",
                    "Click a masked tool preview to reveal it. Switching previews hides it again.",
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
                                            Err(e) => s.local_error(e.to_string()),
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
            .child(section(tr("工具权限", "Tool permissions"), cx).mt(px(10.)))
            .child(setting_row(tr("默认权限", "Default access")).child(permissions))
            .child(description(tr("与终端共用，可在输入框旁单独设置当前会话。完全访问允许无人值守执行工具；自动审批优先使用 Agent 原生审查；手动审批由你回答授权请求。已授予的权限不会撤销。", "Shared with the terminal. Override per conversation in the composer. Full access allows unattended tool use. Automatic prefers native review. Manual leaves approval requests to you. Existing grants remain in effect."), cx))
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
                field(
                    setting_row(threshold).child(
                        row()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(div().w(px(140.)).child(input(&self.paste_limit, cx, |i| {
                                i.context_menu(text_context(cx, self.paste_limit.clone()))
                            })))
                            .child(
                                button_with(w, cx, "settings-paste-apply", Variant::Primary)
                                    .child(tr("应用", "Apply"))
                                    .on_click(click(cx, |s, _, cx| s.apply_paste_limit(cx))),
                            ),
                    ),
                )
                .when_some(self.paste_limit_error, |r, error| {
                    r.child(div().text_color(rgb(c.error)).child(error))
                })
                .child(description(help, cx))
                .child(description(
                    format!("{current}: {}", self.paste_file_bytes),
                    cx,
                )),
            )
            .child(section(tr("图片", "Images"), cx).mt(px(10.)))
            .child(
                Toggle::new(
                    "settings-thumbnails",
                    label,
                    self.attachment_style.thumbnails,
                )
                .on_toggle(
                    w,
                    cx,
                    click(cx, |s, _, _| {
                        s.attachment_style.thumbnails = !s.attachment_style.thumbnails;
                    }),
                ),
            )
    }

    fn terminal_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        use crate::shell::ShellKind;
        let mut choices = choice_buttons();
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
        #[cfg(unix)]
        let help = tr(
            "仅对新终端生效。自动检测使用 $SHELL，若不可用则使用 /bin/sh。其他 Shell 需已安装。",
            "Applies to new terminals only. Auto uses $SHELL or falls back to /bin/sh. Other shells must be installed.",
        );
        #[cfg(windows)]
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
                body.child(field(tr("可执行文件路径", "Executable path")).child(input(
                    &self.shell.executable,
                    cx,
                    |i| i.context_menu(text_context(cx, self.shell.executable.clone())),
                )))
                .child(
                    field(tr("启动参数（每行一个）", "Arguments (one per line)")).child(
                        form_textarea(&self.shell.args, cx, |editor| {
                            editor.context_menu(text_context(cx, self.shell.args.clone()))
                        }),
                    ),
                )
            })
    }

    pub(super) fn settings_modal(&self, progress: f32, w: &mut Window, cx: &Cx) -> Div {
        let (rail_bg, body_bg) = settings_surfaces(cx);
        let radius = theme::radius(cx);
        let page = self.menu_index;
        let pages = pages();
        let (width, height, rail, compact) = self.sidebar_dialog_size(w);
        let inset = px(if compact { 14. } else { 24. });
        let content_width = width - rail - inset * 2.;
        let nav = column()
            .flex_none()
            .w(rail)
            .h_full()
            .bg(rgb(rail_bg))
            .rounded_l(px(radius.xl.into()))
            .p(px(if compact { 8. } else { 12. }))
            .gap(px(4.))
            .when(!compact, |n| {
                n.child(
                    div()
                        .p(px(10.))
                        .mb(px(10.))
                        .text_size(type_size(18.))
                        .child(tr("设置", "Settings")),
                )
            })
            .child(e_native_ui::components::navigation::navigation(
                "settings-nav",
                pages,
                page,
                compact,
                w,
                cx,
                cx.listener(|s, i: &usize, w, cx| {
                    cx.stop_propagation();
                    w.focus(&s.focus, cx);
                    s.shortcuts.capture = None;
                    s.select_settings_page(*i, w, cx);
                    cx.notify();
                }),
            ));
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
                    .when(page == 0, |bar| {
                        bar.child(
                            ghost_button(w, cx, "initial-setup")
                                .child(glyph(Glyph::Settings2, 16.))
                                .child(tr("初始设置", "Initial setup"))
                                .on_click(click(cx, |s, w, cx| {
                                    if s.prompts.saving || s.prompts.dirty(cx) {
                                        s.dismiss_menu(w, cx);
                                    } else {
                                        s.open_setup(false, w, cx);
                                    }
                                })),
                        )
                    })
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
                PROMPTS => self.prompt_settings(w, cx),
                UPDATES => self.update_settings(w, cx),
                _ => self.input_settings(w, cx),
            };
            body = body.child(
                column()
                    .id(("settings-content", page))
                    .row_gutter()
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
                dialog_backdrop(progress, self.key_hint_height(w), w, cx)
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
                    .bg(rgb(body_bg))
                    .opacity(0.65 + 0.35 * progress)
                    .occlude()
                    .child(nav)
                    .child(body)
                    .child(dialog_stroke(cx)),
            )
            .when(page == 3, |root| root.children(self.shortcut_popup(w, cx)))
    }
}
