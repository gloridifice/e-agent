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

    pub(super) fn prompt_settings(&self, w: &mut Window, cx: &Cx) -> Div {
        let editor = &self.prompts;
        let s = &editor.draft;
        let mut body = column().flex_none().gap(px(10.));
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
        body = body.child(Toggle::new("prompts-master",tr("启用提示词注入","Enable prompt injection"),s.enabled).disabled(editor.saving)
            .on_toggle(w,cx,click(cx,|s,w,cx| { s.prompts.draft.enabled = !s.prompts.draft.enabled; w.focus(&s.focus,cx); })))
            .child(description(tr("保存后，下次发送普通消息时应用。正在运行的任务不会中断。", "Saved changes apply on the next ordinary send. Running tasks continue uninterrupted."),cx));
        for (i, label) in [
            tr(
                "通用提示词（桌面端与终端）",
                "Common prompt (Desktop and terminal)",
            ),
            tr("桌面端提示词（仅桌面端）", "Desktop prompt (Desktop only)"),
        ]
        .into_iter()
        .enumerate()
        {
            let area = &editor.fields[i];
            let mut field = field(label);
            if disabled {
                field = field.opacity(0.55).child(
                    e_native_ui::components::input::disabled_field(cx)
                        .p(px(8.))
                        .min_h(px(56.))
                        .child(area.read(cx).value().to_string()),
                );
            } else {
                field = field.child(form_textarea(area, cx, |editor| {
                    editor
                        .aria_label(label)
                        .context_menu(text_context(cx, area.clone()))
                }));
            }
            body = body.child(field);
        }
        body = body.child(section(tr("内置提示词", "Built-in guidance"), cx));
        for (i, (label, checked)) in [
            (tr("子代理指导", "Subagents"), s.delegation),
            (tr("后台工具指导", "Background tools"), s.background),
            (tr("图表指导", "Charts"), s.chart),
            (tr("HTML 组件指导", "HTML components"), s.component),
        ]
        .into_iter()
        .enumerate()
        {
            body = body.child(
                Toggle::new(("prompts-option", i), label, checked)
                    .disabled(disabled)
                    .on_toggle(
                        w,
                        cx,
                        click(cx, move |s, _, _| {
                            let d = &mut s.prompts.draft;
                            let value = match i {
                                0 => &mut d.delegation,
                                1 => &mut d.background,
                                2 => &mut d.chart,
                                _ => &mut d.component,
                            };
                            *value = !*value;
                        }),
                    ),
            );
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
        let save = if can_save && !editor.saving && editor.dirty(cx) {
            button_with(w, cx, "prompts-save", Variant::Primary)
                .child(label)
                .on_click(click(cx, |s, _, cx| s.save_prompts(cx)))
                .into_any_element()
        } else {
            disabled_button(cx, label).into_any_element()
        };
        body = body.child(
            row()
                .justify_between()
                .flex_wrap()
                .gap(px(6.))
                .child(
                    button(w, cx, "prompts-preview")
                        .child(if editor.preview {
                            tr("收起原文", "Hide templates")
                        } else {
                            tr("查看内置原文", "View templates")
                        })
                        .on_click(click(cx, |s, _, _| s.prompts.preview = !s.prompts.preview)),
                )
                .child(save),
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
                g::delegation(true),
                g::LIFECYCLE.into(),
                g::COMMAND.into(),
                g::SPAWN.into(),
                crate::prompts::CHART.into(),
                crate::prompts::COMPONENT.into(),
                crate::prompts::IMAGE.into(),
                g::LINKS.into(),
            ] {
                body = body.child(description(text, cx));
            }
        }
        body
    }
}
