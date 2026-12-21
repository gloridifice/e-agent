use super::*;
use crate::statistics::{Ranked, SeriesKey, date, model_label};
use e_runtime::usage_stats::Amount;

impl Desktop {
    pub(super) fn statistics_overview(
        &self,
        view: &Statistics,
        narrow: bool,
        w: &mut Window,
        cx: &Cx,
    ) -> Div {
        let mut body = column().flex_1().min_h_0().gap(px(10.));
        let mut controls = row().flex_none().flex_wrap().gap(px(8.)).justify_between();
        let ranges = Segments::new("stats-range", view.range_index, w);
        let items = [
            tr("今天", "Today"),
            tr("近 3 天", "3 days"),
            tr("近 7 天", "7 days"),
            tr("近 30 天", "30 days"),
            tr("近一年", "Year"),
        ];
        controls = controls.child(ranges.container(cx).max_w_full().children(
            items.into_iter().enumerate().map(|(i, name)| {
                ranges
                    .item(i, ("stats-days", i), name, cx)
                    .min_w(px(0.))
                    .on_click(click(cx, move |s, w, cx| {
                        let Some(view) = &mut s.statistics else {
                            return;
                        };
                        if view.range_index == i {
                            return;
                        }
                        view.range_index = i;
                        view.range = Range::new(i);
                        view.hover = None;
                        view.reset_rank();
                        s.statistics_load_global(w, cx);
                    }))
            }),
        ));
        let mut filters = row().flex_wrap().gap(px(6.)).max_w_full();
        for (i, kind) in [FilterKind::Project, FilterKind::Model]
            .into_iter()
            .enumerate()
        {
            let label = match kind {
                FilterKind::Project => view
                    .filter
                    .project
                    .as_deref()
                    .map(project_name)
                    .unwrap_or(tr("全部项目", "All projects"))
                    .to_owned(),
                FilterKind::Model => view
                    .filter
                    .model
                    .as_ref()
                    .map(|m| model_name(m, false))
                    .unwrap_or_else(|| tr("全部模型", "All models").into()),
            };
            let btn = button(w, cx, ("stats-filter-trigger", i))
                .gap(px(6.))
                .max_w(px(164.))
                .child(div().min_w_0().truncate().child(label))
                .child(glyph(Glyph::ChevronDown, 12.));
            filters = filters.child(btn.on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                cx.stop_propagation();
                let Some(view) = &mut s.statistics else {
                    return;
                };
                if view.overview.is_none() {
                    return;
                }
                if view.popup.as_ref().is_some_and(|p| p.kind == kind) {
                    view.popup = None;
                } else {
                    let index = view
                        .choices(kind)
                        .iter()
                        .position(|(_, _, selected)| *selected)
                        .unwrap_or(0);
                    view.popup = Some(Popup {
                        kind,
                        anchor: e.position(),
                        opened: Instant::now(),
                        index,
                    });
                    w.focus(&s.focus, cx);
                }
                cx.notify();
            })));
        }
        body = body.child(controls.child(filters));
        if view.page == 1 {
            return body.child(self.statistics_rank(view, narrow, w, cx));
        }
        let Some(data) = &view.overview else {
            return body.child(global_message(view, cx));
        };
        let c = crate::theme::colors(cx);
        let mut scroll = column()
            .id("stats-overview-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(13.));
        let mut cards = row().flex_none().flex_wrap().gap(px(6.));
        for (i, metric) in Metric::ALL.into_iter().enumerate() {
            let selected = view.metric == metric;
            cards = cards.child(
                column()
                    .id(("stats-metric", i))
                    .flex_1()
                    .min_w(px(111.))
                    .px(px(8.))
                    .py(px(6.))
                    .gap(px(2.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|el| el.bg(rgb(c.hover)))
                    .text_color(rgb(if selected { c.accent } else { c.text }))
                    .child(div().text_size(type_size(12.)).child(metric.label()))
                    .child(
                        div()
                            .text_size(type_size(23.))
                            .child(metric.format(metric.get(data.total))),
                    )
                    .on_click(click(cx, move |s, _, _| {
                        if let Some(view) = &mut s.statistics {
                            view.metric = metric;
                            view.hover = None;
                            view.reset_rank();
                        }
                    })),
            );
        }
        scroll = scroll
            .child(cards)
            .child(self.statistics_trend(view, data, w, cx));
        scroll = scroll.child(
            row()
                .gap(px(10.))
                .child(section(tr("会话消耗排行", "Top conversations"), cx).flex_1())
                .child(
                    ghost_button(w, cx, "stats-more-ranking")
                        .text_color(rgb(c.accent))
                        .child(tr("查看全部 ›", "See all ›"))
                        .on_click(click(cx, |s, w, cx| s.statistics_page(1, w, cx))),
                ),
        );
        if data.ranked.is_empty() {
            scroll = scroll.child(note(
                tr(
                    "此筛选组合没有已记录的会话。",
                    "No recorded conversations match these filters.",
                ),
                cx,
            ));
        }
        for (i, item) in data.ranking(view.metric, false, "").take(3).enumerate() {
            let (id, title) = (item.session.id.clone(), item.session.title.clone());
            scroll = scroll.child(
                stat_row(("stats-top", i), false, cx)
                    .gap(px(10.))
                    .py(px(4.))
                    .child(
                        div()
                            .text_color(rgb(c.text_secondary))
                            .child((i + 1).to_string()),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                    .child(
                        div()
                            .max_w(px(100.))
                            .truncate()
                            .text_color(rgb(c.text_secondary))
                            .child(project_name(&item.session.project).to_owned()),
                    )
                    .child(
                        div()
                            .w(px(80.))
                            .text_right()
                            .child(view.metric.format(view.metric.get(item.totals))),
                    )
                    .on_click(click(cx, move |s, w, cx| {
                        s.statistics_session(id.clone(), title.clone(), w, cx)
                    })),
            );
        }
        body.child(scroll.child(coverage(cx)))
    }

    fn statistics_rank(&self, view: &Statistics, narrow: bool, w: &mut Window, cx: &Cx) -> Div {
        let c = crate::theme::colors(cx);
        let count = view.overview.as_ref().map_or(0, |data| {
            if view.query.trim().is_empty() {
                data.ranked.len()
            } else {
                data.ranking(view.metric, view.ascending, &view.query)
                    .count()
            }
        });
        let search = search_field(
            &view.search,
            tr(
                "搜索标题、项目、模型或代理",
                "Search title, project, model or agent",
            ),
            cx,
            |input| input,
        )
        .when(!view.query.is_empty(), |el| {
            el.child(
                tool(
                    w,
                    cx,
                    "stats-clear",
                    Glyph::Close,
                    tr("清除搜索", "Clear search"),
                )
                .on_click(click(cx, |s, w, cx| {
                    if let Some(view) = &mut s.statistics {
                        view.clear_query(w, cx);
                        cx.focus_view(&view.search, w);
                    }
                })),
            )
        })
        .child(div().flex_none().text_size(type_size(12.)).child(format!(
            "{} {}",
            count,
            tr("个会话", "conversations")
        )));
        let mut body = column().flex_1().min_h_0().gap(px(8.)).child(search);
        let Some(data) = &view.overview else {
            return body.child(global_message(view, cx));
        };
        if narrow {
            let metrics = Segments::new("stats-rank-metrics", view.metric.index(), w);
            body = body.child(metrics.container(cx).max_w_full().children(
                Metric::ALL.into_iter().enumerate().map(|(i, metric)| {
                    metrics
                        .item(i, ("stats-rank-metric", i), metric.label(), cx)
                        .min_w(px(0.))
                        .on_click(sort_click(cx, metric))
                }),
            ));
        }
        let mut header = row()
            .flex_none()
            .gap(px(7.))
            .px(px(9.))
            .py(px(3.))
            .rounded(px(6.))
            .bg(rgb(c.panel))
            .text_size(type_size(12.))
            .text_color(rgb(c.text_secondary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(tr("会话", "Conversation")),
            );
        if !narrow {
            header = header.child(div().w(px(118.)).truncate().child(tr("模型", "Model")));
        }
        for (i, metric) in Metric::ALL.into_iter().enumerate() {
            if narrow && metric != view.metric {
                continue;
            }
            let selected = metric == view.metric;
            let arrow = if !selected {
                ""
            } else if view.ascending {
                " ↑"
            } else {
                " ↓"
            };
            header = header.child(
                ghost_button(w, cx, ("stats-sort", i))
                    .w(px(if narrow { 112. } else { 89. }))
                    .px(px(0.))
                    .justify_end()
                    .text_size(type_size(12.))
                    .text_color(rgb(if selected { c.accent } else { c.text_secondary }))
                    .child(format!("{}{arrow}", metric.label()))
                    .on_click(sort_click(cx, metric)),
            );
        }
        body = body.child(header);
        if count == 0 {
            return body
                .child(note(
                    if view.query.is_empty() {
                        tr(
                            "此筛选组合没有已记录的会话。",
                            "No recorded conversations match these filters.",
                        )
                    } else {
                        tr("没有匹配的会话。", "No conversations match your search.")
                    },
                    cx,
                ))
                .child(coverage(cx));
        }
        let mut list = column()
            .id("stats-ranking-scroll")
            .track_scroll(&view.rank_scroll)
            .overflow_y_scroll()
            .flex_1()
            .min_h_0();
        for (i, item) in data
            .ranking(view.metric, view.ascending, &view.query)
            .take(view.limit)
            .enumerate()
        {
            let (id, title) = (item.session.id.clone(), item.session.title.clone());
            list = list.child(
                rank_row(i, item, view, narrow, cx).on_click(click(cx, move |s, w, cx| {
                    s.statistics_session(id.clone(), title.clone(), w, cx)
                })),
            );
        }
        if count > view.limit {
            list = list.child(
                ghost_button(w, cx, "stats-rank-more")
                    .child(tr("加载更多", "Show more"))
                    .on_click(click(cx, |s, _, _| {
                        if let Some(v) = &mut s.statistics {
                            v.limit += CHUNK;
                        }
                    })),
            );
        }
        body.child(list).child(coverage(cx))
    }

    fn statistics_trend(&self, view: &Statistics, data: &Overview, w: &mut Window, cx: &Cx) -> Div {
        let mode = Segments::new("stats-series-mode", view.models as usize, w);
        let mode = mode.container(cx).children(
            [tr("按代理", "By agent"), tr("按模型", "By model")]
                .into_iter()
                .enumerate()
                .map(|(i, label)| {
                    mode.item(i, ("stats-split", i), label, cx)
                        .min_w(px(0.))
                        .on_click(click(cx, move |s, _, _| {
                            if let Some(view) = &mut s.statistics {
                                view.models = i == 1;
                                view.hover = None;
                            }
                        }))
                }),
        );
        let mut series = Series::build(view, data, cx);
        let total = series.len();
        if view.models && !view.all_models {
            series.truncate(4);
        }
        let mut segment = row().flex_wrap().gap(px(6.)).child(mode);
        if view.models && total > 4 {
            segment = segment.child(
                ghost_button(w, cx, "stats-all-models")
                    .child(if view.all_models {
                        tr("仅前 4 个", "Top 4 only").into()
                    } else {
                        format!("{} {total}", tr("展开全部", "Show all"))
                    })
                    .on_click(click(cx, |s, _, _| {
                        if let Some(view) = &mut s.statistics {
                            view.all_models = !view.all_models;
                        }
                    })),
            );
        }
        let mut trend = column().flex_none().gap(px(6.)).child(
            row()
                .flex_wrap()
                .gap(px(8.))
                .child(section(tr("消耗趋势", "Usage trend"), cx).flex_1())
                .child(segment),
        );
        if series.is_empty() || series.iter().all(|entry| entry.sum.known.is_none()) {
            return trend.child(note(
                tr("所选指标暂无已知数据。", "No known values for this metric."),
                cx,
            ));
        }
        let c = crate::theme::colors(cx);
        let hover = view.hover.filter(|i| *i < view.range.buckets.len());
        let legend = row()
            .flex_none()
            .flex_wrap()
            .gap_x(px(12.))
            .gap_y(px(4.))
            .max_h(px(68.))
            .children(series.iter().map(|s| {
                let label = if s.key.label() == "?" {
                    tr("未知模型", "Unknown model")
                } else {
                    s.key.label()
                };
                row()
                    .min_w_0()
                    .max_w(px(250.))
                    .gap(px(5.))
                    .text_size(type_size(12.))
                    .child(legend_dot(s.color))
                    .child(div().min_w_0().truncate().child(label.to_owned()))
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(c.text_secondary))
                            .child(view.metric.format(hover.map_or(s.sum, |i| s.values[i]))),
                    )
            }));
        let chart = chart(&view.range.buckets, view.metric, series, hover, cx);
        trend = trend
            .child(
                div()
                    .id("stats-series-legend")
                    .max_h(px(70.))
                    .overflow_y_scroll()
                    .child(legend),
            )
            .child(chart);
        trend.child(
            div()
                .text_size(type_size(12.))
                .text_color(rgb(c.text_secondary))
                .child(hover.map_or_else(
                    || tr("悬停查看分时数值", "Hover for values by time").into(),
                    |i| {
                        format!(
                            "{}  ·  {}",
                            view.range.buckets[i].label,
                            tr("图例显示此时段", "Legend shows this bucket")
                        )
                    },
                )),
        )
    }
}

fn sort_click(cx: &Cx, metric: Metric) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    click(cx, move |s, _, _| {
        if let Some(view) = &mut s.statistics {
            view.ascending = view.metric == metric && !view.ascending;
            view.metric = metric;
            view.reset_rank();
        }
    })
}

fn global_message(view: &Statistics, cx: &App) -> Div {
    note(
        view.global_error
            .clone()
            .unwrap_or_else(|| tr("正在读取本机统计…", "Loading local statistics…").into()),
        cx,
    )
}

fn rank_row(i: usize, item: &Ranked, view: &Statistics, narrow: bool, cx: &Cx) -> Stateful<Div> {
    let c = crate::theme::colors(cx);
    let context = format!(
        "{}  ·  {}",
        project_name(&item.session.project),
        date(item.latest, false)
    );
    let mut row = stat_row(("stats-rank", i), view.rank_index == Some(i), cx)
        .gap(px(7.))
        .py(px(6.))
        .border_b_1()
        .border_color(rgb(c.border).opacity(0.45))
        .child(
            column()
                .min_w_0()
                .flex_1()
                .gap(px(2.))
                .child(div().truncate().child(item.session.title.clone()))
                .child(
                    div()
                        .truncate()
                        .text_size(type_size(12.))
                        .text_color(rgb(c.text_secondary))
                        .child(context),
                ),
        );
    if !narrow {
        let model = item.routes.first().map(model_label).unwrap_or("—");
        let display = if item.routes.len() > 1 {
            format!("{model} +{}", item.routes.len() - 1)
        } else {
            model.into()
        };
        row = row.child(
            div()
                .w(px(118.))
                .truncate()
                .text_size(type_size(12.))
                .child(display),
        );
    }
    for metric in Metric::ALL {
        if narrow && metric != view.metric {
            continue;
        }
        row = row.child(
            div()
                .w(px(if narrow { 112. } else { 89. }))
                .text_right()
                .truncate()
                .child(metric.format(metric.get(item.totals))),
        );
    }
    row
}

struct Series {
    key: SeriesKey,
    color: Rgba,
    values: Vec<Amount>,
    sum: Amount,
}

impl Series {
    fn build(view: &Statistics, data: &Overview, cx: &App) -> Vec<Self> {
        let groups = if view.models {
            &data.by_model
        } else {
            &data.by_agent
        };
        let mut entries: Vec<_> = groups
            .iter()
            .filter_map(|(key, values)| {
                let values: Vec<_> = values.iter().map(|total| view.metric.get(*total)).collect();
                let mut sum = Amount::default();
                for value in &values {
                    sum.merge(*value);
                }
                (sum.known.is_some() || sum.partial).then(|| (key.clone(), values, sum))
            })
            .collect();
        entries.sort_by(|a, b| b.2.known.cmp(&a.2.known).then_with(|| a.0.cmp(&b.0)));
        entries
            .into_iter()
            .enumerate()
            .map(|(i, (key, values, sum))| Self {
                key,
                color: series_color(i, cx),
                values,
                sum,
            })
            .collect()
    }
}

fn chart(
    buckets: &[Bucket],
    metric: Metric,
    series: Vec<Series>,
    hover: Option<usize>,
    cx: &Cx,
) -> Div {
    let c = crate::theme::colors(cx);
    let n = buckets.len();
    let max = (0..n)
        .map(|i| {
            series.iter().fold(0_u64, |sum, s| {
                sum.saturating_add(s.values[i].known.unwrap_or(0))
            })
        })
        .max()
        .unwrap_or(0);
    let height = type_size(151.);
    let mut axis = column()
        .h_full()
        .justify_between()
        .w(type_size(55.))
        .flex_none()
        .text_size(type_size(11.))
        .text_color(rgb(c.text_secondary));
    for tick in (0..=4).rev() {
        axis = axis.child(
            div()
                .truncate()
                .child(metric.value(((max as u128 * tick) / 4) as u64)),
        );
    }
    let plot = canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            let x = |i: usize| bounds.left() + bounds.size.width * ((i as f32 + 0.5) / n as f32);
            let y = |v: f64| bounds.bottom() - bounds.size.height * (v / max.max(1) as f64) as f32;
            let stroke = |points: &[Point<Pixels>], color: Rgba, w: &mut Window| {
                if let Some((first, rest)) = points.split_first() {
                    let mut path =
                        PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                            line_width: 1.45,
                            ..Default::default()
                        }));
                    path.move_to(*first);
                    for p in rest {
                        path.line_to(*p);
                    }
                    if let Ok(path) = path.build() {
                        w.paint_path(path, color);
                    }
                }
            };
            for tick in 0..=4 {
                let y = bounds.top() + bounds.size.height * (tick as f32 / 4.);
                w.paint_quad(fill(
                    Bounds::new(point(bounds.left(), y), size(bounds.size.width, px(1.))),
                    rgb(c.border).opacity(0.65),
                ));
            }
            let mut floor = vec![0.; n];
            for entry in series.iter().rev() {
                let top: Vec<_> = floor
                    .iter()
                    .zip(&entry.values)
                    .map(|(base, v)| base + v.known.unwrap_or(0) as f64)
                    .collect();
                let mut wash = PathBuilder::default();
                let points: Vec<_> = top
                    .iter()
                    .enumerate()
                    .map(|(i, v)| point(x(i), y(*v)))
                    .collect();
                wash.move_to(points[0]);
                for p in &points[1..] {
                    wash.line_to(*p);
                }
                for (i, v) in floor.iter().enumerate().rev() {
                    wash.line_to(point(x(i), y(*v)));
                }
                wash.close();
                if let Ok(path) = wash.build() {
                    w.paint_path(path, entry.color.opacity(0.24));
                }
                stroke(&points, entry.color, w);
                floor = top;
            }
            if let Some(i) = hover {
                w.paint_quad(fill(
                    Bounds::new(point(x(i), bounds.top()), size(px(1.), bounds.size.height)),
                    rgb(c.text).opacity(0.4),
                ));
            }
        },
    )
    .absolute()
    .inset_0();
    let hit = row().absolute().inset_0().children((0..n).map(|i| {
        div()
            .id(("stats-plot-bucket", i))
            .flex_1()
            .h_full()
            .on_hover(cx.listener(move |s, entered: &bool, _, cx| {
                if let Some(v) = &mut s.statistics {
                    if *entered {
                        v.hover = Some(i);
                    } else if v.hover == Some(i) {
                        v.hover = None;
                    }
                    cx.notify();
                }
            }))
    }));
    let stride = n.div_ceil(7);
    let labels = row()
        .pl(type_size(55.))
        .text_size(type_size(11.))
        .text_color(rgb(c.text_secondary))
        .children(buckets.chunks(stride).map(|group| {
            div()
                .flex_1()
                .min_w_0()
                .text_center()
                .truncate()
                .child(group[0].label.clone())
        }));
    column()
        .gap(px(4.))
        .child(
            row()
                .h(height)
                .child(axis)
                .child(div().relative().flex_1().h_full().child(plot).child(hit)),
        )
        .child(labels)
}
