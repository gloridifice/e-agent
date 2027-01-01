use super::*;

fn general_switch(id: &'static str, icon: Glyph, title: &'static str, checked: bool) -> Toggle {
    switch_row(id, title, label(icon, title), checked)
}

impl Desktop {
    pub(super) fn general_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let language = tr("语言", "Language");
        let picker = select(
            &self.settings_view.language,
            language,
            false,
            cx,
            |picker| picker,
        );
        let mask = general_switch(
            "settings-mask-sensitive-previews",
            Glyph::Lock,
            tr("隐私内容遮蔽", "Mask sensitive previews"),
            self.mask_sensitive_previews,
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
        let general = grouped(
            [
                property_row(
                    label(Glyph::Globe, language),
                    div().w(rems(11.)).max_w_full().child(picker),
                    false,
                ),
                div().child(mask),
                self.project_memory_settings(w, cx),
                self.paste_settings(cx),
                column().child(self.directory_settings(narrow, w, cx)),
            ],
            cx,
        );
        let access = self.permission_settings(narrow, w, cx);
        let (alerts, details) = self.alert_settings(narrow, w, cx);
        surface::list()
            .child(general)
            .child(section(tr("权限与通知", "Permissions and notifications"), cx).mt(px(8.)))
            .child(grouped([access.into_any_element(), alerts], cx))
            .children(details)
            .child(section(tr("服务", "Service"), cx).mt(px(8.)))
            .child(secondary_label(service, cx))
    }

    fn project_memory_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        use crate::ui::project_memory::label;
        use e_runtime::project_memory::Preference;
        let selected = self.project_memory.value;
        let pending = self.project_memory.pending.is_some();
        let switch = general_switch(
            "settings-project-memory",
            Glyph::BookOpen,
            label(),
            selected.unwrap_or(false),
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
        let help = tr(
            "同一工作区中的不同会话共享项目记忆。",
            "Lightweight agent memory stored per workspace and shared across its conversations.",
        );
        column()
            .gap(px(4.))
            .child(self.settings_view.help.row(switch, help, w, cx))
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
        let selected = PERMISSION_LEVELS
            .iter()
            .position(|level| Some(*level) == self.permission_level);
        let options = Segments::settings("default-permission", selected, w);
        let (width, stacked) = match self.language {
            Language::English | Language::French => (28., narrow),
            Language::German | Language::Spanish => (29.5, true),
            _ => (22.5, narrow),
        };
        let mut permissions = options.container(cx).w(rems(width)).max_w_full();
        for (index, level) in PERMISSION_LEVELS.into_iter().enumerate() {
            permissions = permissions.child(
                options
                    .item(index, level.name(), permission_label(level), cx)
                    .flex_auto()
                    .min_w_0()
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
        property_row(copy, permissions, stacked)
    }

    fn directory_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Stateful<Div> {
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
            .when(self.temporary_root.is_some(), |buttons| {
                buttons.child(
                    ghost_button(w, cx, "reset-temporary")
                        .child(tr("恢复默认", "Restore default"))
                        .on_click(click(cx, |s, _, _| s.temporary_root = None)),
                )
            });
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
        let title = tr("临时会话目录", "Temporary session directory");
        let row = property_row(label(Glyph::Folder, title), actions, narrow)
            .id("settings-directory")
            .aria_label(title);
        self.settings_view.help.row(
            row,
            tr(
                "仅影响以后新建的临时会话。",
                "Applies only to new temporary sessions.",
            ),
            w,
            cx,
        )
    }

    pub(crate) fn apply_paste_limit(&mut self, cx: &mut Cx) {
        if !std::mem::take(&mut self.paste_limit_dirty) {
            return;
        }
        cx.notify();
        let text = self.paste_limit.read(cx).value();
        match text.trim().parse::<usize>() {
            Ok(bytes) if i64::try_from(bytes).is_ok() => {
                self.paste_limit_error = None;
                if bytes != self.paste_file_bytes {
                    self.dispatch(Command::PasteLimit(bytes));
                }
            }
            _ => {
                self.paste_limit_error = Some(tr(
                    "请输入有效的非负整数字节数",
                    "Enter a valid nonnegative byte count",
                ));
            }
        }
    }

    fn paste_settings(&self, cx: &Cx) -> Div {
        let threshold = tr("转为文本文件的阈值（字节）", "Text file threshold (bytes)");
        let editor = div()
            .w(px(128.))
            .max_w_full()
            .on_mouse_down_out(cx.listener(|s, _, _, cx| s.apply_paste_limit(cx)))
            .child(input(&self.paste_limit, cx, |i| {
                i.aria_label(threshold)
                    .context_menu(text_context(cx, self.paste_limit.clone()))
            }));
        column()
            .gap(px(4.))
            .child(property_row(
                label(Glyph::FileText, threshold),
                editor,
                false,
            ))
            .when_some(self.paste_limit_error, |r, error| {
                r.child(div().text_color(rgb(theme::colors(cx).error)).child(error))
            })
    }

    pub(super) fn terminal_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let (icon, title) = Group::Shell.heading();
        let choices = div().w(rems(11.)).max_w_full().child(select(
            &self.settings_view.shell,
            title,
            false,
            cx,
            |picker| picker,
        ));
        let help = tr("新终端生效", "Applies to new terminals");
        let custom = self.shell.shell == ShellKind::Custom;
        let shell = if custom {
            self.settings_view
                .parent_row(Group::Shell, None, choices, narrow, cx)
        } else {
            property_row(label(icon, title), choices, narrow)
                .id("settings-shell")
                .aria_label(title)
        };
        surface::list()
            .child(card(cx).child(self.settings_view.help.row(shell, help, w, cx)))
            .when(
                custom && self.settings_view.expanded(Group::Shell),
                |body| {
                    let path = tr("可执行文件路径", "Executable path");
                    let args = tr("启动参数（每行一个）", "Arguments (one per line)");
                    let executable = input(&self.shell.executable, cx, |i| {
                        i.aria_label(path)
                            .context_menu(text_context(cx, self.shell.executable.clone()))
                    });
                    let arguments = form_textarea(&self.shell.args, cx, |editor| {
                        editor
                            .text_size(type_size(14.))
                            .aria_label(args)
                            .context_menu(text_context(cx, self.shell.args.clone()))
                    })
                    .flat();
                    let fields = grouped(
                        [
                            surface::field_row(Glyph::Folder, path, executable, narrow),
                            surface::field_row(Glyph::List, args, arguments, narrow),
                        ],
                        cx,
                    );
                    body.child(branch(fields, cx))
                },
            )
    }
}
