use super::*;
#[cfg(test)]
mod tests;
use crate::{
    i18n::{action_name, scope_name},
    shortcuts::{Capture, Field},
};
use e_native_ui::components::{popup::OptionsPopup, shortcut::keycap};

struct ShortcutList {
    fields: std::rc::Rc<[(usize, Field)]>,
    draft: e_frontend::key_mapping::KeyMapping,
    typography: typography::Typography,
    language: Language,
    narrow: bool,
    state: ListState,
}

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
                        if matches!(s.menu, Some((Menu::Settings, _))) && s.menu_index == KEYS {
                            s.shortcuts.error = Some(e.to_string());
                        } else {
                            s.local_error(e.to_string());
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
            menu_option(
                tr("重置", "Reset"),
                None,
                MenuMark::Icon(Glyph::RotateCcw),
                w,
                cx,
            ),
            menu_option(
                tr("禁用", "Disable"),
                None,
                MenuMark::Icon(Glyph::Ban),
                w,
                cx,
            ),
        ];
        for key in self.shortcuts.draft.bindings(scope, action) {
            options.push(menu_option(
                tr("移除快捷键", "Remove shortcut"),
                Some(&key.to_string()),
                MenuMark::Icon(Glyph::Close),
                w,
                cx,
            ));
        }
        Some(
            options_popup("shortcut-options", options, menu.opened, Some(menu.index))
                .at(menu.anchor)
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
        let gap = px(if narrow { 4. } else { 8. });
        let mut keys = row().min_w_0().flex_wrap().justify_end().gap(gap);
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
                keycap(cap, key.to_string(), amount, cx)
                    .min_h(px(24.))
                    .rounded(px(theme::radius(cx).sm.into()))
                    .text_size(mono(cx, 11.))
                    .bg(rgb(c.background).blend(rgb(c.active).opacity(amount)))
                    .border_color(rgb(c.accent).opacity(amount))
                    .tooltip(e_native_ui::components::tooltip(tr(
                        "点击替换快捷键",
                        "Click to replace shortcut",
                    )))
                    .on_click(click(cx, move |s, w, cx| {
                        s.record_key(field, Some(i), w, cx)
                    })),
            );
        }
        let action_size = px(26.);
        let controls = row()
            .gap(gap)
            .flex_none()
            .child(
                tool(w, cx, "add", Glyph::Plus, tr("添加快捷键", "Add shortcut"))
                    .map_button(|b| b.min_w(action_size).min_h(action_size))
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
                .map_button(|b| b.min_w(action_size).min_h(action_size))
                .on_click(click(cx, move |s, w, cx| {
                    w.focus(&s.focus, cx);
                    s.shortcut_menu = Some(ShortcutMenu {
                        field,
                        anchor: w.mouse_position(),
                        index: 0,
                        opened: Instant::now(),
                    });
                })),
            );
        r.w_full()
            .flex_none()
            .text_size(type_size(14.))
            .min_h(surface::ROW_HEIGHT)
            .px(surface::INSET)
            .gap(gap)
            .rounded(px(theme::radius(cx).md.into()))
            .bg(rgb(c.hover).opacity(over * 0.65))
            .when(narrow, |r| r.flex_col().items_start())
            .child(
                row()
                    .relative()
                    .when(narrow, |r| r.w_full())
                    .when(!narrow, |r| r.flex_1())
                    .min_w_0()
                    .when(changed, |r| {
                        r.child(
                            div()
                                .absolute()
                                .left(-surface::INSET / 2. - px(3.))
                                .size(px(6.))
                                .rounded_full()
                                .bg(rgb(c.accent)),
                        )
                    })
                    .child(div().min_w_0().child(action_name(action))),
            )
            .child(
                row()
                    .when(narrow, |r| r.w_full())
                    .when(!narrow, |r| r.max_w(relative(0.65)))
                    .min_w_0()
                    .justify_end()
                    .gap(gap)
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
                    .child(div().h(type_size(32.)).children(active.then(|| {
                        button(w, cx, "cancel-capture")
                            .child(tr("取消录入", "Cancel recording"))
                            .on_click(click(cx, |s, _, _| s.shortcuts.capture = None))
                    }))),
            )
    }

    fn shortcut_list(&self, narrow: bool, w: &mut Window, cx: &Cx) -> AnyElement {
        let query = self.key_filter.read(cx).value().trim().to_lowercase();
        let mut fields = Vec::new();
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
            fields.push((index, field));
        }
        if fields.is_empty() {
            return div()
                .flex_1()
                .py(px(20.))
                .text_center()
                .text_color(rgb(theme::colors(cx).text_secondary))
                .child(tr("未找到匹配的操作", "No matching actions"))
                .into_any_element();
        }
        let fields: std::rc::Rc<[_]> = fields.into();
        let state = w.with_global_id("key-rows".into(), |id, w| {
            w.with_element_state(id, |old: Option<ShortcutList>, _| {
                let draft = &self.shortcuts.draft;
                let typography = typography::current(cx);
                let state = if let Some(old) = old.filter(|old| old.fields == fields) {
                    if old.draft != *draft
                        || old.typography != *typography
                        || old.language != self.language
                        || old.narrow != narrow
                    {
                        old.state.remeasure();
                    }
                    old.state
                } else {
                    // Unmeasured items have zero height after a width change. Keep a
                    // page measured so a large wheel delta can reach the next page.
                    ListState::new(fields.len(), ListAlignment::Top, px(560.))
                };
                (
                    state.clone(),
                    ShortcutList {
                        fields: fields.clone(),
                        draft: draft.clone(),
                        typography: typography.clone(),
                        language: self.language,
                        narrow,
                        state,
                    },
                )
            })
        });
        let owner = cx.weak_entity();
        list(state, move |i, w, cx| {
            let (index, field @ (scope, _)) = fields[i];
            let heading = i == 0 || (fields[i - 1].1).0 != scope;
            let last = i + 1 == fields.len() || (fields[i + 1].1).0 != scope;
            owner
                .update(cx, |s, cx| {
                    w.with_element_namespace(("shortcut", index), |w| {
                        column()
                            .w_full()
                            .when(heading, |r| {
                                r.child(
                                    section(scope_name(scope), cx)
                                        .when(i != 0, |r| r.mt(px(12.)))
                                        .mb(px(8.)),
                                )
                            })
                            .child(
                                surface::group_item(heading, last, surface::INSET, cx)
                                    .child(s.shortcut_row(index, field, narrow, w, cx)),
                            )
                            .into_any_element()
                    })
                })
                .unwrap_or_else(|_| div().into_any_element())
        })
        .flex_1()
        .w_full()
        .min_h_0()
        .into_any_element()
    }

    pub(super) fn shortcut_editor(&self, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let c = theme::colors(cx);
        let rows = self.shortcut_list(narrow, w, cx);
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
            .gap(surface::HEADER_GAP)
            .child(
                row()
                    .flex_none()
                    .gap(px(12.))
                    .child(div().min_w_0().flex_1().child(search_field(
                        &self.key_filter,
                        tr("搜索操作或快捷键", "Find an action or shortcut"),
                        cx,
                        |input| input.context_menu(text_context(cx, self.key_filter.clone())),
                    )))
                    .child(
                        tool(
                            w,
                            cx,
                            "reload-keys",
                            Glyph::RefreshCw,
                            tr("重新加载", "Reload"),
                        )
                        .map_button(|b| {
                            b.min_w(surface::CONTROL_HEIGHT)
                                .min_h(surface::CONTROL_HEIGHT)
                        })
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
                .child(if dirty && !self.shortcuts.busy {
                    button_with(w, cx, "save-keys", Variant::Primary)
                        .child(tr("保存更改", "Save changes"))
                        .on_click(click(cx, Self::save_shortcuts))
                        .into_any_element()
                } else {
                    disabled_button(cx, tr("保存更改", "Save changes")).into_any_element()
                }),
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
