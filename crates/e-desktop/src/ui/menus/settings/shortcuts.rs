use super::*;
#[cfg(test)]
mod tests;
use crate::{
    i18n::{action_name, scope_name},
    shortcuts::{Capture, Field},
};

#[derive(Clone, Copy)]
pub(crate) struct ShortcutMenu {
    field: Field,
    anchor: Point<Pixels>,
    index: usize,
    opened: Instant,
}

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
            let _ = view.update_in(cx, |s, _, cx| {
                s.shortcuts.busy = false;
                match result {
                    Ok(()) => {
                        s.shortcuts.published();
                        s.refresh_key_hints();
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

    fn apply_shortcut_option(&mut self, index: usize) {
        let Some(menu) = self.shortcut_menu.take() else {
            return;
        };
        let (scope, action) = menu.field;
        let mut keys = self.shortcuts.draft.bindings(scope, action).to_vec();
        let binding = match index {
            0 => None,
            1 => Some(&[][..]),
            i if i - 2 < keys.len() => {
                keys.remove(i - 2);
                Some(keys.as_slice())
            }
            _ => return,
        };
        self.shortcuts.error = self
            .shortcuts
            .stage(menu.field, binding)
            .err()
            .map(|e| e.to_string());
    }

    pub(in crate::ui::menus) fn shortcut_menu_key(&mut self, event: &KeyDownEvent) {
        let Some(menu) = &mut self.shortcut_menu else {
            return;
        };
        let (scope, action) = menu.field;
        let count = self.shortcuts.draft.bindings(scope, action).len() + 2;
        let index = menu.index;
        match event.keystroke.key.as_str() {
            "up" => menu.index = (index + count - 1) % count,
            "down" => menu.index = (index + 1) % count,
            "escape" if !event.is_held => self.shortcut_menu = None,
            "enter" if !event.is_held => self.apply_shortcut_option(index),
            _ => (),
        }
    }

    pub(super) fn shortcut_popup(&self, w: &Window, cx: &Cx) -> Option<OptionsPopup> {
        let menu = self.shortcut_menu?;
        let (scope, action) = menu.field;
        let mut options = vec![
            PopupOption::new(tr("重置", "Reset")).icon(Icon::new(Glyph::RotateCcw)),
            PopupOption::new(tr("禁用", "Disable")).icon(Icon::new(Glyph::Ban)),
        ];
        for key in self.shortcuts.draft.bindings(scope, action) {
            options.push(
                PopupOption::new(tr("移除快捷键", "Remove shortcut"))
                    .with_keys(key.to_string(), w, cx)
                    .icon(Icon::new(Glyph::Close)),
            );
        }
        Some(
            OptionsPopup::new("shortcut-options", options)
                .opened_at(menu.opened)
                .at(menu.anchor)
                .highlighted(menu.index)
                .on_select(cx.listener(|s, i: &usize, _, cx| {
                    s.apply_shortcut_option(*i);
                    cx.notify();
                }))
                .on_dismiss(cx.listener(|s, _, _, cx| {
                    s.shortcut_menu = None;
                    cx.notify();
                })),
        )
    }

    fn shortcut_row(
        &self,
        index: usize,
        field: Field,
        narrow: bool,
        w: &mut Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        let (scope, action) = field;
        let c = theme::colors(cx);
        let bindings = self.shortcuts.draft.bindings(scope, action);
        let changed = bindings != self.shortcuts.active.bindings(scope, action);
        let (r, over) = interactive(("binding", index), w, cx);
        let mut keys = row().min_w_0().flex_wrap().justify_end().gap(px(5.));
        if bindings.is_empty() {
            keys = keys.child(
                div()
                    .text_size(type_size(12.))
                    .text_color(rgb(c.text_muted))
                    .child(tr("已禁用", "Disabled")),
            );
        }
        for (i, key) in bindings.iter().enumerate() {
            let (cap, amount) = interactive(("replace", i), w, cx);
            keys = keys.child(
                cap.min_h(px(23.))
                    .px(px(7.))
                    .cursor_pointer()
                    .rounded(px(theme::radius(cx).xs.into()))
                    .bg(mix(c.panel, c.active, amount))
                    .border_1()
                    .border_color(mix(c.border, c.accent, amount))
                    .font(mono_font(cx))
                    .text_size(mono(cx, 12.))
                    .text_color(rgb(c.text))
                    .child(key.to_string())
                    .tooltip(|w, cx| {
                        component::tooltip::Tooltip::new(tr(
                            "点击替换快捷键",
                            "Click to replace shortcut",
                        ))
                        .build(w, cx)
                    })
                    .on_click(click(cx, move |s, w, cx| {
                        s.record_key(field, Some(i), w, cx)
                    })),
            );
        }
        let controls = row()
            .w(px(52.))
            .flex_none()
            .opacity(over)
            .when(over > 0., |r| {
                r.child(
                    tool(w, cx, "add", Glyph::Plus, tr("添加快捷键", "Add shortcut"))
                        .on_click(click(cx, move |s, w, cx| s.record_key(field, None, w, cx))),
                )
                .child(
                    tool(
                        w,
                        cx,
                        "more",
                        Glyph::Ellipsis,
                        tr("更多操作", "More actions"),
                    )
                    .on_click(click(cx, move |s, w, cx| {
                        w.focus(&s.focus, cx);
                        s.shortcut_menu = Some(ShortcutMenu {
                            field,
                            anchor: w.mouse_position(),
                            index: 0,
                            opened: Instant::now(),
                        });
                    })),
                )
            });
        r.w_full()
            .flex_none()
            .min_h(px(36.))
            .py(px(4.))
            .px(px(6.))
            .gap(px(6.))
            .rounded(px(theme::radius(cx).sm.into()))
            .bg(rgb(c.hover).opacity(over * 0.65))
            .when(narrow, |r| r.flex_col().items_start())
            .child(
                row()
                    .w(relative(if narrow { 1. } else { 0.38 }))
                    .min_w_0()
                    .gap(px(7.))
                    .child(
                        div()
                            .size(px(5.))
                            .flex_none()
                            .rounded_full()
                            .when(changed, |r| r.bg(rgb(c.accent))),
                    )
                    .child(div().flex_1().min_w_0().child(action_name(action))),
            )
            .child(
                row()
                    .when(narrow, |r| r.w_full())
                    .when(!narrow, |r| r.flex_1())
                    .min_w_0()
                    .justify_end()
                    .gap(px(8.))
                    .child(keys)
                    .child(controls),
            )
    }

    fn capture_overlay(
        &self,
        capture: Capture,
        t: f32,
        active: bool,
        w: &mut Window,
        cx: &Cx,
    ) -> Div {
        let c = theme::colors(cx);
        row()
            .absolute()
            .inset_0()
            .when(active, |r| r.occlude())
            .bg(rgb(0x000000).opacity(0.4 * t))
            .justify_center()
            .px(px(12.))
            .child(
                column()
                    .relative()
                    .top(px(6. * (1. - t)))
                    .opacity(if active { 0.6 + 0.4 * t } else { t })
                    .max_w_full()
                    .px(px(22.))
                    .py(px(16.))
                    .items_center()
                    .gap(px(10.))
                    .bg(rgb(c.panel))
                    .shadow_lg()
                    .inset_stroke(cx)
                    .rounded(px(theme::radius(cx).lg.into()))
                    .child(
                        row()
                            .gap(px(8.))
                            .text_color(rgb(c.accent))
                            .child(glyph(Glyph::Keyboard, 18.))
                            .child(action_name(capture.field.1)),
                    )
                    .child(div().text_center().text_size(type_size(13.)).child(tr(
                        "请按下组合键。Esc 也会被录入。",
                        "Press a shortcut. Esc is recorded too.",
                    )))
                    .child(div().h(px(28.)).children(active.then(|| {
                        button(w, cx, "cancel-capture")
                            .bg(rgb(c.surface))
                            .child(tr("取消录入", "Cancel recording"))
                            .on_click(click(cx, |s, _, _| s.shortcuts.capture = None))
                    }))),
            )
    }

    pub(super) fn shortcut_editor(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let query = self.key_filter.read(cx).value().trim().to_lowercase();
        let mut rows = column().id("key-rows").flex_1().overflow_y_scroll();
        let mut previous = None;
        for (index, field @ (scope, action)) in self.shortcuts.draft.entries().enumerate() {
            if !query.is_empty()
                && !format!(
                    "{} {} {}.{} {}",
                    action_name(action),
                    scope_name(scope),
                    scope.name(),
                    action.name(),
                    self.shortcuts.draft.label(scope, action)
                )
                .to_lowercase()
                .contains(&query)
            {
                continue;
            }
            if previous != Some(scope) {
                rows = rows.child(
                    section(scope_name(scope), cx)
                        .when(previous.is_some(), |r| r.mt(px(12.)))
                        .mb(px(3.)),
                );
                previous = Some(scope);
            }
            rows = rows.child(w.with_element_namespace(("shortcut", index), |w| {
                self.shortcut_row(index, field, narrow, w, cx)
            }));
        }
        if previous.is_none() {
            rows = rows.child(
                div()
                    .py(px(20.))
                    .text_center()
                    .text_color(rgb(c.text_secondary))
                    .child(tr("未找到匹配的操作", "No matching actions")),
            );
        }
        let dirty = self.shortcuts.dirty();
        let status = if self.shortcuts.busy {
            tr("正在保存…", "Saving…")
        } else if dirty {
            tr("有未保存的更改", "Unsaved changes")
        } else {
            tr("已应用", "Applied")
        };
        let mut body = column()
            .relative()
            .flex_1()
            .gap(px(10.))
            .child(
                row()
                    .flex_none()
                    .gap(px(8.))
                    .child(div().min_w_0().flex_1().child(text_input(
                        &self.key_filter,
                        tr("搜索操作或快捷键", "Find an action or shortcut"),
                        InputSize::default(),
                        cx,
                        |input| input,
                    )))
                    .child(
                        tool(
                            w,
                            cx,
                            "reload-keys",
                            Glyph::RefreshCw,
                            tr("重新加载", "Reload"),
                        )
                        .on_click(click(cx, |s, _, _| {
                            match s.shortcuts.reload() {
                                Ok(()) => s.refresh_key_hints(),
                                Err(e) => s.shortcuts.error = Some(e.to_string()),
                            }
                        })),
                    ),
            )
            .child(rows);
        if let Some(error) = &self.shortcuts.error {
            body = body.child(
                div()
                    .id("shortcut-error")
                    .max_h(px(72.))
                    .overflow_y_scroll()
                    .text_size(type_size(13.))
                    .text_color(rgb(c.error))
                    .child(error.clone()),
            );
        }
        body = body.child(
            row()
                .flex_none()
                .border_t_1()
                .border_color(rgb(c.border))
                .pt(px(12.))
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(type_size(12.))
                        .text_color(rgb(if dirty { c.accent } else { c.text_secondary }))
                        .child(status),
                )
                .when(dirty, |r| {
                    r.child(
                        button(w, cx, "discard-keys")
                            .child(tr("放弃更改", "Discard"))
                            .on_click(click(cx, |s, _, _| s.shortcuts.discard())),
                    )
                })
                .child(
                    button(w, cx, "save-keys")
                        .min_h(px(31.))
                        .px(px(12.))
                        .child(tr("保存更改", "Save changes"))
                        .when(dirty, |b| {
                            b.bg(rgb(c.accent))
                                .text_color(rgb(c.panel))
                                .on_click(click(cx, Self::save_shortcuts))
                        })
                        .when(!dirty, |b| {
                            b.cursor_default()
                                .bg(rgb(c.panel))
                                .text_color(rgb(c.text_muted))
                        }),
                ),
        );
        if let Some((capture, t, active)) =
            effects::presence("shortcut-recorder", self.shortcuts.capture, 150., w, cx)
        {
            body = body.child(self.capture_overlay(capture, t, active, w, cx));
        } else if self.shortcuts.busy {
            body = body.child(div().absolute().inset_0().occlude());
        }
        body
    }
}
