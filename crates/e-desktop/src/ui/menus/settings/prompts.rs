use super::*;
use crate::prompts::Change;
use e_native_ui::components::action::disabled_button;

fn guidance_label(icon: Glyph, title: &'static str) -> Div {
    row()
        .min_w_0()
        .gap(px(10.))
        .child(glyph(icon, 16.))
        .child(title)
}

impl Desktop {
    fn save_prompts(&mut self, change: Change, cx: &mut Cx) {
        if self.remote_workspace(self.current).is_some() {
            return;
        }
        if self.prompts.pending.is_some() || (change == Change::Text && !self.prompts.dirty(cx)) {
            return;
        }
        match self.prompts.edit(change, cx) {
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
                if self.dispatch(Command::SavePrompts(self.current, Box::new(edit))) {
                    self.prompts.pending = Some(change);
                }
            }
        }
    }

    pub(super) fn prompt_settings(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let editor = &self.prompts;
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
        let Some(s) = &editor.saved else {
            return if editor.error.is_some() {
                body
            } else {
                body.child(description(tr("正在读取…", "Loading…"), cx))
            };
        };
        let can_save = self.demo
            || self
                .chats
                .get(&self.current)
                .is_some_and(|c| c.remote.is_none() && c.session.controller && c.session.connected);
        let busy = editor.pending.is_some() || !can_save;
        let (_, title) = Group::Prompts.heading();
        let master = Toggle::new("prompts-master", title, s.enabled)
            .outlined()
            .content(state_label(s.enabled, cx))
            .disabled(busy)
            .on_toggle(
                w,
                cx,
                click(cx, |s, w, cx| {
                    s.save_prompts(Change::Enabled, cx);
                    w.focus(&s.focus, cx);
                }),
            );
        let help = tr(
            "从下一条普通消息起生效，不中断当前任务。",
            "Changes apply to the next ordinary message without interrupting running tasks.",
        );
        let parent =
            self.settings_view
                .parent_row(Group::Prompts, None, master.w(rems(6.5)), false, cx);
        body = body.child(card(cx).child(self.settings_view.help.row(parent, help, w, cx)));
        if self.settings_view.expanded(Group::Prompts) {
            let custom = card(cx)
                .py(px(14.))
                .gap(px(12.))
                .child(self.prompt_fields(s.enabled, narrow, cx))
                .child(self.prompt_save_row(busy, w, cx));
            let mut guidance = card(cx).gap(px(6.));
            for (i, (icon, label, checked, change)) in [
                (
                    Glyph::Layers,
                    tr("子代理指导", "Subagents"),
                    s.delegation,
                    Change::Delegation,
                ),
                (
                    Glyph::List,
                    tr("后台工具指导", "Background tools"),
                    s.background,
                    Change::Background,
                ),
                (
                    Glyph::ChartColumn,
                    tr("图表指导", "Charts"),
                    s.chart,
                    Change::Chart,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                guidance = guidance
                    .when(i != 0, |g| g.child(surface::divider(cx).ml(px(26.))))
                    .child(
                        switch_row(
                            ("prompts-option", i),
                            label,
                            guidance_label(icon, label),
                            checked,
                            cx,
                        )
                        .disabled(!s.enabled || busy)
                        .on_toggle(
                            w,
                            cx,
                            click(cx, move |s, _, cx| s.save_prompts(change, cx)),
                        ),
                    );
            }
            guidance = guidance.child(self.prompt_templates(w, cx));
            body = body.child(surface::branches([custom, guidance], cx));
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
        body
    }

    fn prompt_fields(&self, enabled: bool, narrow: bool, cx: &Cx) -> Div {
        let mut fields = row()
            .items_stretch()
            .gap(px(16.))
            .when(narrow, |el| el.flex_col());
        let labels = [
            (
                tr("通用提示词", "Common prompt"),
                tr("桌面端与终端共用", "Desktop and terminal"),
                tr(
                    "例如：用中文回答，保留代码原文。",
                    "Example: Reply in Chinese. Keep code unchanged.",
                ),
            ),
            (
                tr("桌面端提示词", "Desktop prompt"),
                tr("仅桌面端", "Desktop only"),
                tr(
                    "例如：修改界面后，附上截图。",
                    "Example: Include screenshots after UI changes.",
                ),
            ),
        ];
        for (area, (label, scope, hint)) in self.prompts.fields.iter().zip(labels) {
            let bytes = area.read(cx).value().len();
            let limit = e_runtime::delegation_guidance::MAX_SECTION_BYTES;
            let counter = description(format!("{bytes} / {limit} {}", tr("字节", "bytes")), cx)
                .absolute()
                .bottom(px(6.))
                .right(px(10.))
                .text_size(type_size(11.))
                .when(bytes > limit, |d| {
                    d.text_color(rgb(theme::colors(cx).error))
                });
            let input = if enabled {
                form_textarea(area, cx, |editor| {
                    editor
                        .aria_label(label)
                        .context_menu(text_context(cx, area.clone()))
                })
                .when(bytes == 0, |frame| {
                    frame.child(
                        description(hint, cx)
                            .absolute()
                            .top(px(8.))
                            .left(px(8.))
                            .right(px(8.)),
                    )
                })
            } else {
                e_native_ui::components::input::disabled_field(cx)
                    .p(px(8.))
                    .child(
                        div()
                            .line_clamp(7)
                            .overflow_hidden()
                            .child(area.read(cx).value().to_string()),
                    )
            };
            let heading = row()
                .gap(px(8.))
                .flex_wrap()
                .child(label)
                .child(description(scope, cx).text_size(type_size(11.)));
            fields = fields.child(
                field(heading)
                    .gap(px(8.))
                    .when(!enabled, |d| d.opacity(0.55))
                    .when(narrow, |d| d.w_full())
                    .when(!narrow, |d| d.flex_1())
                    .child(
                        input
                            .relative()
                            .flex_grow(1.)
                            .min_h(type_size(104.))
                            .pb(type_size(26.))
                            .child(counter),
                    ),
            );
        }
        fields
    }

    fn prompt_save_row(&self, busy: bool, w: &mut Window, cx: &Cx) -> Div {
        let editor = &self.prompts;
        let saving = editor.pending == Some(Change::Text);
        let label = if saving {
            tr("保存中…", "Saving…")
        } else {
            tr("保存", "Save")
        };
        let dirty = editor.dirty(cx);
        let save = if !busy && dirty {
            button(w, cx, "prompts-save")
                .min_w(px(64.))
                .justify_center()
                .child(label)
                .on_click(click(cx, |s, _, cx| s.save_prompts(Change::Text, cx)))
                .into_any_element()
        } else {
            disabled_button(cx, label).min_w(px(64.)).into_any_element()
        };
        row()
            .flex_wrap()
            .gap(px(10.))
            .child(save)
            .when(dirty && !saving, |r| {
                r.child(
                    description(tr("有未保存的更改", "Unsaved changes"), cx)
                        .text_size(type_size(12.)),
                )
            })
    }

    fn prompt_templates(&self, w: &mut Window, cx: &Cx) -> Div {
        let editor = &self.prompts;
        let (icon, label) = if editor.preview {
            (Glyph::ChevronDown, tr("收起原文", "Hide templates"))
        } else {
            (Glyph::ChevronRight, tr("查看内置原文", "View templates"))
        };
        let mut body = surface::list().child(
            row().child(
                ghost_button(w, cx, "prompts-preview")
                    .ml(px(-8.))
                    .child(guidance_label(icon, label))
                    .on_click(click(cx, |s, _, _| s.prompts.preview = !s.prompts.preview)),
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
