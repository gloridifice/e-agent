use super::*;
use e_native_ui::components::action::disabled_button;

impl Desktop {
    fn save_prompts(&mut self, cx: &mut Cx) {
        if self.remote_workspace(self.current).is_some() {
            return;
        }
        if self.prompts.saving || !self.prompts.dirty(cx) {
            return;
        }
        match self.prompts.edit(cx) {
            Err(_) => {
                self.prompts.error = Some(
                    tr(
                        "每段提示词不能包含空字符，且不能超过 4,000 个 UTF-8 字节。",
                        "Each prompt must fit in 4,000 UTF-8 bytes and contain no null characters.",
                    )
                    .into(),
                )
            }
            Ok(edit) => {
                self.prompts.error = None;
                self.prompts.saving =
                    self.dispatch(Command::SavePrompts(self.current, Box::new(edit)));
            }
        }
    }

    pub(super) fn prompt_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let editor = &self.prompts;
        let s = &editor.draft;
        let mut body = surface::list();
        if editor.discard {
            return body
                .child(section(
                    tr(
                        "放弃未保存的提示词修改？",
                        "Discard unsaved prompt changes?",
                    ),
                    cx,
                ))
                .child(
                    row()
                        .gap(px(8.))
                        .child(
                            button(w, cx, "keep-prompts")
                                .child(tr("继续编辑", "Keep editing"))
                                .on_click(click(cx, |s, _, _| s.prompts.discard = false)),
                        )
                        .child(
                            button_with(w, cx, "discard-prompts", Variant::DangerPrimary)
                                .child(tr("放弃修改", "Discard"))
                                .on_click(click(cx, |s, w, cx| {
                                    s.prompts.discard = false;
                                    s.prompts.saved = None;
                                    s.dismiss_menu(w, cx);
                                })),
                        ),
                );
        }
        if let Some(error) = &editor.error {
            body = body.child(secondary_label(error.clone(), cx));
        }
        if editor.saved.is_none() {
            return if editor.error.is_some() {
                body
            } else {
                body.child(description(tr("正在读取…", "Loading…"), cx))
            };
        }
        let disabled = !s.enabled || editor.saving;
        let can_save = self.demo
            || self
                .chats
                .get(&self.current)
                .is_some_and(|c| c.remote.is_none() && c.session.controller && c.session.connected);
        let (_, title) = Group::Prompts.heading();
        let master = Toggle::new("prompts-master", title, s.enabled)
            .outlined()
            .content(state_label(s.enabled, cx))
            .disabled(editor.saving)
            .on_toggle(
                w,
                cx,
                click(cx, |s, w, cx| {
                    s.prompts.draft.enabled = !s.prompts.draft.enabled;
                    w.focus(&s.focus, cx);
                }),
            );
        let help = tr(
            "保存后，从下一条普通消息起生效，不中断当前任务。",
            "Changes apply to the next ordinary message without interrupting running tasks.",
        );
        body = body.child(self.settings_view.parent(
            Group::Prompts,
            Some(help),
            master.w(rems(5.5)),
            false,
            cx,
        ));
        if self.settings_view.expanded(Group::Prompts) {
            let mut fields = row()
                .items_start()
                .gap(px(12.))
                .when(narrow, |el| el.flex_col());
            for (i, (label, scope, hint)) in [
                (
                    tr("通用提示词", "Common prompt"),
                    tr("桌面端与终端共用", "Desktop and terminal"),
                    tr(
                        "例如：默认用中文回答，保留代码和命令原文。",
                        "Example: Reply in Chinese. Keep code and commands unchanged.",
                    ),
                ),
                (
                    tr("桌面端提示词", "Desktop prompt"),
                    tr("仅桌面端", "Desktop only"),
                    tr(
                        "例如：修改界面后，附上关键页面的截图。",
                        "Example: Include screenshots after UI changes.",
                    ),
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let area = &editor.fields[i];
                let bytes = area.read(cx).value().len();
                let limit = e_runtime::delegation_guidance::MAX_SECTION_BYTES;
                let counter = description(format!("{bytes} / {limit} {}", tr("字节", "bytes")), cx)
                    .text_size(type_size(11.))
                    .when(bytes > limit, |d| {
                        d.text_color(rgb(theme::colors(cx).error))
                    });
                let mut field = field(
                    row()
                        .gap(px(6.))
                        .flex_wrap()
                        .justify_between()
                        .child(
                            row()
                                .gap(px(6.))
                                .flex_wrap()
                                .child(label)
                                .child(description(scope, cx).text_size(type_size(11.))),
                        )
                        .child(counter),
                );
                if disabled {
                    field = field.opacity(0.55).child(
                        e_native_ui::components::input::disabled_field(cx)
                            .p(px(8.))
                            .min_h(px(88.))
                            .child(area.read(cx).value().to_string()),
                    );
                } else {
                    let text = form_textarea(area, cx, |editor| {
                        editor
                            .aria_label(label)
                            .context_menu(text_context(cx, area.clone()))
                    })
                    .relative()
                    .min_h(px(88.))
                    .when(bytes == 0, |frame| {
                        frame.child(
                            description(hint, cx)
                                .absolute()
                                .top(px(8.))
                                .left(px(8.))
                                .right(px(8.)),
                        )
                    });
                    field = field.child(text);
                }
                fields = fields.child(
                    div()
                        .min_w_0()
                        .when(!narrow, |d| d.flex_1())
                        .when(narrow, |d| d.w_full())
                        .child(field),
                );
            }
            let mut guidance = card(cx)
                .gap(px(6.))
                .child(section(tr("自定义提示词", "Custom prompts"), cx))
                .child(fields)
                .child(section(tr("内置提示词", "Built-in guidance"), cx).mt(px(10.)));
            for (i, (icon, label, checked)) in [
                (Glyph::Layers, tr("子代理指导", "Subagents"), s.delegation),
                (
                    Glyph::List,
                    tr("后台工具指导", "Background tools"),
                    s.background,
                ),
                (Glyph::ChartColumn, tr("图表指导", "Charts"), s.chart),
            ]
            .into_iter()
            .enumerate()
            {
                guidance = guidance.child(
                    toggle(("prompts-option", i), icon, label, None, checked, cx)
                        .disabled(disabled)
                        .on_toggle(
                            w,
                            cx,
                            click(cx, move |s, _, _| {
                                let d = &mut s.prompts.draft;
                                let value = match i {
                                    0 => &mut d.delegation,
                                    1 => &mut d.background,
                                    _ => &mut d.chart,
                                };
                                *value = !*value;
                            }),
                        ),
                );
            }
            body = body.child(branch(guidance, cx));
        }
        if !can_save {
            body = body.child(description(
                tr(
                    "请先接管已连接的会话再保存。",
                    "Take control of a connected session to save.",
                ),
                cx,
            ));
        }
        let label = if editor.saving {
            tr("保存中…", "Saving…")
        } else {
            tr("保存", "Save")
        };
        let dirty = editor.dirty(cx);
        let save = if can_save && !editor.saving && dirty {
            button_with(w, cx, "prompts-save", Variant::Primary)
                .child(label)
                .on_click(click(cx, |s, _, cx| s.save_prompts(cx)))
                .into_any_element()
        } else {
            disabled_button(cx, label).into_any_element()
        };
        body = body.child(
            row()
                .ml(surface::BRANCH_INSET)
                .justify_between()
                .flex_wrap()
                .gap(px(6.))
                .child(
                    button(w, cx, "prompts-preview")
                        .child(glyph(
                            if editor.preview {
                                Glyph::ChevronDown
                            } else {
                                Glyph::ChevronRight
                            },
                            14.,
                        ))
                        .child(if editor.preview {
                            tr("收起原文", "Hide templates")
                        } else {
                            tr("查看内置原文", "View templates")
                        })
                        .on_click(click(cx, |s, _, _| s.prompts.preview = !s.prompts.preview)),
                )
                .child(
                    row()
                        .gap(px(10.))
                        .when(dirty && !editor.saving, |r| {
                            r.child(description(tr("有未保存的更改", "Unsaved changes"), cx))
                        })
                        .child(save),
                ),
        );
        if editor.preview {
            use e_runtime::delegation_guidance as g;
            body = body.child(description(
                tr(
                    "按 Agent 能力选择，以下为原文示例。",
                    "Examples vary by agent capabilities.",
                ),
                cx,
            ));
            for text in [
                g::DELEGATION.to_owned(),
                g::LIFECYCLE.into(),
                g::COMMAND.into(),
                g::SPAWN.into(),
                crate::prompts::CHART.into(),
                crate::prompts::IMAGE.into(),
                g::LINKS.into(),
            ] {
                body = body.child(description(text, cx));
            }
        }
        body
    }
}
