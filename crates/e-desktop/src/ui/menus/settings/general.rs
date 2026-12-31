use super::*;

impl Desktop {
    pub(super) fn general_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let mut languages = choice_buttons();
        for lang in Language::ALL {
            let name = lang.name();
            languages = languages.child(
                choice_button(name, name, lang == self.language, w, cx)
                    .on_click(click(cx, move |s, w, cx| s.change_language(lang, w, cx))),
            );
        }
        let language = label(Glyph::Globe, tr("语言", "Language"));
        let mask = toggle(
            "settings-mask-sensitive-previews",
            Glyph::Lock,
            tr("隐私内容遮蔽", "Mask sensitive previews"),
            None,
            self.mask_sensitive_previews,
            cx,
        )
        .on_toggle(
            w,
            cx,
            click(cx, |s, w, cx| {
                s.mask_sensitive_previews = !s.mask_sensitive_previews;
                if s.mask_sensitive_previews {
                    base::TextSelection::clear(w, cx);
                    for chat in s.chats.values_mut() {
                        chat.preview.sensitive_revealed = false;
                    }
                }
            }),
        );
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
        surface::list()
            .child(property(language, languages, true, cx))
            .child(control(mask.min_h(px(36.)), cx))
            .child(self.project_memory_settings(w, cx))
            .child(self.paste_settings(narrow, w, cx))
            .child(self.directory_settings(narrow, w, cx))
            .child(self.permission_settings(narrow, w, cx))
            .child(self.alert_settings(narrow, w, cx))
            .child(section(tr("服务", "Service"), cx).mt(px(8.)))
            .child(secondary_label(service, cx))
    }

    fn project_memory_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        use crate::ui::project_memory::label;
        use e_runtime::project_memory::Preference;
        let selected = self.project_memory.value;
        let pending = self.project_memory.pending.is_some();
        let switch = toggle(
            "settings-project-memory",
            Glyph::BookOpen,
            label(),
            Some(tr(
                "按工作区存储的轻量化 Agent 记忆系统，统一工作区不同会话共享记忆。",
                "Lightweight agent memory stored per workspace and shared across its conversations.",
            )),
            selected.unwrap_or(false),
            cx,
        )
        .disabled(selected.is_none() || pending)
        .on_toggle(
            w,
            cx,
            click(cx, move |s, _, _| {
                if let Some(enabled) = selected {
                    s.memory_preference(Preference::Save { enabled: !enabled });
                }
            }),
        );
        column()
            .gap(px(4.))
            .child(control(switch.min_h(px(36.)), cx))
            .when_some(self.project_memory.error.as_ref(), |d, e| {
                d.child(description(e.clone(), cx).text_color(rgb(theme::colors(cx).error)))
                    .child(
                        ghost_button(w, cx, "reload-project-memory")
                            .child(tr("重新读取", "Reload setting"))
                            .on_click(click(cx, |s, _, _| s.memory_preference(Preference::Read))),
                    )
            })
    }

    fn permission_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let can_edit = self.permission_level.is_some()
            && (self.demo
                || self.chats.get(&self.current).is_some_and(|chat| {
                    chat.remote.is_none() && chat.session.controller && chat.session.connected
                }));
        let mut permissions = choice_buttons()
            .max_w_full()
            .when(!narrow, |r| r.justify_end().max_w(rems(26.)));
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
        let copy = label(Glyph::ShieldCheck, tr("默认权限", "Default access"));
        property(copy, permissions, narrow, cx)
    }

    fn directory_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let path = self
            .temporary_root
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| {
                tr(
                    "默认：e 缓存目录 / temporary-sessions",
                    "Default: e cache / temporary-sessions",
                )
                .to_owned()
            });
        let buttons = choice_buttons()
            .max_w_full()
            .child(
                button(w, cx, "choose-temporary")
                    .child(glyph(Glyph::FolderOpen, 14.))
                    .child(tr("选择目录", "Choose directory"))
                    .on_click(click(cx, |_, w, cx| {
                        let pick = cx.prompt_for_paths(PathPromptOptions {
                            files: false,
                            directories: true,
                            multiple: false,
                            prompt: Some(tr("临时会话目录", "Temporary session directory").into()),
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
                ghost_button(w, cx, "reset-temporary")
                    .child(tr("恢复默认", "Restore default"))
                    .when(self.temporary_root.is_none(), |b| {
                        b.opacity(0.55).cursor_default()
                    })
                    .when(self.temporary_root.is_some(), |b| {
                        b.on_click(click(cx, |s, _, _| s.temporary_root = None))
                    }),
            );
        let actions = row()
            .flex_wrap()
            .gap(px(8.))
            .max_w_full()
            .when(!narrow, |r| r.justify_end().max_w(rems(26.)))
            .child(
                description(path.clone(), cx)
                    .id("settings-path")
                    .text_size(type_size(12.))
                    .max_w_full()
                    .truncate()
                    .tooltip(e_native_ui::components::tooltip(path)),
            )
            .child(buttons);
        property(
            explained(
                Glyph::Folder,
                tr("临时会话目录", "Temporary session directory"),
                tr(
                    "仅影响以后新建的临时会话。",
                    "Applies only to new temporary sessions.",
                ),
                cx,
            ),
            actions,
            narrow,
            cx,
        )
    }

    pub(in crate::ui::menus) fn apply_paste_limit(&mut self, cx: &mut Cx) {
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

    fn paste_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let current = if self.demo {
            tr("当前值（仅演示）", "Current (demo only)")
        } else {
            tr("当前值", "Current")
        };
        let threshold = tr("转为文本文件的阈值（字节）", "Text file threshold (bytes)");
        let editor = row()
            .flex_wrap()
            .gap(px(8.))
            .max_w_full()
            .when(!narrow, |r| r.justify_end().max_w(rems(22.)))
            .child(
                description(format!("{current}: {}", self.paste_file_bytes), cx)
                    .text_size(type_size(12.)),
            )
            .child(div().w(px(128.)).child(input(&self.paste_limit, cx, |i| {
                i.aria_label(threshold)
                    .context_menu(text_context(cx, self.paste_limit.clone()))
            })))
            .child(
                button_with(w, cx, "settings-paste-apply", Variant::Primary)
                    .child(tr("应用", "Apply"))
                    .on_click(click(cx, |s, _, cx| s.apply_paste_limit(cx))),
            );
        property(label(Glyph::FileText, threshold), editor, narrow, cx)
            .when_some(self.paste_limit_error, |r, error| {
                r.child(div().text_color(rgb(theme::colors(cx).error)).child(error))
            })
    }

    pub(super) fn terminal_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        use crate::shell::ShellKind;
        let mut choices = choice_buttons()
            .max_w_full()
            .when(!narrow, |r| r.w(rems(26.)).justify_end());
        for shell in ShellKind::ALL {
            let name = shell.label();
            choices = choices.child(
                choice_button(name, name, self.shell.shell == shell, w, cx).on_click(click(
                    cx,
                    move |s, w, cx| {
                        s.shell.shell = shell;
                        w.focus(&s.focus, cx);
                    },
                )),
            );
        }
        let help = tr("新终端生效", "Applies to new terminals");
        let page = surface::list();
        if self.shell.shell != ShellKind::Custom {
            let (icon, title) = Group::Shell.heading();
            return page.child(property(
                explained(icon, title, help, cx),
                choices,
                narrow,
                cx,
            ));
        }
        let parent = self
            .settings_view
            .parent(Group::Shell, Some(help), choices, narrow, cx);
        page.child(parent)
            .when(self.settings_view.expanded(Group::Shell), |body| {
                let path = tr("可执行文件路径", "Executable path");
                let args = tr("启动参数（每行一个）", "Arguments (one per line)");
                let executable = input(&self.shell.executable, cx, |i| {
                    i.aria_label(path)
                        .context_menu(text_context(cx, self.shell.executable.clone()))
                });
                let arguments = form_textarea(&self.shell.args, cx, |editor| {
                    editor
                        .aria_label(args)
                        .context_menu(text_context(cx, self.shell.args.clone()))
                });
                let fields = card(cx)
                    .child(surface::property_row(
                        label(Glyph::Folder, path),
                        div().w(rems(21.)).max_w_full().child(executable),
                        narrow,
                    ))
                    .child(surface::property_row(
                        label(Glyph::List, args),
                        div().w(rems(21.)).max_w_full().child(arguments),
                        narrow,
                    ));
                body.child(branch(fields, cx))
            })
    }
}
