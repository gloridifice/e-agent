use super::*;
use chrono::{DateTime, Local, NaiveDate, Utc};
use e_native_ui::components::{
    action::{Variant, button_face, button_with},
    input::{search_field, search_field_face},
};
use std::{
    cell::Cell,
    cmp::Reverse,
    path::{Path, PathBuf},
    rc::Rc,
};
use yummy_gpui::kit::component::{
    button::Button,
    input::{InputEvent, InputState},
};

const FADE_MS: f32 = 150.;

#[derive(Clone, Copy, PartialEq)]
pub enum HistoryKind {
    Projects,
    Conversations,
}

impl HistoryKind {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Projects => tr("项目历史", "Project history"),
            Self::Conversations => tr("会话历史", "Conversation history"),
        }
    }

    fn search_prompt(self) -> &'static str {
        match self {
            Self::Projects => tr("搜索项目名称或路径", "Search project names or paths"),
            Self::Conversations => tr("搜索会话标题", "Search conversation titles"),
        }
    }

    fn delete_label(self) -> &'static str {
        match self {
            Self::Projects => tr("删除项目历史", "Delete project history"),
            Self::Conversations => tr("删除会话", "Delete conversation"),
        }
    }

    fn empty(self, filtered: bool) -> &'static str {
        match (self, filtered) {
            (Self::Projects, false) => tr("暂无隐藏项目", "No hidden projects"),
            (Self::Projects, true) => tr("没有匹配的项目", "No matching projects"),
            (Self::Conversations, false) => tr("暂无隐藏会话", "No hidden conversations"),
            (Self::Conversations, true) => tr("没有匹配的会话", "No matching conversations"),
        }
    }
}

pub(crate) struct ProjectHistory {
    search: Entity<InputState>,
    scroll: UniformListScrollHandle,
    confirm: Option<Target>,
    cancel: FocusHandle,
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
            cancel: cx.focus_handle(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Target {
    Project(PathBuf),
    Conversation(Key),
}

impl Target {
    fn title(&self, desktop: &Desktop) -> String {
        match self {
            Self::Project(path) => project_name(path),
            Self::Conversation(key) => desktop.title(*key),
        }
    }

    fn path(&self) -> Option<&Path> {
        match self {
            Self::Project(path) => Some(path),
            Self::Conversation(_) => None,
        }
    }

    fn element_id(&self) -> ElementId {
        match self {
            Self::Project(path) => std::sync::Arc::<Path>::from(path.as_path()).into(),
            Self::Conversation(key) => ("hidden-conversation", *key).into(),
        }
    }
}

struct Entry {
    target: Target,
    title: String,
    hidden_at_ms: Option<i64>,
}

enum HistoryRow {
    Day(String),
    Entry {
        target: Target,
        title: String,
        time: String,
        tip: String,
    },
}

struct HistoryPanel {
    kind: HistoryKind,
    project: Option<String>,
    bounds: Bounds<Pixels>,
    content: HistoryContent,
}

enum HistoryContent {
    Confirm { target: Target, title: String },
    List(HistoryList),
}

struct HistoryList {
    query: SharedString,
    rows: Rc<[HistoryRow]>,
    row_height: Pixels,
    scroll: UniformListScrollHandle,
}

impl Desktop {
    pub(super) fn history_trigger(
        &self,
        project: Option<&Path>,
        open: bool,
        w: &mut Window,
        cx: &Cx,
    ) -> Div {
        let kind = if project.is_some() {
            HistoryKind::Conversations
        } else {
            HistoryKind::Projects
        };
        let project = project.map(Path::to_owned);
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
                    kind.title(),
                    Glyph::RotateCcwClock,
                    kind.title(),
                    colors.accent,
                )
                .on_click(click(cx, move |s, w, cx| {
                    s.open_history(project.clone(), top.get(), w, cx)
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

    pub(super) fn open_history(
        &mut self,
        project: Option<PathBuf>,
        top: Pixels,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let kind = if project.is_some() {
            HistoryKind::Conversations
        } else {
            HistoryKind::Projects
        };
        self.popup_at(
            Menu::History(kind),
            point(self.project_scroll.bounds().right(), top),
            w,
            cx,
        );
        self.menu_project = project;
        self.project_history.confirm = None;
        self.project_history.scroll = UniformListScrollHandle::new();
        self.project_history
            .search
            .update(cx, |input, cx| input.set_value("", w, cx));
        self.focus_history_search(w, cx);
    }

    fn focus_history_search(&mut self, w: &mut Window, cx: &mut Cx) {
        cx.focus_view(&self.project_history.search, w);
        cx.notify();
    }

    pub(super) fn history_confirming(&self) -> bool {
        self.project_history
            .confirm
            .as_ref()
            .is_some_and(|target| self.history_target_available(target))
    }

    pub(super) fn history_escape(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.history_confirming() {
            self.project_history.confirm = None;
            self.focus_history_search(w, cx);
        } else {
            self.dismiss_menu(w, cx);
        }
    }

    fn history_target_available(&self, target: &Target) -> bool {
        match (self.active_menu(), target) {
            (Some(Menu::History(HistoryKind::Projects)), Target::Project(path)) => {
                self.hidden_projects.contains_key(path)
            }
            (Some(Menu::History(HistoryKind::Conversations)), Target::Conversation(key)) => self
                .menu_project
                .as_deref()
                .is_some_and(|p| self.in_project_history(*key, p)),
            _ => false,
        }
    }

    fn history_rows(&self, kind: HistoryKind, query: &str) -> Vec<HistoryRow> {
        let mut entries: Vec<_> = match kind {
            HistoryKind::Projects => self
                .projects
                .iter()
                .filter_map(|path| {
                    Some(Entry {
                        hidden_at_ms: *self.hidden_projects.get(path)?,
                        target: Target::Project(path.clone()),
                        title: project_name(path),
                    })
                })
                .collect(),
            HistoryKind::Conversations => {
                self.menu_project
                    .as_deref()
                    .map_or_else(Vec::new, |project| {
                        self.chats
                            .iter()
                            .filter(|&(&key, _)| self.in_project_history(key, project))
                            .map(|(&key, chat)| Entry {
                                target: Target::Conversation(key),
                                title: self.title(key),
                                hidden_at_ms: chat.session.hidden_at_ms,
                            })
                            .collect()
                    })
            }
        };
        entries.retain(|entry| {
            query.is_empty()
                || entry.title.to_lowercase().contains(query)
                || entry
                    .target
                    .path()
                    .is_some_and(|path| path.to_string_lossy().to_lowercase().contains(query))
        });
        entries.sort_by_key(|entry| Reverse(entry.hidden_at_ms));
        let today = Local::now().date_naive();
        let mut previous = None;
        let mut rows = Vec::new();
        for Entry {
            target,
            title,
            hidden_at_ms,
        } in entries
        {
            let time = hidden_at_ms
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
            rows.push(HistoryRow::Entry {
                target,
                title,
                time,
                tip,
            });
        }
        rows
    }

    pub(super) fn project_history_overlay(&self, w: &mut Window, cx: &Cx) -> Option<Div> {
        let live = match self.menu {
            Some((Menu::History(kind), anchor)) => {
                Some(Rc::new(self.history_panel(kind, anchor, w, cx)))
            }
            _ => None,
        };
        let (panel, opacity, active) = effects::presence("sidebar-history", live, FADE_MS, w, cx)?;
        Some(self.paint_history(&panel, opacity, active, w, cx))
    }

    fn history_panel(
        &self,
        kind: HistoryKind,
        anchor: Point<Pixels>,
        w: &Window,
        cx: &Cx,
    ) -> HistoryPanel {
        let margin = px(8.);
        let viewport = w.viewport_size();
        let width = (viewport.width - margin * 2.)
            .max(px(1.))
            .min(w.rem_size() * 30.);
        let max_height = (viewport.height - px(self.viewport.y) - margin * 2.)
            .max(px(1.))
            .min(w.rem_size() * 38.);
        let (content, desired) = match &self.project_history.confirm {
            Some(target) if self.history_target_available(target) => (
                HistoryContent::Confirm {
                    target: target.clone(),
                    title: target.title(self),
                },
                w.rem_size() * 13.,
            ),
            _ => {
                let query = self.project_history.search.read(cx).value();
                let rows = self.history_rows(kind, &query.trim().to_lowercase());
                let row_height = (w.rem_size() * 1.85).max(px(28.));
                let height = w.rem_size() * 6. + (row_height * rows.len() as f32).max(px(63.));
                (
                    HistoryContent::List(HistoryList {
                        query,
                        rows: rows.into(),
                        row_height,
                        scroll: self.project_history.scroll.clone(),
                    }),
                    height,
                )
            }
        };
        let height = desired.min(max_height);
        let left = (anchor.x + margin)
            .min(viewport.width - width - margin)
            .max(margin);
        let top = anchor
            .y
            .min(viewport.height - height - margin)
            .max(px(self.viewport.y) + margin);
        HistoryPanel {
            kind,
            project: self.menu_project.as_deref().map(project_name),
            bounds: Bounds::new(point(left, top), size(width, height)),
            content,
        }
    }

    fn paint_history(
        &self,
        view: &HistoryPanel,
        opacity: f32,
        active: bool,
        w: &mut Window,
        cx: &Cx,
    ) -> Div {
        let colors = crate::theme::colors(cx);
        let kind = view.kind;
        let header_height = px(28.);
        let panel = column()
            .absolute()
            .left(view.bounds.left())
            .top(view.bounds.top())
            .w(view.bounds.size.width)
            .h(view.bounds.size.height)
            .shadow_lg()
            .dock(cx)
            .p(px(9.))
            .gap(px(6.))
            .opacity(opacity)
            .when(active, |panel| panel.occlude())
            .child(
                row()
                    .h(header_height)
                    .flex_none()
                    .pl(px(6.))
                    .gap(px(8.))
                    .child(glyph(Glyph::RotateCcwClock, 14.).text_color(rgb(colors.accent)))
                    .child(
                        div()
                            .flex_none()
                            .text_size(type_size(13.))
                            .child(kind.title()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(type_size(12.))
                            .text_color(rgb(colors.text_secondary))
                            .when_some(view.project.clone(), |d, title| d.child(title)),
                    )
                    .child(
                        row()
                            .size(header_height)
                            .flex_none()
                            .justify_center()
                            .child(history_tool(
                                active,
                                (
                                    "close-project-history",
                                    Glyph::Close,
                                    tr("关闭", "Close"),
                                    colors.text,
                                ),
                                w,
                                cx,
                                |tool| tool.on_click(click(cx, |s, w, cx| s.dismiss_menu(w, cx))),
                            )),
                    ),
            );
        let panel = match &view.content {
            HistoryContent::Confirm { target, title } => {
                panel.child(self.confirm_history_delete(kind, target, title, active, w, cx))
            }
            HistoryContent::List(list) => {
                let query = &list.query;
                let search = if active {
                    search_field(
                        &self.project_history.search,
                        kind.search_prompt(),
                        cx,
                        |input| {
                            input.context_menu(menus::text_context(
                                cx,
                                self.project_history.search.clone(),
                            ))
                        },
                    )
                } else {
                    search_field_face(query, kind.search_prompt(), cx)
                };
                let search = search
                    .mx(px(5.))
                    .flex_none()
                    .when(!query.is_empty(), |field| {
                        field.child(history_tool(
                            active,
                            (
                                "clear-history-search",
                                Glyph::Close,
                                tr("清空搜索", "Clear search"),
                                colors.text,
                            ),
                            w,
                            cx,
                            |tool| {
                                tool.on_click(click(cx, |s, w, cx| {
                                    s.project_history.search.update(cx, |input, cx| {
                                        input.set_value("", w, cx);
                                        input.focus(w, cx);
                                    })
                                }))
                            },
                        ))
                    });
                panel.child(search).child(if list.rows.is_empty() {
                    row()
                        .flex_1()
                        .justify_center()
                        .text_color(rgb(colors.text_secondary))
                        .child(kind.empty(!query.trim().is_empty()))
                        .into_any_element()
                } else {
                    self.project_history_list(kind, list, active, w, cx)
                })
            }
        };
        div()
            .absolute()
            .inset_0()
            .when(active, |root| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_any_mouse_down(cx.listener(|s, _, w, cx| s.dismiss_menu(w, cx))),
                )
            })
            .child(panel)
    }

    fn confirm_history_delete(
        &self,
        kind: HistoryKind,
        target: &Target,
        title: &str,
        active: bool,
        w: &mut Window,
        cx: &Cx,
    ) -> Div {
        let colors = crate::theme::colors(cx);
        let (subtitle, explanation) = match target.path() {
            Some(path) => (
                Some(path.display().to_string()),
                tr(
                    "此项目的会话历史、附件和快照将被永久删除，项目文件不受影响。",
                    "Conversation history, attachments and snapshots for this project will be permanently deleted. Project files are not affected.",
                ),
            ),
            None => (
                None,
                tr(
                    "会话历史将永久删除，项目文件不受影响。",
                    "Conversation history will be permanently deleted. Project files are not affected.",
                ),
            ),
        };
        let target = target.clone();
        column()
            .flex_1()
            .min_h_0()
            .p(px(6.))
            .gap(px(8.))
            .child(
                div()
                    .truncate()
                    .child(format!("{}: {}", kind.delete_label(), title)),
            )
            .when_some(subtitle, |d, path| {
                d.child(
                    div()
                        .id("delete-history-path")
                        .max_h(px(36.))
                        .overflow_hidden()
                        .when(active, |path| path.overflow_y_scroll())
                        .text_color(rgb(colors.accent))
                        .text_size(type_size(12.))
                        .child(path),
                )
            })
            .child(
                div()
                    .flex_1()
                    .text_size(type_size(13.))
                    .text_color(rgb(colors.text_secondary))
                    .child(explanation),
            )
            .child(
                row()
                    .justify_end()
                    .gap(px(6.))
                    .when(!active, |buttons| {
                        buttons
                            .child(button_face(Variant::Default, cx).child(tr("取消", "Cancel")))
                            .child(
                                button_face(Variant::DangerPrimary, cx).child(tr("删除", "Delete")),
                            )
                    })
                    .when(active, |buttons| {
                        buttons
                            .child(
                                button(w, cx, "cancel-history-delete")
                                    .track_focus(&self.project_history.cancel)
                                    .tab_index(0)
                                    .child(tr("取消", "Cancel"))
                                    .on_click(click(cx, |s, w, cx| s.history_escape(w, cx))),
                            )
                            .child(
                                button_with(
                                    w,
                                    cx,
                                    "confirm-history-delete",
                                    Variant::DangerPrimary,
                                )
                                .tab_index(0)
                                .child(tr("删除", "Delete"))
                                .on_click(click(
                                    cx,
                                    move |s, w, cx| {
                                        if s.history_target_available(&target) {
                                            match &target {
                                                Target::Project(path) => {
                                                    s.delete_project_history(path.clone(), cx)
                                                }
                                                Target::Conversation(key) => {
                                                    s.delete_hidden_session(*key, cx)
                                                }
                                            }
                                        }
                                        s.project_history.confirm = None;
                                        s.focus_history_search(w, cx);
                                    },
                                )),
                            )
                    }),
            )
    }

    fn project_history_list(
        &self,
        kind: HistoryKind,
        list: &HistoryList,
        active: bool,
        w: &mut Window,
        cx: &Cx,
    ) -> AnyElement {
        let restore = Rc::new(cx.listener(|s, target: &Target, _, cx| {
            if s.history_target_available(target) {
                match target {
                    Target::Project(path) => s.restore_project(path, cx),
                    Target::Conversation(key) => s.restore_session_row(*key, cx),
                }
            }
        }));
        let delete = Rc::new(cx.listener(|s, target: &Target, w, cx| {
            if s.history_target_available(target) {
                s.project_history.confirm = Some(target.clone());
                w.focus(&s.project_history.cancel, cx);
                cx.notify();
            }
        }));
        let deleting_session = self.deleting_session;
        let deleting_project = self.deleting_project.clone();
        let busy = deleting_project.is_some() || deleting_session.is_some();
        let protected: std::collections::HashSet<_> = self
            .hidden_projects
            .keys()
            .filter(|p| self.project_bot(p).is_some())
            .cloned()
            .collect();
        let rows = list.rows.clone();
        let len = rows.len();
        let height = list.row_height;
        let render_rows = move |range: std::ops::Range<usize>, w: &mut Window, cx: &App| {
            let colors = crate::theme::colors(cx);
            range
                .map(|i| {
                    let line = row().h(height).w_full().px(px(7.)).min_w_0();
                    let (target, title, time, tip) = match &rows[i] {
                        HistoryRow::Entry {
                            target,
                            title,
                            time,
                            tip,
                        } => (target, title, time, tip),
                        HistoryRow::Day(label) => {
                            return line
                                .id(("history-day", i))
                                .gap(px(8.))
                                .text_size(type_size(12.))
                                .text_color(rgb(colors.text_secondary))
                                .child(label.clone())
                                .child(
                                    div().flex_1().h(px(1.)).bg(rgb(colors.text).opacity(0.07)),
                                );
                        }
                    };
                    let restore = restore.clone();
                    let delete = delete.clone();
                    let from = target.clone();
                    let to = target.clone();
                    let busy =
                        busy || matches!(target, Target::Project(path) if protected.contains(path));
                    let pending = match target {
                        Target::Project(path) => deleting_project.as_ref() == Some(path),
                        Target::Conversation(key) => deleting_session == Some(*key),
                    };
                    w.with_element_namespace(target.element_id(), |w| {
                        line.id(target.element_id())
                            .rounded(px(crate::theme::radius(cx).md.into()))
                            .gap(px(5.))
                            .when(active, |line| {
                                line.hover(|s| s.bg(rgb(colors.hover).opacity(0.6)))
                            })
                            .child(history_tool(
                                active,
                                (
                                    "history-restore",
                                    Glyph::Plus,
                                    tr("取消隐藏", "Unhide"),
                                    colors.accent,
                                ),
                                w,
                                cx,
                                |tool| {
                                    tool.disabled(pending)
                                        .on_click(move |_, w, cx| restore(&from, w, cx))
                                },
                            ))
                            .child(
                                row()
                                    .id("history-title")
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(8.))
                                    .child(div().min_w_0().truncate().child(title.clone()))
                                    .when_some(target.path(), |title, path| {
                                        let path = path.display().to_string();
                                        title
                                            .when(active, |title| {
                                                title.tooltip(e_native_ui::components::tooltip(
                                                    path.clone(),
                                                ))
                                            })
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_ellipsis_start()
                                                    .text_size(mono(cx, 10.))
                                                    .font(mono_font(cx))
                                                    .text_color(rgb(colors.text_muted))
                                                    .child(path),
                                            )
                                    }),
                            )
                            .child(
                                div()
                                    .id("hide-time")
                                    .flex_none()
                                    .text_size(mono(cx, 11.))
                                    .font(mono_font(cx))
                                    .text_color(rgb(colors.text_secondary))
                                    .child(time.clone())
                                    .when(active && !tip.is_empty(), |d| {
                                        d.tooltip(e_native_ui::components::tooltip(tip.clone()))
                                    }),
                            )
                            .child(history_tool(
                                active,
                                (
                                    "history-delete",
                                    Glyph::Trash,
                                    kind.delete_label(),
                                    colors.error,
                                ),
                                w,
                                cx,
                                |tool| {
                                    tool.disabled(busy)
                                        .on_click(move |_, w, cx| delete(&to, w, cx))
                                },
                            ))
                    })
                })
                .collect::<Vec<_>>()
        };
        if active {
            return uniform_list("project-history-list", len, move |range, w, cx| {
                render_rows(range, w, cx)
            })
            .track_scroll(&list.scroll)
            .flex_1()
            .min_h_0()
            .into_any_element();
        }
        // Keep only the scrolled slice visible without mounting a live scroll surface.
        let scroll = list.scroll.0.borrow();
        let offset = -scroll.base_handle.offset().y;
        let viewport = scroll.base_handle.bounds().size.height;
        let step = scroll
            .last_item_size
            .map_or(height, |last| last.contents.height / len as f32);
        let first = (f32::from(offset) / f32::from(step)).floor() as usize;
        let end = ((f32::from(offset + viewport) / f32::from(step)).ceil() as usize).min(len);
        drop(scroll);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(
                column()
                    .absolute()
                    .w_full()
                    .top(step * first as f32 - offset)
                    .children(render_rows(first..end, w, cx)),
            )
            .into_any_element()
    }
}

fn history_tool(
    active: bool,
    (id, icon, label, hover): (&'static str, Glyph, &'static str, u32),
    w: &mut Window,
    cx: &App,
    configure: impl FnOnce(Button) -> Button,
) -> AnyElement {
    if active {
        configure(sidebar_tool_with_hover(w, cx, id, icon, label, hover)).into_any_element()
    } else {
        row()
            .size(SIDEBAR_TOOL_SIZE)
            .flex_none()
            .justify_center()
            .text_color(rgb(crate::theme::colors(cx).text_secondary))
            .child(glyph(icon, 12.))
            .into_any_element()
    }
}

fn project_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn day_label(day: Option<NaiveDate>, today: NaiveDate) -> String {
    match day {
        None => tr("更久", "Older").into(),
        Some(day) if day == today => tr("今天", "Today").into(),
        Some(day) if day.succ_opt() == Some(today) => tr("昨天", "Yesterday").into(),
        Some(day) => day.format(tr("%-m 月 %-d 日", "%b %-d")).to_string(),
    }
}
