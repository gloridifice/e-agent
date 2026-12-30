use super::*;
use crate::desktop::QueueEdit;
use e_native_ui::components::{
    action::{Variant, button_with, tool_with_hover},
    input::embedded_textarea,
};
use e_runtime::prompt_queue::PromptDelivery;

pub(super) fn strip(k: Key, c: &Chat, w: &mut Window, cx: &Cx) -> Option<Div> {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    let mut strip = column()
        .flex_shrink_0()
        .gap(px(6.))
        .text_size(type_size(13.))
        .text_color(rgb(colors.text_secondary));
    let outbox = &c.composer.outbox;
    let local_key = |token: usize| ("outgoing-queued", token as u64);
    let shown = c
        .session
        .waiting
        .iter()
        .filter(|q| c.transcript.in_waiting_strip(&q.entry))
        .map(|q| {
            let entry = &q.entry;
            (
                outbox
                    .waiting_token(entry.id)
                    .map_or(("queued-exit", entry.id), local_key),
                (
                    Some(entry.id),
                    entry.delivery,
                    entry.agent_transition.then_some(entry.route.backend),
                    SharedString::from(q.preview.clone()),
                ),
            )
        });
    let pending = outbox.entries.iter().filter_map(|entry| {
        let preview = entry.waiting_preview.clone()?;
        Some((
            local_key(entry.token),
            (None, entry.delivery, None, preview),
        ))
    });
    let mut slots = effects::slots(("waiting-motion", k), shown.chain(pending), true, w, cx);
    slots.retain(|slot| slot.active || slot.data.0.is_some());
    let has_rows = !slots.is_empty();
    if has_rows {
        let mut rows = column()
            .id(("waiting", k))
            .max_h(type_size(STRIP_ROW_HEIGHT) * 4.)
            .overflow_y_scroll();
        for slot in slots {
            let (submission, delivery, transition, preview) = slot.data;
            let target = submission.filter(|_| slot.active);
            let (line, hover) = if let Some(id) = target {
                w.with_element_namespace(k, |w| interactive(("queued", id), w, cx))
            } else {
                (row().id(slot.key), 0.)
            };
            let mut line = line
                .w_full()
                .flex_shrink_0()
                .h(type_size(STRIP_ROW_HEIGHT))
                .text_size(type_size(12.))
                .pl(px(content::ACTIVITY_PADDING))
                .pr(px(4.))
                .rounded(px(radius.md.into()))
                .bg(rgb(colors.hover).opacity(hover * 0.6))
                .child(content::activity_icon(
                    div()
                        .flex_none()
                        .text_center()
                        .text_size(type_size(14.))
                        .text_color(rgb(colors.accent))
                        .child(match delivery {
                            PromptDelivery::Asap => "⌁",
                            PromptDelivery::AfterTurn => "○",
                        }),
                    cx,
                ));
            if let Some(agent) = transition {
                line = line.child(
                    div()
                        .flex_shrink_0()
                        .mr(px(8.))
                        .child(format!("↱ {}", agent.display_name())),
                );
            }
            line = line.child(div().min_w_0().flex_1().truncate().child(preview));
            if let Some(id) = target
                && let Some(actions) = actions(k, c, id, hover, w, cx)
            {
                line = line.child(actions.ml(px(8.)));
            }
            rows = rows.child(
                div()
                    .flex_none()
                    .overflow_hidden()
                    .opacity(slot.opacity)
                    .h(type_size(STRIP_ROW_HEIGHT) * slot.extent)
                    .child(line),
            );
        }
        strip = strip.child(rows);
    }
    editor(k, c, strip, has_rows, w, cx)
}

pub(crate) fn steering_bubble(
    k: Key,
    c: &Chat,
    id: u64,
    bubble: Stateful<Div>,
    w: &mut Window,
    cx: &Cx,
) -> Stateful<Div> {
    let (line, hover) = w.with_element_namespace(k, |w| interactive(("queued", id), w, cx));
    let buttons = actions(k, c, id, hover, w, cx).map(|actions| {
        actions
            .absolute()
            .right(relative(1.))
            .mr(px(4.))
            .bottom(px(12.))
    });
    line.w_full()
        .justify_end()
        .child(bubble.relative().children(buttons))
}

fn actions(k: Key, c: &Chat, id: u64, hover: f32, w: &mut Window, cx: &Cx) -> Option<Div> {
    if !c.session.controller || c.composer.queue_edit.is_some() {
        return None;
    }
    let colors = crate::theme::colors(cx);
    let target = c.session.waiting.iter().find(|q| q.entry.id == id)?;
    let remove = target.clone();
    let target = target.clone();
    let editable = target.entry.editable();
    let actions = row()
        .flex_shrink_0()
        .w(px(if editable { 52. } else { 26. }));
    Some(actions.opacity(hover).when(hover > 0., |r| {
        r.when(editable, |r| {
            r.child(
                tool(
                    w,
                    cx,
                    SharedString::from(format!("edit-queued-{k}-{id}")),
                    Glyph::Pencil,
                    tr("编辑排队消息", "Edit queued message"),
                )
                .on_click(click(cx, move |s, w, cx| {
                    let Some(chat) = s.chats.get_mut(&k) else {
                        return;
                    };
                    if chat.composer.queue_edit.is_some()
                        || !chat.session.controller
                        || !chat
                            .session
                            .waiting
                            .iter()
                            .any(|item| item.same_revision(&target))
                    {
                        return;
                    }
                    let draft = citations::editable(&target.entry.text, &chat.session.info.id);
                    let editor = cx.new(|cx| {
                        let mut field = crate::ui::composer::token_editor(w, cx).auto_grow(1, 5);
                        field.set_value(draft, w, cx);
                        field
                    });
                    cx.focus_view(&editor, w);
                    chat.composer.queue_edit = Some(QueueEdit {
                        target: target.clone(),
                        editor,
                        saving: false,
                        error: None,
                    });
                })),
            )
        })
        .child(
            tool_with_hover(
                w,
                cx,
                SharedString::from(format!("remove-queued-{k}-{id}")),
                Glyph::Close,
                tr("取消排队", "Remove from queue"),
                colors.error,
            )
            .on_click(click(cx, move |s, _, _| {
                s.dispatch(Command::RemoveQueued(k, remove.clone()));
            })),
        )
    }))
}

fn editor(k: Key, c: &Chat, strip: Div, has_rows: bool, w: &mut Window, cx: &Cx) -> Option<Div> {
    let colors = crate::theme::colors(cx);
    let Some(edit) = &c.composer.queue_edit else {
        return has_rows.then_some(strip);
    };
    let current = c.session.controller
        && c.session
            .waiting
            .iter()
            .any(|item| item.same_revision(&edit.target));
    let mut panel = column()
        .p(px(10.))
        .gap(px(6.))
        .raised(cx)
        .text_color(rgb(colors.text))
        .child(
            embedded_textarea(&edit.editor)
                .context_menu(menus::text_context(cx, edit.editor.clone()))
                .on_token_hover(citations::token_hover(k, edit.editor.clone(), cx))
                .on_token_click(citations::token_click(k, edit.editor.clone(), cx))
                .token(|token, _, cx| {
                    citations::chip(
                        token.token().label().clone(),
                        token.line_height(),
                        token.available_width(),
                        token.is_selected(),
                        true,
                        cx,
                    )
                }),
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
                        && chat.composer.queue_edit.as_ref().is_some_and(|e| !e.saving)
                    {
                        chat.composer.queue_edit = None;
                    }
                })),
        );
        if current {
            actions = actions.child(
                button_with(w, cx, ("save-edit", k), Variant::Primary)
                    .child(tr("保存", "Save"))
                    .on_click(click(cx, move |s, _, cx| {
                        let Some(edit) = s
                            .chats
                            .get(&k)
                            .and_then(|chat| chat.composer.queue_edit.as_ref())
                            .filter(|e| !e.saving)
                        else {
                            return;
                        };
                        let Some(text) = citations::submitted_queued(
                            &edit.editor.read(cx).content(),
                            &s.chats[&k].session.info.id,
                            &edit.target.entry.text,
                        ) else {
                            s.input_error(
                                k,
                                tr("引用内容过长", "Reply references exceed the size limit"),
                            );
                            return;
                        };
                        if s.dispatch(Command::Edit(k, edit.target.clone(), text)) {
                            let edit = s
                                .chats
                                .get_mut(&k)
                                .unwrap()
                                .composer
                                .queue_edit
                                .as_mut()
                                .unwrap();
                            edit.saving = true;
                            edit.error = None;
                        }
                    })),
            );
        }
    }
    Some(strip.child(panel.child(actions)))
}
