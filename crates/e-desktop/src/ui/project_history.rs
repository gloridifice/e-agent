use super::*;
use chrono::{DateTime, Local, NaiveDate, Utc};
use e_native_ui::components::{
    action::{Variant, button_with},
    input::search_field,
};
use std::{cell::Cell, cmp::Reverse, path::Path, rc::Rc};
use yummy_gpui::kit::component::input::{InputEvent, InputState};

pub(crate) struct ProjectHistory {
    search: Entity<InputState>,
    scroll: UniformListScrollHandle,
    pub(super) confirm: Option<Key>,
}

impl ProjectHistory {
    pub(crate) fn new(w: &mut Window, cx: &mut Cx) -> Self {
        let search = cx.new(|cx| InputState::new(w, cx));
        cx.subscribe(&search, |s, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                s.project_history
                    .scroll
                    .0
                    .borrow()
                    .base_handle
                    .set_offset(Point::default());
                cx.notify();
            }
        })
        .detach();
        Self {
            search,
            scroll: UniformListScrollHandle::new(),
            confirm: None,
        }
    }
}

enum HistoryRow {
    Day(String),
    Session {
        key: Key,
        title: String,
        time: String,
        tip: String,
    },
}

impl Desktop {
    pub(super) fn history_trigger(&self, path: &Path, open: bool, w: &mut Window, cx: &Cx) -> Div {
        let path = path.to_owned();
        let colors = crate::theme::colors(cx);
        let top = Rc::new(Cell::new(px(0.)));
        let measured = top.clone();
        div()
            .relative()
            .rounded(px(4.))
            .when(open, |b| b.bg(rgb(colors.accent).opacity(0.17)))
            .child(
                sidebar_tool_with_hover(
                    w,
                    cx,
                    "project-history",
                    Glyph::RotateCcwClock,
                    tr("会话历史", "Conversation history"),
                    colors.accent,
                )
                .on_click(click(cx, move |s, w, cx| {
                    s.popup_at(
                        Menu::ProjectHistory,
                        point(s.project_scroll.bounds().right(), top.get()),
                        w,
                        cx,
                    );
                    s.menu_project = Some(path.clone());
                    s.project_history.confirm = None;
                    s.project_history.scroll = UniformListScrollHandle::new();
                    s.project_history.search.update(cx, |input, cx| {
                        input.set_value("", w, cx);
                        input.focus(w, cx);
                    });
                })),
            )
            .child(
                canvas(
                    move |bounds, _, _| measured.set(bounds.top()),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }

    pub(super) fn history_escape(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.project_history.confirm.take().is_some() {
            cx.focus_view(&self.project_history.search, w);
            cx.notify();
        } else {
            self.dismiss_menu(w, cx);
        }
    }

    fn history_rows(&self, project: &Path, query: &str) -> Vec<HistoryRow> {
        let mut sessions: Vec<_> = self
            .chats
            .keys()
            .copied()
            .filter(|&key| self.in_project_history(key, project))
            .map(|key| (key, self.title(key)))
            .filter(|(_, title)| query.is_empty() || title.to_lowercase().contains(query))
            .collect();
        sessions
            .sort_unstable_by_key(|(key, _)| Reverse((self.chats[key].session.hidden_at_ms, *key)));
        let today = Local::now().date_naive();
        let mut previous = None;
        let mut rows = Vec::new();
        for (key, title) in sessions {
            let time = self.chats[&key]
                .session
                .hidden_at_ms
                .and_then(DateTime::<Utc>::from_timestamp_millis)
                .map(|at| at.with_timezone(&Local));
            let day = time
                .as_ref()
                .map(|at| at.date_naive())
                .filter(|day| today.signed_duration_since(*day).num_days() < 7);
            if previous != Some(day) {
                rows.push(HistoryRow::Day(day_label(day, today)));
                previous = Some(day);
            }
            let (time, tip) = time.map_or_else(
                || (String::new(), String::new()),
                |at| {
                    (
                        at.format(if day.is_some() { "%H:%M" } else { "%m/%d" })
                            .to_string(),
                        at.format("%Y-%m-%d %H:%M").to_string(),
                    )
                },
            );
            rows.push(HistoryRow::Session {
                key,
                title,
                time,
                tip,
            });
        }
        rows
    }

    pub(super) fn project_history_popup(
        &self,
        anchor: Point<Pixels>,
        w: &mut Window,
        cx: &Cx,
    ) -> AnyElement {
        let Some(project) = self.menu_project.as_deref() else {
            return div().into_any_element();
        };
        let colors = crate::theme::colors(cx);
        let margin = px(8.);
        let viewport = w.viewport_size();
        let width = (viewport.width - margin * 2.)
            .max(px(1.))
            .min(w.rem_size() * 30.);
        let max_height = (viewport.height - px(self.viewport.y) - margin * 2.)
            .max(px(1.))
            .min(w.rem_size() * 38.);
        let row_height = (w.rem_size() * 1.85).max(px(28.));
        let confirm = self
            .project_history
            .confirm
            .filter(|&key| self.in_project_history(key, project));
        let query = self.project_history.search.read(cx).value();
        let rows = if confirm.is_some() {
            Vec::new()
        } else {
            self.history_rows(project, &query.trim().to_lowercase())
        };
        let desired = if confirm.is_some() {
            w.rem_size() * 13.
        } else {
            w.rem_size() * 6. + (row_height * rows.len() as f32).max(px(63.))
        };
        let height = desired.min(max_height);
        let left = (anchor.x + margin)
            .min(viewport.width - width - margin)
            .max(margin);
        let top = anchor
            .y
            .min(viewport.height - height - margin)
            .max(px(self.viewport.y) + margin);
        let panel = column()
            .absolute()
            .left(left)
            .top(top)
            .w(width)
            .h(height)
            .shadow_lg()
            .dock(cx)
            .p(px(9.))
            .gap(px(6.))
            .occlude()
            .child(
                row()
                    .h(px(28.))
                    .flex_none()
                    .pl(px(6.))
                    .gap(px(8.))
                    .child(glyph(Glyph::RotateCcwClock, 14.).text_color(rgb(colors.accent)))
                    .child(
                        div()
                            .flex_none()
                            .text_size(type_size(13.))
                            .child(tr("会话历史", "Conversation history")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(type_size(12.))
                            .text_color(rgb(colors.text_secondary))
                            .child(
                                project
                                    .file_name()
                                    .unwrap_or(project.as_os_str())
                                    .to_string_lossy()
                                    .into_owned(),
                            ),
                    )
                    .child(
                        sidebar_tool(
                            w,
                            cx,
                            "close-project-history",
                            Glyph::Close,
                            tr("关闭", "Close"),
                        )
                        .on_click(click(cx, |s, w, cx| s.dismiss_menu(w, cx))),
                    ),
            );
        let panel = if let Some(key) = confirm {
            panel.child(column().flex_1().min_h_0().p(px(6.)).gap(px(8.))
                .child(div().truncate().child(format!("{}: {}", tr("删除会话", "Delete conversation"), self.title(key))))
                .child(div().flex_1().text_size(type_size(13.)).text_color(rgb(colors.text_secondary))
                    .child(tr("会话历史将永久删除，项目文件不受影响。", "Conversation history will be permanently deleted. Project files are not affected.")))
                .child(row().justify_end().gap(px(6.))
                    .child(button(w, cx, "cancel-history-delete").tab_index(0)
                        .child(tr("取消", "Cancel")).on_click(click(cx, |s, w, cx| s.history_escape(w, cx))))
                    .child(button_with(w, cx, "confirm-history-delete", Variant::DangerPrimary).tab_index(0)
                        .child(tr("删除", "Delete")).on_click(click(cx, move |s, w, cx| {
                            s.delete_hidden_session(key, cx);
                            s.history_escape(w, cx);
                        })))))
        } else {
            let search = search_field(
                &self.project_history.search,
                tr("搜索会话标题", "Search conversation titles"),
                cx,
                |input| {
                    input.context_menu(menus::text_context(cx, self.project_history.search.clone()))
                },
            )
            .mx(px(5.))
            .flex_none()
            .when(!query.is_empty(), |field| {
                field.child(
                    sidebar_tool(
                        w,
                        cx,
                        "clear-history-search",
                        Glyph::Close,
                        tr("清空搜索", "Clear search"),
                    )
                    .on_click(click(cx, |s, w, cx| {
                        s.project_history.search.update(cx, |input, cx| {
                            input.set_value("", w, cx);
                            input.focus(w, cx);
                        })
                    })),
                )
            });
            let empty = if query.trim().is_empty() {
                tr("暂无隐藏会话", "No hidden conversations")
            } else {
                tr("没有匹配的会话", "No matching conversations")
            };
            panel.child(search).child(if rows.is_empty() {
                row()
                    .flex_1()
                    .justify_center()
                    .text_color(rgb(colors.text_secondary))
                    .child(empty)
                    .into_any_element()
            } else {
                self.project_history_list(rows, row_height, cx)
                    .into_any_element()
            })
        };
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_any_mouse_down(cx.listener(|s, _, w, cx| s.dismiss_menu(w, cx))),
            )
            .child(panel)
            .into_any_element()
    }

    fn project_history_list(
        &self,
        rows: Vec<HistoryRow>,
        height: Pixels,
        cx: &Cx,
    ) -> impl IntoElement + use<> {
        let restore = Rc::new(cx.listener(|s, key: &Key, _, cx| s.restore_session_row(*key, cx)));
        let delete = Rc::new(cx.listener(|s, key: &Key, w, cx| {
            s.project_history.confirm = Some(*key);
            w.focus(&s.focus, cx);
            cx.notify();
        }));
        let deleting = self.deleting_session;
        uniform_list("project-history-list", rows.len(), move |range, w, cx| {
            let colors = crate::theme::colors(cx);
            range
                .map(|i| {
                    let line = row()
                        .id(("history-row", i))
                        .h(height)
                        .w_full()
                        .px(px(7.))
                        .min_w_0();
                    match &rows[i] {
                        HistoryRow::Day(label) => line
                            .gap(px(8.))
                            .text_size(type_size(12.))
                            .text_color(rgb(colors.text_secondary))
                            .child(label.clone())
                            .child(div().flex_1().h(px(1.)).bg(rgb(colors.text).opacity(0.07))),
                        HistoryRow::Session {
                            key,
                            title,
                            time,
                            tip,
                        } => {
                            let key = *key;
                            let restore = restore.clone();
                            let delete = delete.clone();
                            line.rounded(px(crate::theme::radius(cx).md.into()))
                                .hover(|s| s.bg(rgb(colors.hover).opacity(0.6)))
                                .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                                .child(
                                    div()
                                        .id("hide-time")
                                        .flex_none()
                                        .mr(px(8.))
                                        .ml(px(4.))
                                        .text_size(mono(cx, 11.))
                                        .font(mono_font(cx))
                                        .text_color(rgb(colors.text_secondary))
                                        .child(time.clone())
                                        .when(!tip.is_empty(), |d| {
                                            d.tooltip(e_native_ui::components::tooltip(tip.clone()))
                                        }),
                                )
                                .child(
                                    row()
                                        .flex_none()
                                        .gap(px(1.))
                                        .child(
                                            sidebar_tool_with_hover(
                                                w,
                                                cx,
                                                ("history-delete", key),
                                                Glyph::Trash,
                                                tr("删除会话", "Delete conversation"),
                                                colors.error,
                                            )
                                            .disabled(deleting.is_some())
                                            .on_click(move |_, w, cx| delete(&key, w, cx)),
                                        )
                                        .child(
                                            sidebar_tool_with_hover(
                                                w,
                                                cx,
                                                ("history-restore", key),
                                                Glyph::Plus,
                                                tr("取消隐藏", "Unhide"),
                                                colors.accent,
                                            )
                                            .disabled(deleting == Some(key))
                                            .on_click(move |_, w, cx| restore(&key, w, cx)),
                                        ),
                                )
                        }
                    }
                })
                .collect()
        })
        .track_scroll(&self.project_history.scroll)
        .flex_1()
        .min_h_0()
    }
}

fn day_label(day: Option<NaiveDate>, today: NaiveDate) -> String {
    match day {
        None => tr("更久", "Older").into(),
        Some(day) if day == today => tr("今天", "Today").into(),
        Some(day) if day.succ_opt() == Some(today) => tr("昨天", "Yesterday").into(),
        Some(day) => day.format(tr("%-m 月 %-d 日", "%b %-d")).to_string(),
    }
}
