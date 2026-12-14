use super::*;
use crate::desktop::QueueEdit;
use e_runtime::prompt_queue::PromptDelivery;
use yummy_gpui::kit::component::input::TextareaState;

pub(super) fn strip(k: Key, c: &Chat, w: &mut Window, cx: &Cx) -> Div {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    let mut strip = column()
        .flex_shrink_0()
        .gap(px(6.))
        .text_size(type_size(13.))
        .text_color(rgb(colors.text_secondary));
    if !c.waiting.is_empty() {
        let mut rows = column()
            .id(("waiting", k))
            .max_h(type_size(128.))
            .overflow_y_scroll();
        for target in &c.waiting {
            let entry = &target.entry;
            let (line, hover) = interactive(("queued", entry.id), w, cx);
            let mut line = line
                .w_full()
                .flex_shrink_0()
                .h(type_size(32.))
                .gap(px(8.))
                .pl(px(12.))
                .pr(px(4.))
                .rounded(px(radius.md.into()))
                .bg(rgb(colors.hover).opacity(hover * 0.6))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(type_size(16.))
                        .text_color(rgb(colors.accent))
                        .child(match entry.delivery {
                            PromptDelivery::Asap => "⌁",
                            PromptDelivery::AfterTurn => "○",
                        }),
                );
            if entry.agent_transition {
                line = line.child(
                    div()
                        .flex_shrink_0()
                        .child(format!("↱ {}", entry.route.backend.name())),
                );
            }
            line = line.child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(target.preview.clone()),
            );
            if c.controller && entry.editable() && c.queue_edit.is_none() {
                let target = target.clone();
                line = line.child(
                    div().flex_shrink_0().opacity(hover).child(
                        tool(
                            w,
                            cx,
                            ("edit-queued", entry.id),
                            Glyph::Pencil,
                            tr("编辑排队消息", "Edit queued message"),
                        )
                        .on_click(click(cx, move |s, w, cx| {
                            let Some(chat) = s.chats.get_mut(&k) else {
                                return;
                            };
                            if chat.queue_edit.is_some()
                                || !chat.controller
                                || !chat.waiting.iter().any(|item| item.same_revision(&target))
                            {
                                return;
                            }
                            let editor = cx.new(|cx| {
                                TextareaState::new(w, cx)
                                    .auto_grow(1, 5)
                                    .default_value(target.entry.text.clone())
                            });
                            cx.focus_view(&editor, w);
                            chat.queue_edit = Some(QueueEdit {
                                target: target.clone(),
                                editor,
                                saving: false,
                                error: None,
                            });
                        })),
                    ),
                );
            }
            rows = rows.child(line);
        }
        strip = strip.child(rows);
    }
    let Some(edit) = &c.queue_edit else {
        return strip;
    };
    let current = c.controller
        && c.waiting
            .iter()
            .any(|item| item.same_revision(&edit.target));
    let mut panel = column()
        .p(px(10.))
        .gap(px(6.))
        .rounded(px(radius.lg.into()))
        .bg(rgb(colors.surface))
        .inset_stroke(cx)
        .text_color(rgb(colors.text))
        .child(
            Textarea::new(&edit.editor)
                .context_menu(menus::text_context(cx))
                .appearance(false)
                .bordered(false),
        );
    if let Some(error) = &edit.error {
        panel = panel.child(div().text_color(rgb(colors.error)).child(error.clone()));
    } else if !current && !edit.saving {
        panel = panel.child(tr(
            "消息已更改或无法编辑。可复制此处的修改。",
            "Message changed or no longer editable. You can copy your changes.",
        ));
    }
    let mut actions = row().justify_end().gap(px(6.));
    if edit.saving {
        actions = actions.child(tr("正在保存…", "Saving…"));
    } else {
        actions = actions.child(
            button(w, cx, ("discard-edit", k))
                .child(tr("取消", "Cancel"))
                .on_click(click(cx, move |s, _, _| {
                    if let Some(chat) = s.chats.get_mut(&k)
                        && chat.queue_edit.as_ref().is_some_and(|e| !e.saving)
                    {
                        chat.queue_edit = None;
                    }
                })),
        );
        if current {
            actions = actions.child(
                button(w, cx, ("save-edit", k))
                    .text_color(rgb(colors.accent))
                    .child(tr("保存", "Save"))
                    .on_click(click(cx, move |s, _, cx| {
                        let Some(edit) = s
                            .chats
                            .get(&k)
                            .and_then(|chat| chat.queue_edit.as_ref())
                            .filter(|e| !e.saving)
                        else {
                            return;
                        };
                        let text = edit.editor.read(cx).value().to_string();
                        if s.dispatch(Command::Edit(k, edit.target.clone(), text)) {
                            let edit = s.chats.get_mut(&k).unwrap().queue_edit.as_mut().unwrap();
                            edit.saving = true;
                            edit.error = None;
                        }
                    })),
            );
        }
    }
    strip.child(panel.child(actions))
}
