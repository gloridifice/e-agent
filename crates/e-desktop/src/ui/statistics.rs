use super::*;
use crate::statistics::{Bucket, Data, Filter, Metric, Model, Overview, Range, project_name};
use e_native_ui::components::{
    form::{Segments, description, dialog, dialog_backdrop, dialog_stroke, section},
    input::search_field,
    navigation::navigation,
    popup::{MenuMark, menu_option, options_popup},
};
use e_runtime::usage_stats::Scope;
use std::sync::Arc;
use yummy_gpui::kit::component::input::InputState;

mod detail;
mod overview;

const CHUNK: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq)]
enum FilterKind {
    Project,
    Model,
}

#[derive(Clone)]
enum Choice {
    Project(Option<String>),
    Model(Option<Model>),
}

struct Popup {
    kind: FilterKind,
    anchor: Point<Pixels>,
    opened: Instant,
    index: usize,
}

pub(crate) struct Statistics {
    page: usize,
    range_index: usize,
    range: Range,
    metric: Metric,
    ascending: bool,
    filter: Filter,
    search: Entity<InputState>,
    query: String,
    rank_index: Option<usize>,
    rank_scroll: ScrollHandle,
    rounds_scroll: ScrollHandle,
    execution_scroll: ScrollHandle,
    limit: usize,
    round_limit: usize,
    global: Option<Arc<Data>>,
    overview: Option<Overview>,
    overview_task: Option<Task<()>>,
    global_task: Option<Task<()>>,
    global_error: Option<String>,
    session_id: Option<String>,
    session_name: Option<String>,
    detail: Option<crate::statistics::Conversation>,
    detail_task: Option<Task<()>>,
    detail_error: Option<String>,
    round: usize,
    round_focus: Option<usize>,
    segment: usize,
    call: Option<usize>,
    show_parts: bool,
    models: bool,
    all_models: bool,
    hover: Option<usize>,
    popup: Option<Popup>,
}

impl Statistics {
    fn new(search: Entity<InputState>) -> Self {
        Self {
            page: 0,
            range_index: 2,
            range: Range::new(2),
            metric: Metric::Tokens,
            ascending: false,
            filter: Filter::default(),
            search,
            query: String::new(),
            rank_index: None,
            rank_scroll: ScrollHandle::new(),
            rounds_scroll: ScrollHandle::new(),
            execution_scroll: ScrollHandle::new(),
            limit: CHUNK,
            round_limit: CHUNK,
            global: None,
            overview: None,
            overview_task: None,
            global_task: None,
            global_error: None,
            session_id: None,
            session_name: None,
            detail: None,
            detail_task: None,
            detail_error: None,
            round: 0,
            round_focus: None,
            segment: 0,
            call: None,
            show_parts: false,
            models: false,
            all_models: false,
            hover: None,
            popup: None,
        }
    }

    fn available_pages(&self) -> usize {
        if self.session_id.is_some() { 4 } else { 2 }
    }

    fn select_page(&mut self, page: usize) {
        self.page = page.min(self.available_pages() - 1);
        self.hover = None;
        self.popup = None;
        self.call = None;
    }

    fn reset_rank(&mut self) {
        self.rank_index = None;
        self.limit = CHUNK;
        self.rank_scroll.set_offset(point(px(0.), px(0.)));
    }

    fn clear_query(&mut self, w: &mut Window, cx: &mut Cx) {
        self.search
            .update(cx, |field, cx| field.set_value("", w, cx));
        self.query.clear();
        self.reset_rank();
    }

    fn change_round(&mut self, round: usize) {
        self.round = round;
        self.segment = 0;
        self.call = None;
        self.execution_scroll.set_offset(point(px(0.), px(0.)));
    }

    fn change_segment(&mut self, segment: usize) {
        self.segment = segment;
        self.call = None;
        self.execution_scroll.set_offset(point(px(0.), px(0.)));
    }

    fn choices(&self, kind: FilterKind) -> Vec<(String, Choice, bool)> {
        let Some(data) = &self.overview else {
            return vec![];
        };
        match kind {
            FilterKind::Project => std::iter::once((
                tr("全部项目", "All projects").into(),
                Choice::Project(None),
                self.filter.project.is_none(),
            ))
            .chain(data.projects.iter().map(|p| {
                (
                    p.clone(),
                    Choice::Project(Some(p.clone())),
                    self.filter.project.as_ref() == Some(p),
                )
            }))
            .collect(),
            FilterKind::Model => std::iter::once((
                tr("全部模型", "All models").into(),
                Choice::Model(None),
                self.filter.model.is_none(),
            ))
            .chain(data.models.iter().map(|m| {
                (
                    model_name(m, true),
                    Choice::Model(Some(m.clone())),
                    self.filter.model.as_ref() == Some(m),
                )
            }))
            .collect(),
        }
    }
}

fn model_name(model: &Model, full: bool) -> String {
    if model.1.is_empty() {
        tr("未知模型", "Unknown model").into()
    } else if full && !model.0.is_empty() {
        format!("{} / {}", model.0, model.1)
    } else {
        model.1.clone()
    }
}

fn pages() -> [(Glyph, &'static str); 4] {
    [
        (Glyph::Columns2, tr("全局概览", "Global overview")),
        (
            Glyph::ChartNoAxesColumn,
            tr("会话排行", "Conversation ranking"),
        ),
        (
            Glyph::MessageSquare,
            tr("会话概览", "Conversation overview"),
        ),
        (Glyph::Hourglass, tr("执行明细", "Execution details")),
    ]
}

impl Desktop {
    pub(super) fn open_statistics(&mut self, key: Option<Key>, w: &mut Window, cx: &mut Cx) {
        let target = key
            .and_then(|k| self.chats.get(&k))
            .filter(|chat| chat.remote.is_none())
            .map(|chat| {
                (
                    chat.session.info.id.clone(),
                    chat.session.info.title.clone(),
                )
            });
        if key.is_some() && target.is_none() {
            return;
        }
        let field = cx.new(|cx| InputState::new(w, cx));
        cx.subscribe_in(&field, w, |s, field, event, w, cx| {
            use yummy_gpui::kit::component::input::InputEvent;
            let Some(view) = s
                .statistics
                .as_mut()
                .filter(|view| view.search.entity_id() == field.entity_id())
            else {
                return;
            };
            match event {
                InputEvent::Change => {
                    view.query = field.read(cx).value().chars().take(256).collect();
                    view.reset_rank();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => s.statistics_open_rank(w, cx),
                _ => {}
            }
        })
        .detach();
        self.statistics = Some(Statistics::new(field));
        self.popup(Menu::UsageStatistics, w, cx);
        if let Some((id, title)) = target {
            self.statistics_session(id, title, w, cx);
        } else {
            self.statistics_load_global(w, cx);
        }
    }

    fn statistics_load_global(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(view) = &mut self.statistics else {
            return;
        };
        view.global = None;
        view.overview = None;
        view.overview_task = None;
        view.global_error = None;
        view.hover = None;
        view.reset_rank();
        let scope = view.range.scope();
        let (reply, done) = tokio::sync::oneshot::channel();
        self.dispatch(Command::UsageStatistics(scope, reply));
        let job = cx.spawn_in(w, async move |s, cx| {
            let result = done.await.unwrap_or_else(|_| {
                Err(tr("读取请求未完成", "The statistics request did not complete").into())
            });
            let _ = s.update_in(cx, |s, w, cx| {
                let Some(view) = &mut s.statistics else {
                    return;
                };
                match result {
                    Ok(data) => {
                        view.global = Some(Arc::new(data));
                        s.statistics_project(w, cx);
                    }
                    Err(error) => view.global_error = Some(error),
                }
                cx.notify();
            });
        });
        self.statistics.as_mut().unwrap().global_task = Some(job);
    }

    fn statistics_project(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(view) = &mut self.statistics else {
            return;
        };
        let Some(data) = view.global.clone() else {
            return;
        };
        view.overview = None;
        let (range, filter) = (view.range.clone(), view.filter.clone());
        let compute = cx
            .background_executor()
            .spawn(async move { Overview::build(&data, &range, &filter) });
        view.overview_task = Some(cx.spawn_in(w, async move |s, cx| {
            let result = compute.await;
            let _ = s.update(cx, |s, cx| {
                if let Some(view) = &mut s.statistics {
                    view.overview = Some(result);
                }
                cx.notify();
            });
        }));
    }

    fn statistics_session(&mut self, id: String, title: String, w: &mut Window, cx: &mut Cx) {
        let Some(view) = &mut self.statistics else {
            return;
        };
        view.session_id = Some(id.clone());
        view.session_name = Some(title);
        view.select_page(2);
        view.change_round(0);
        view.round_limit = CHUNK;
        view.round_focus = None;
        view.show_parts = false;
        view.detail = None;
        view.detail_error = None;
        view.rounds_scroll.set_offset(point(px(0.), px(0.)));
        view.detail_task = None;
        w.focus(&self.focus, cx);
        if id.is_empty() {
            view.detail = Some(crate::statistics::Conversation::default());
            return;
        }
        let (reply, done) = tokio::sync::oneshot::channel();
        self.dispatch(Command::UsageStatistics(Scope::Conversation(id), reply));
        let executor = cx.background_executor().clone();
        let job = cx.spawn_in(w, async move |s, cx| {
            let result = match done.await {
                Ok(Ok(data)) => Ok(executor
                    .spawn(async move { crate::statistics::Conversation::build(data) })
                    .await),
                Ok(Err(error)) => Err(error),
                Err(_) => {
                    Err(tr("读取请求未完成", "The statistics request did not complete").into())
                }
            };
            let _ = s.update(cx, |s, cx| {
                let Some(view) = &mut s.statistics else {
                    return;
                };
                match result {
                    Ok(data) => view.detail = Some(data),
                    Err(error) => view.detail_error = Some(error),
                }
                cx.notify();
            });
        });
        self.statistics.as_mut().unwrap().detail_task = Some(job);
    }

    fn statistics_page(&mut self, page: usize, w: &mut Window, cx: &mut Cx) {
        let Some(view) = &mut self.statistics else {
            return;
        };
        view.select_page(page);
        w.focus(&self.focus, cx);
        if view.page <= 1 && view.global_task.is_none() {
            self.statistics_load_global(w, cx);
        }
    }

    fn statistics_open_rank(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(view) = self.statistics.as_ref().filter(|view| view.page == 1) else {
            return;
        };
        if let Some(row) = view.overview.as_ref().and_then(|overview| {
            overview
                .ranking(view.metric, view.ascending, &view.query)
                .nth(view.rank_index.unwrap_or(0))
        }) {
            self.statistics_session(row.session.id.clone(), row.session.title.clone(), w, cx);
        }
    }

    fn apply_statistics_filter(&mut self, choice: Choice, w: &mut Window, cx: &mut Cx) {
        let Some(view) = &mut self.statistics else {
            return;
        };
        match choice {
            Choice::Model(model) => view.filter.model = model,
            Choice::Project(project) => view.filter.project = project,
        }
        view.popup = None;
        view.hover = None;
        view.reset_rank();
        self.statistics_project(w, cx);
    }

    pub(super) fn statistics_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) -> bool {
        let Some(view) = &mut self.statistics else {
            return false;
        };
        let key = e.keystroke.key.as_str();
        let modifiers = e.keystroke.modifiers;
        let searching = view.search.read(cx).focus_handle(cx).is_focused(w);
        if view.page == 1
            && key == "f"
            && modifiers.secondary(cx)
            && !modifiers.shift
            && !modifiers.alt
        {
            cx.focus_view(&view.search, w);
        } else if modifiers.modified() && !(key == "tab" && modifiers.shift) {
            return false;
        } else if key == "escape" && !e.is_held {
            if view.popup.take().is_some() || view.call.take().is_some() {
            } else if searching && !view.query.is_empty() {
                view.clear_query(w, cx);
            } else if searching {
                w.focus(&self.focus, cx);
            } else {
                self.dismiss_menu(w, cx);
            }
        } else if let Some(popup) = view.popup.as_ref() {
            let options = view.choices(popup.kind);
            let n = options.len();
            let popup = view.popup.as_mut().unwrap();
            match key {
                "up" | "down" if n > 0 => {
                    popup.index = (popup.index + if key == "up" { n - 1 } else { 1 }) % n;
                }
                "enter" if !e.is_held && n > 0 => {
                    let choice = options[popup.index.min(n - 1)].1.clone();
                    self.apply_statistics_filter(choice, w, cx);
                }
                _ => return false,
            }
        } else if view.page == 1
            && (searching || view.rank_index.is_some())
            && matches!(key, "up" | "down" | "enter")
        {
            if key == "enter" {
                if !e.is_held {
                    self.statistics_open_rank(w, cx);
                }
            } else if let Some(overview) = &view.overview {
                let n = overview
                    .ranking(view.metric, view.ascending, &view.query)
                    .count();
                if n > 0 {
                    let index = view.rank_index.map_or(0, |i| {
                        if key == "up" {
                            i.saturating_sub(1)
                        } else {
                            (i + 1).min(n - 1)
                        }
                    });
                    view.rank_index = Some(index);
                    view.limit = view.limit.max(index + 1);
                    view.rank_scroll.scroll_to_item(index);
                }
            }
        } else if view.page == 2 && matches!(key, "up" | "down" | "enter") {
            let length = view
                .detail
                .as_ref()
                .map_or(0, |detail| detail.data.entries.len());
            if length == 0 {
                return false;
            }
            if key == "enter" {
                if !e.is_held {
                    let index = view.round_focus.unwrap_or(view.round);
                    self.statistics_open_round(index, w, cx);
                }
            } else {
                let index = view.round_focus.map_or(view.round, |index| {
                    if key == "up" {
                        index.saturating_sub(1)
                    } else {
                        (index + 1).min(length - 1)
                    }
                });
                view.round_focus = Some(index);
                view.round_limit = view.round_limit.max(index + 1);
                view.rounds_scroll.scroll_to_item(index + 1);
            }
        } else if key == "tab" || (!searching && matches!(key, "up" | "down")) {
            let n = view.available_pages();
            let page = (view.page
                + if key == "up" || modifiers.shift {
                    n - 1
                } else {
                    1
                })
                % n;
            self.statistics_page(page, w, cx);
        } else if !searching && view.page == 3 && matches!(key, "left" | "right") {
            view.change_segment((view.segment + if key == "left" { 2 } else { 1 }) % 3);
        } else {
            return false;
        }
        true
    }

    fn statistics_open_round(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        if let Some(view) = &mut self.statistics {
            view.round_focus = Some(index);
            view.change_round(index);
        }
        self.statistics_page(3, w, cx);
    }

    pub(super) fn statistics_modal(&self, w: &mut Window, cx: &Cx) -> Div {
        let Some(view) = &self.statistics else {
            return div();
        };
        let c = crate::theme::colors(cx);
        let radius = crate::theme::radius(cx);
        let size = w.viewport_size();
        let width = px(990.).min(size.width - px(24.)).max(px(1.));
        let height = px(740.)
            .min(size.height - self.key_hint_height(w) - px(24.))
            .max(px(1.));
        let compact = width < px(770.) || w.rem_size() > px(21.);
        let rail = if compact {
            px(58.)
        } else {
            (w.rem_size() * 11.4).max(px(158.))
        };
        let inset = px(if compact { 14. } else { 24. });
        let narrow = width - rail - inset * 2. < px(600.);
        let pages = pages();
        let pick = cx.listener(|s, i: &usize, w, cx| {
            cx.stop_propagation();
            s.statistics_page(*i, w, cx);
            cx.notify();
        });
        let links = if view.available_pages() == 2 {
            navigation(
                "stats-nav",
                [pages[0], pages[1]],
                view.page,
                compact,
                w,
                cx,
                pick,
            )
        } else {
            navigation("stats-nav", pages, view.page, compact, w, cx, pick)
        };
        let nav = column()
            .flex_none()
            .w(rail)
            .h_full()
            .bg(rgb(c.panel))
            .p(px(if compact { 8. } else { 12. }))
            .gap(px(4.))
            .when(!compact, |n| {
                n.child(
                    div()
                        .p(px(10.))
                        .mb(px(10.))
                        .text_size(type_size(18.))
                        .child(tr("使用统计", "Usage statistics")),
                )
            })
            .child(links);
        let header = row()
            .flex_none()
            .gap(px(8.))
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(type_size(18.))
                    .child(pages[view.page].1),
            )
            .when(self.demo, |row| {
                row.child(
                    div()
                        .text_color(rgb(c.text_secondary))
                        .child(tr("模拟数据", "Demo data")),
                )
            })
            .child(
                tool(
                    w,
                    cx,
                    "stats-refresh",
                    Glyph::RefreshCw,
                    tr("刷新统计", "Refresh statistics"),
                )
                .on_click(click(cx, |s, w, cx| {
                    let Some(view) = &s.statistics else { return };
                    if view.page < 2 {
                        s.statistics_load_global(w, cx);
                    } else if let Some(id) = view.session_id.clone() {
                        s.statistics_session(
                            id,
                            view.session_name.clone().unwrap_or_default(),
                            w,
                            cx,
                        );
                    }
                })),
            )
            .child(
                tool(w, cx, "stats-close", Glyph::Close, tr("关闭", "Close"))
                    .on_click(click(cx, |s, w, cx| s.dismiss_menu(w, cx))),
            );
        let body = match view.page {
            0 | 1 => self.statistics_overview(view, narrow, w, cx),
            2 => self.statistics_conversation(view, w, cx),
            _ => self.statistics_execution(view, w, cx),
        };
        let mut root = row()
            .absolute()
            .inset_0()
            .pb(self.key_hint_height(w))
            .justify_center()
            .child(
                dialog_backdrop(1.)
                    .bottom(self.key_hint_height(w))
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, w, cx| {
                            cx.stop_propagation();
                            s.dismiss_menu(w, cx);
                        }),
                    ),
            )
            .child(
                dialog(width, height, 1., cx)
                    .occlude()
                    .rounded(px(radius.xl.into()))
                    .child(nav)
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .px(inset)
                            .py(px(16.))
                            .gap(px(12.))
                            .child(header)
                            .child(body),
                    )
                    .child(dialog_stroke(cx)),
            );
        if let Some(popup) = &view.popup {
            let (options, choices): (Vec<_>, Vec<_>) = view
                .choices(popup.kind)
                .into_iter()
                .map(|(label, option, selected)| {
                    (
                        menu_option(
                            label,
                            None,
                            if selected {
                                MenuMark::Checked
                            } else {
                                MenuMark::Plain
                            },
                            w,
                            cx,
                        ),
                        option,
                    )
                })
                .unzip();
            let opened = popup.opened;
            root = root.child(
                options_popup("stats-filter", options, opened, Some(popup.index))
                    .at(popup.anchor)
                    .on_select(cx.listener(move |s, i: &usize, w, cx| {
                        if let Some(choice) = choices.get(*i).cloned() {
                            s.apply_statistics_filter(choice, w, cx);
                            cx.notify();
                        }
                    }))
                    .on_dismiss(cx.listener(|s, _, _, cx| {
                        if let Some(view) = &mut s.statistics {
                            view.popup = None;
                            cx.notify();
                        }
                    })),
            );
        }
        root
    }
}

fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    description(text, cx).py(px(7.)).flex_none()
}

fn coverage(cx: &App) -> Div {
    note(
        tr(
            "— 未知；+ 表示部分数据。仅含已记录的本机轮次，旧历史不补算；费用不是账单。",
            "— unknown; + partial. Only recorded local turns; older history is not reconstructed. Reported costs are not a bill.",
        ),
        cx,
    )
}

fn stat_row(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
    let c = crate::theme::colors(cx);
    let fill = crate::theme::control_selection(cx);
    row()
        .id(id)
        .flex_none()
        .min_h(px(28.))
        .px(px(8.))
        .rounded(px(5.))
        .cursor_pointer()
        .when(selected, |row| row.bg(rgb(fill)).text_color(rgb(c.accent)))
        .hover(|row| row.bg(rgb(if selected { fill } else { c.hover })))
}

fn series_color(index: usize, cx: &App) -> Rgba {
    let c = crate::theme::colors(cx);
    rgb([
        c.accent,
        c.success,
        c.rose,
        c.mist,
        c.warning,
        if crate::theme::is_light(cx) {
            0x426995
        } else {
            0xA4C6E8
        },
        c.error,
        c.text_secondary,
    ][index % 8])
}

fn legend_dot(color: Rgba) -> Div {
    div().size(px(7.)).rounded_full().bg(color).flex_none()
}
