use super::*;
#[cfg(test)]
mod tests;
use crate::{
    i18n::{action_name, scope_name},
    shortcuts::{Capture, Field},
};

impl Desktop {
    fn save_shortcuts(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.shortcuts.busy || !self.shortcuts.dirty() {
            return;
        }
        let request = match self.shortcuts.write_request() {
            Ok(request) => request,
            Err(e) => {
                self.shortcuts.error = Some(e.to_string());
                return;
            }
        };
        self.shortcuts.busy = true;
        cx.spawn_in(w, async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { request.save() })
                .await;
            let _ = view.update_in(cx, |s, w, cx| {
                s.shortcuts.busy = false;
                match result {
                    Ok(()) => {
                        s.shortcuts.published();
                        s.refresh_key_hints(w, cx);
                    }
                    Err(e) => {
                        s.shortcuts.error = Some(e.to_string());
                        if !matches!(s.menu, Some((Menu::Settings, _))) {
                            s.error = s.shortcuts.error.clone();
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn record_key(&mut self, field: Field, replace: Option<usize>, w: &mut Window, cx: &mut Cx) {
        w.focus(&self.focus, cx);
        self.shortcuts.error = None;
        self.shortcuts.capture = Some(Capture { field, replace });
    }

    fn shortcut_row(&self, index: usize, field: Field, w: &mut Window, cx: &Cx) -> Div {
        let (scope, action) = field;
        let colors = theme::colors(cx);
        let bindings = self.shortcuts.draft.bindings(scope, action);
        let changed = bindings != self.shortcuts.active.bindings(scope, action);
        let mut buttons = row().flex_wrap().gap(px(4.));
        if bindings.is_empty() {
            buttons = buttons.child(
                div()
                    .text_color(rgb(colors.text_muted))
                    .child(tr("已禁用", "Disabled")),
            );
        }
        for (i, key) in bindings.iter().enumerate() {
            buttons = buttons.child(
                row()
                    .flex_none()
                    .rounded(px(theme::radius(cx).sm.into()))
                    .bg(rgb(colors.panel))
                    .child(
                        button(w, cx, ("replace", i))
                            .font(mono_font(cx))
                            .child(key.to_string())
                            .on_click(click(cx, move |s, w, cx| {
                                s.record_key(field, Some(i), w, cx)
                            })),
                    )
                    .child(
                        tool(
                            w,
                            cx,
                            ("remove", i),
                            Glyph::Close,
                            tr("移除此快捷键", "Remove shortcut"),
                        )
                        .on_click(click(cx, move |s, _, _| {
                            let mut keys = s.shortcuts.draft.bindings(scope, action).to_vec();
                            keys.remove(i);
                            s.shortcuts.error = s
                                .shortcuts
                                .stage(field, Some(&keys))
                                .err()
                                .map(|e| e.to_string());
                        })),
                    ),
            );
        }
        buttons = buttons
            .child(
                button(w, cx, "add")
                    .child(tr("+ 添加", "+ Add"))
                    .on_click(click(cx, move |s, w, cx| s.record_key(field, None, w, cx))),
            )
            .child(
                button(w, cx, "disable")
                    .child(tr("禁用", "Disable"))
                    .on_click(click(cx, move |s, _, _| {
                        s.shortcuts.error = s
                            .shortcuts
                            .stage(field, Some(&[]))
                            .err()
                            .map(|e| e.to_string());
                    })),
            )
            .child(
                button(w, cx, "reset")
                    .child(tr("重置", "Reset"))
                    .on_click(click(cx, move |s, _, _| {
                        s.shortcuts.error =
                            s.shortcuts.stage(field, None).err().map(|e| e.to_string());
                    })),
            );
        column()
            .flex_none()
            .w_full()
            .py(px(8.))
            .gap(px(5.))
            .child(
                row()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(changed, |el| el.text_color(rgb(colors.accent)))
                            .child(action_name(action)),
                    )
                    .child(
                        div()
                            .text_color(rgb(colors.text_secondary))
                            .child(scope_name(scope)),
                    ),
            )
            .child(div().id(("binding", index)).child(buttons))
    }

    pub(super) fn shortcut_editor(&self, w: &mut Window, cx: &Cx) -> Div {
        let colors = theme::colors(cx);
        let mut body = column().flex_1().gap(px(9.));
        if self.shortcuts.busy {
            return body.child(tr("正在保存…", "Saving…"));
        }
        if let Some(capture) = self.shortcuts.capture {
            return body
                .child(action_name(capture.field.1))
                .child(tr(
                    "请按下组合键。Esc 也会被录入。",
                    "Press a shortcut. Esc is recorded too.",
                ))
                .child(
                    row().child(
                        button(w, cx, "cancel-capture")
                            .bg(rgb(colors.panel))
                            .child(tr("取消录入", "Cancel recording"))
                            .on_click(click(cx, |s, _, _| s.shortcuts.capture = None)),
                    ),
                );
        }
        let query = self.key_filter.read(cx).value().trim().to_lowercase();
        let mut rows = column().id("key-rows").flex_1().overflow_y_scroll();
        let mut found = false;
        for (index, field @ (scope, action)) in self.shortcuts.draft.entries().enumerate() {
            let label = self.shortcuts.draft.label(scope, action);
            if !query.is_empty()
                && !format!(
                    "{} {} {}.{} {}",
                    action_name(action),
                    scope_name(scope),
                    scope.name(),
                    action.name(),
                    label
                )
                .to_lowercase()
                .contains(&query)
            {
                continue;
            }
            found = true;
            rows = rows.child(w.with_element_namespace(("shortcut", index), |w| {
                self.shortcut_row(index, field, w, cx)
            }));
        }
        if !found {
            rows = rows.child(tr("未找到匹配的操作", "No matching actions"));
        }
        let dirty = self.shortcuts.dirty();
        body = body.child(Input::new(&self.key_filter)).child(
            row()
                .flex_wrap()
                .gap(px(6.))
                .child(
                    button(w, cx, "save-keys")
                        .bg(rgb(colors.panel))
                        .when(dirty, |b| {
                            b.text_color(rgb(colors.accent))
                                .on_click(click(cx, Self::save_shortcuts))
                        })
                        .child(if dirty {
                            tr("保存更改", "Save changes")
                        } else {
                            tr("已应用", "Applied")
                        }),
                )
                .child(
                    button(w, cx, "reload-keys")
                        .child(tr("重新加载", "Reload"))
                        .on_click(click(cx, |s, w, cx| match s.shortcuts.reload() {
                            Ok(()) => s.refresh_key_hints(w, cx),
                            Err(e) => s.shortcuts.error = Some(e.to_string()),
                        })),
                )
                .when(dirty, |r| {
                    r.child(
                        button(w, cx, "discard-keys")
                            .child(tr("放弃更改", "Discard"))
                            .on_click(click(cx, |s, _, _| s.shortcuts.discard())),
                    )
                }),
        );
        if let Some(error) = &self.shortcuts.error {
            body = body.child(
                div()
                    .id("shortcut-error")
                    .max_h(px(82.))
                    .overflow_y_scroll()
                    .text_color(rgb(colors.error))
                    .child(format!("{}: {error}", tr("快捷键错误", "Shortcut error"))),
            );
        } else {
            body = body.child(div().text_color(rgb(colors.text_secondary)).child(tr(
                "点击快捷键替换。重置将继承通用设置或默认值。",
                "Click a shortcut to replace it. Reset inherits shared settings or defaults.",
            )));
        }
        body.child(rows)
    }
}
