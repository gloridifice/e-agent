use super::*;
use crate::statistics::{date, model_label};
use e_runtime::{
    shared_session::ToolStatus,
    usage_stats::{Amount, Call, CallKind, Entry, Totals},
};
use std::collections::BTreeMap;

impl Desktop {
    pub(super) fn statistics_conversation(
        &self,
        view: &Statistics,
        w: &mut Window,
        cx: &Cx,
    ) -> Div {
        let Some(detail) = &view.detail else {
            return detail_message(view, cx);
        };
        let data = &detail.data;
        let c = crate::theme::colors(cx);
        let mut scroll = column()
            .id("stats-conversation-scroll")
            .track_scroll(&view.rounds_scroll)
            .overflow_y_scroll()
            .flex_1()
            .min_h_0()
            .gap(px(5.));
        let title = data
            .session
            .as_ref()
            .map(|s| s.title.as_str())
            .or(view.session_name.as_deref())
            .unwrap_or_default();
        let mut context = String::new();
        if let Some(session) = &data.session {
            context.push_str(project_name(&session.project));
        }
        if let Some(entry) = data.entries.last() {
            context.push_str(&format!("  ·  {}", date(entry.turn.started_ms, true)));
        }
        let mut intro = column().flex_none().gap(px(11.)).child(
            column()
                .flex_none()
                .gap(px(3.))
                .child(
                    div()
                        .truncate()
                        .text_size(type_size(12.))
                        .text_color(rgb(c.text_secondary))
                        .child(context),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(type_size(16.))
                        .child(title.to_owned()),
                ),
        );
        if data.entries.is_empty() {
            return column().min_h_0().flex_1().child(scroll.child(intro).child(note(tr("没有已记录的用量。旧记录、未结算轮次及不支持的项目不会补算。", "No recorded usage. Older history, unsettled turns and unsupported measurements are not reconstructed."), cx)).child(coverage(cx)));
        }
        let totals = detail.totals;
        intro = intro.child(
            row()
                .flex_wrap()
                .gap(px(6.))
                .children(Metric::ALL.map(|metric| {
                    column()
                        .flex_1()
                        .min_w(px(105.))
                        .gap(px(2.))
                        .child(description(metric.label(), cx))
                        .child(
                            div()
                                .text_size(type_size(20.))
                                .child(metric.format(metric.get(totals))),
                        )
                })),
        );
        intro = intro.child(
            row()
                .flex_wrap()
                .gap(px(8.))
                .text_size(type_size(12.))
                .text_color(rgb(c.text_secondary))
                .children(detail.routes.iter().map(|route| {
                    div().min_w_0().max_w_full().truncate().child(format!(
                        "{} / {}",
                        route.agent.display_name(),
                        model_label(route)
                    ))
                })),
        );
        intro = intro
            .child(section(tr("时间分配", "Time allocation"), cx))
            .child(allocation(detail.timing, cx));
        let open = view.show_parts;
        intro = intro.child(
            row()
                .gap(px(8.))
                .child(section(tr("Token 构成", "Token breakdown"), cx).flex_1())
                .child(
                    ghost_button(w, cx, "stats-token-parts")
                        .child(if open {
                            tr("收起", "Hide")
                        } else {
                            tr("展开", "Show")
                        })
                        .on_click(click(cx, |s, _, _| {
                            if let Some(v) = &mut s.statistics {
                                v.show_parts = !v.show_parts;
                            }
                        })),
                ),
        );
        if open {
            intro = intro.child(
                row().flex_wrap().gap(px(8.)).children(
                    [
                        tr("未缓存输入", "Uncached input"),
                        tr("输出", "Output"),
                        tr("缓存读取", "Cache reads"),
                        tr("缓存写入", "Cache writes"),
                    ]
                    .into_iter()
                    .zip(totals.tokens)
                    .map(|(label, value)| {
                        column()
                            .flex_1()
                            .min_w(px(102.))
                            .child(description(label, cx))
                            .child(Metric::Tokens.format(value))
                    }),
                ),
            );
        }
        scroll = scroll.child(
            intro.child(
                row()
                    .gap(px(8.))
                    .child(section(tr("对话轮次", "Conversation turns"), cx).flex_1())
                    .child(description(
                        format!("{} {}", data.entries.len(), tr("轮已记录", "recorded")),
                        cx,
                    )),
            ),
        );
        for (index, entry) in data.entries.iter().take(view.round_limit).enumerate() {
            let total = turn_total(entry);
            scroll = scroll.child(
                stat_row(("stats-round", index), view.round_focus == Some(index), cx)
                    .gap(px(8.))
                    .min_h(px(32.))
                    .border_b_1()
                    .border_color(rgb(c.border).opacity(0.45))
                    .child(
                        div()
                            .flex_none()
                            .text_size(type_size(12.))
                            .text_color(rgb(c.text_secondary))
                            .child(format!("{:02}", index + 1)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(round_label(entry).to_owned()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(c.text_secondary))
                            .child(Metric::Tokens.format(total.token_total())),
                    )
                    .child(
                        div()
                            .w(px(77.))
                            .text_right()
                            .truncate()
                            .child(Metric::Time.format(total.elapsed_ms)),
                    )
                    .child(glyph(Glyph::ChevronRight, 12.))
                    .on_click(click(cx, move |s, w, cx| {
                        s.statistics_open_round(index, w, cx);
                    })),
            );
        }
        if data.entries.len() > view.round_limit {
            scroll = scroll.child(
                ghost_button(w, cx, "stats-more-rounds")
                    .child(tr("加载更多轮次", "Show more turns"))
                    .on_click(click(cx, |s, _, _| {
                        if let Some(v) = &mut s.statistics {
                            v.round_limit += CHUNK;
                        }
                    })),
            );
        }
        column()
            .min_h_0()
            .flex_1()
            .child(scroll.child(coverage(cx)))
    }

    pub(super) fn statistics_execution(&self, view: &Statistics, w: &mut Window, cx: &Cx) -> Div {
        let Some(detail) = &view.detail else {
            return detail_message(view, cx);
        };
        let data = &detail.data;
        let Some(entry) = data.entries.get(view.round) else {
            return column().child(note(
                tr("没有可显示的已记录轮次。", "No recorded turns to display."),
                cx,
            ));
        };
        let c = crate::theme::colors(cx);
        let labels = [
            tr("执行时间轴", "Timeline"),
            tr("模型分析", "Models"),
            tr("工具分析", "Tools"),
        ];
        let segments = Segments::new("stats-execution-segments", view.segment, w);
        let switch =
            segments
                .container(cx)
                .max_w_full()
                .children(labels.into_iter().enumerate().map(|(i, label)| {
                    segments
                        .item(i, ("stats-execution-segment", i), label, cx)
                        .min_w(px(0.))
                        .on_click(click(cx, move |s, _, _| {
                            if let Some(v) = &mut s.statistics {
                                v.change_segment(i);
                            }
                        }))
                }));
        let total = turn_total(entry);
        let selected = row()
            .flex_none()
            .gap(px(6.))
            .px(px(8.))
            .py(px(7.))
            .rounded(px(6.))
            .bg(rgb(c.panel))
            .child(div().flex_none().text_color(rgb(c.accent)).child(format!(
                "{} {} / {}",
                tr("轮次", "Turn"),
                view.round + 1,
                data.entries.len()
            )))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(round_label(entry).to_owned()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(type_size(12.))
                    .text_color(rgb(c.text_secondary))
                    .child(Metric::Time.format(total.elapsed_ms)),
            );
        let mut header = row()
            .flex_none()
            .flex_wrap()
            .justify_between()
            .gap(px(6.))
            .child(switch);
        let mut turn_buttons = row().gap(px(4.));
        for (back, label, glyph) in [
            (true, tr("上一轮", "Previous turn"), Glyph::ArrowLeft),
            (false, tr("下一轮", "Next turn"), Glyph::ChevronRight),
        ] {
            let can = if back {
                view.round > 0
            } else {
                view.round + 1 < data.entries.len()
            };
            let btn = tool(w, cx, ("stats-shift-round", back as usize), glyph, label);
            turn_buttons = turn_buttons.child(if can {
                btn.on_click(click(cx, move |s, _, _| {
                    if let Some(v) = &mut s.statistics {
                        let segment = v.segment;
                        v.change_round(if back {
                            v.round.saturating_sub(1)
                        } else {
                            v.round + 1
                        });
                        v.segment = segment;
                    }
                }))
            } else {
                btn.disabled(true)
            });
        }
        header = header.child(turn_buttons);
        let calls = entry.detail.as_ref().map_or(&[][..], |d| &d.calls);
        let mut scroll = column()
            .id("stats-execution-scroll")
            .track_scroll(&view.execution_scroll)
            .overflow_y_scroll()
            .min_h_0()
            .flex_1()
            .gap(px(5.));
        if calls.is_empty() {
            scroll = scroll.child(note(
                tr(
                    "此轮没有已确认的调用明细。",
                    "No confirmed call details for this turn.",
                ),
                cx,
            ));
        } else {
            match view.segment {
                0 => {
                    scroll = scroll.child(timeline(
                        calls,
                        total.elapsed_ms.known.unwrap_or_default(),
                        view.call,
                        cx,
                    ))
                }
                1 | 2 => {
                    let models = view.segment == 1;
                    let mut groups = BTreeMap::<String, Vec<(usize, &Call)>>::new();
                    for (index, call) in calls.iter().enumerate() {
                        let label = match &call.kind {
                            CallKind::Model { route, .. } if models => {
                                let model = model_label(route);
                                let name = if route.provider.is_empty() {
                                    model.to_owned()
                                } else {
                                    format!("{}/{model}", route.provider)
                                };
                                format!("{} / {name}", route.agent.display_name())
                            }
                            CallKind::Tool { name } if !models => name.clone(),
                            _ => continue,
                        };
                        groups.entry(label).or_default().push((index, call));
                    }
                    if groups.is_empty() {
                        scroll = scroll.child(note(
                            tr(
                                "此轮没有该类型的调用明细。",
                                "No call details of this type for this turn.",
                            ),
                            cx,
                        ));
                    }
                    for (name, group) in groups {
                        let mut summary = format!(
                            "{}  ·  {}",
                            group.len(),
                            Metric::Time.format(occupied(group.iter().map(|(_, call)| *call)))
                        );
                        if models {
                            let mut totals = Totals::default();
                            for (_, call) in &group {
                                if let CallKind::Model {
                                    tokens, cost_nanos, ..
                                } = &call.kind
                                {
                                    totals.observe_model_call(*tokens, *cost_nanos);
                                }
                            }
                            summary.push_str(&format!(
                                "  ·  {} Token  ·  {}",
                                Metric::Tokens.format(totals.token_total()),
                                Metric::Cost.format(totals.cost_nanos)
                            ));
                        } else {
                            let failed = group
                                .iter()
                                .filter(|(_, call)| call.outcome == ToolStatus::Failed)
                                .count();
                            if failed > 0 {
                                summary
                                    .push_str(&format!("  ·  {failed} {}", tr("失败", "failed")));
                            }
                        }
                        scroll = scroll.child(
                            row()
                                .flex_wrap()
                                .gap_x(px(6.))
                                .child(section(name, cx).flex_1())
                                .child(description(summary, cx)),
                        );
                        for (index, call) in group {
                            scroll = scroll.child(call_row(index, call, None, view.call, cx));
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
        if entry.turn.partial_activity {
            scroll = scroll.child(note(
                tr(
                    "此轮活动覆盖不完整；未测得的活动不视为零。",
                    "Activity coverage is incomplete. Missing observations are not zero.",
                ),
                cx,
            ));
        }
        column()
            .flex_1()
            .min_h_0()
            .gap(px(8.))
            .child(header)
            .child(selected)
            .child(scroll.child(coverage(cx)))
    }
}

fn detail_message(view: &Statistics, cx: &App) -> Div {
    note(
        view.detail_error
            .clone()
            .unwrap_or_else(|| tr("正在读取会话统计…", "Loading conversation statistics…").into()),
        cx,
    )
}

fn turn_total(entry: &Entry) -> Totals {
    let mut total = Totals::default();
    for group in &entry.turn.groups {
        total.merge(group.totals);
    }
    total
}

fn round_label(entry: &Entry) -> &str {
    entry
        .detail
        .as_ref()
        .and_then(|d| d.excerpt.as_deref())
        .unwrap_or(tr("轮次摘要不可用", "Turn excerpt unavailable"))
}

fn allocation(values: [Amount; 3], cx: &App) -> Div {
    let c = crate::theme::colors(cx);
    let labels = [
        tr("模型响应", "Model response"),
        tr("工具执行", "Tool execution"),
        tr("未归类", "Unattributed"),
    ];
    let total = values.iter().fold(0_u64, |sum, value| {
        sum.saturating_add(value.known.unwrap_or_default())
    });
    let mut bar = row()
        .w_full()
        .h(px(7.))
        .rounded_full()
        .overflow_hidden()
        .bg(rgb(c.panel));
    let mut legend = row().flex_wrap().gap(px(10.)).text_size(type_size(12.));
    for (i, value) in values.into_iter().enumerate() {
        let color = series_color(i, cx);
        if let Some(ms) = value.known.filter(|n| *n > 0) {
            bar = bar.child(
                div()
                    .h_full()
                    .w(relative(ms as f32 / total as f32))
                    .bg(color),
            );
        }
        legend = legend.child(
            row()
                .gap(px(5.))
                .child(legend_dot(color))
                .child(labels[i])
                .child(
                    div()
                        .text_color(rgb(c.text_secondary))
                        .child(Metric::Time.format(value)),
                ),
        );
    }
    column().flex_none().gap(px(5.)).child(bar).child(legend)
}

fn timeline(calls: &[Call], end: u64, selected: Option<usize>, cx: &Cx) -> Div {
    let end = calls
        .iter()
        .filter_map(|call| call.interval.map(|[_, end]| end))
        .max()
        .unwrap_or(0)
        .max(end);
    let mut list = column().gap(px(2.));
    if end > 0 {
        list = list.child(
            row()
                .gap(px(7.))
                .px(px(8.))
                .text_size(type_size(11.))
                .text_color(rgb(crate::theme::colors(cx).text_secondary))
                .child(div().w(px(103.)).child(tr("调用", "Call")))
                .child(
                    row()
                        .min_w_0()
                        .flex_1()
                        .justify_between()
                        .children((0..=4).map(|tick| {
                            div().child(Metric::Time.value(((end as u128 * tick) / 4) as u64))
                        })),
                )
                .child(div().w(px(54.))),
        );
    }
    for (index, call) in calls.iter().enumerate() {
        list = list.child(call_row(
            index,
            call,
            (end > 0).then_some(end),
            selected,
            cx,
        ));
    }
    list
}

fn call_row(index: usize, call: &Call, end: Option<u64>, selected: Option<usize>, cx: &Cx) -> Div {
    let c = crate::theme::colors(cx);
    let (label, color) = match &call.kind {
        CallKind::Model { route, .. } => (model_label(route), series_color(0, cx)),
        CallKind::Tool { name } => (
            name.as_str(),
            series_color(
                if call.outcome == ToolStatus::Failed {
                    2
                } else {
                    1
                },
                cx,
            ),
        ),
    };
    let mut row = stat_row(("stats-call", index), selected == Some(index), cx)
        .min_h(px(29.))
        .gap(px(7.))
        .child(
            row()
                .gap(px(5.))
                .min_w_0()
                .when(end.is_some(), |row| row.w(px(103.)).flex_none())
                .when(end.is_none(), |row| row.flex_1())
                .child(legend_dot(color))
                .child(div().min_w_0().truncate().child(label.to_owned())),
        );
    if let Some(end) = end {
        let mut lane = div()
            .relative()
            .min_w_0()
            .flex_1()
            .h(px(14.))
            .rounded(px(3.))
            .bg(rgb(c.border).opacity(0.22));
        if let Some([a, b]) = call.interval {
            lane = lane.child(
                div()
                    .absolute()
                    .left(relative(a as f32 / end as f32))
                    .w(relative(b.saturating_sub(a) as f32 / end as f32))
                    .min_w(px(1.))
                    .h_full()
                    .rounded(px(3.))
                    .bg(color),
            );
        }
        row = row.child(lane);
    }
    let duration = call
        .interval
        .map(|[a, b]| Metric::Time.value(b.saturating_sub(a)))
        .unwrap_or_else(|| "—".into());
    row = row
        .child(
            div()
                .w(px(54.))
                .flex_none()
                .text_size(type_size(12.))
                .text_right()
                .truncate()
                .child(duration),
        )
        .on_click(click(cx, move |s, _, _| {
            if let Some(v) = &mut s.statistics {
                v.call = (v.call != Some(index)).then_some(index);
            }
        }));
    let mut item = column().flex_none().child(row);
    if selected == Some(index) {
        let mut detail = row_detail(call, cx);
        if let Some([a, b]) = call.interval {
            detail = detail.child(description(
                format!("{} → {}", Metric::Time.value(a), Metric::Time.value(b)),
                cx,
            ));
        }
        item = item.child(detail);
    }
    item
}

fn row_detail(call: &Call, cx: &App) -> Div {
    let c = crate::theme::colors(cx);
    let status = match call.outcome {
        ToolStatus::Completed => tr("已完成", "Completed"),
        ToolStatus::Failed => tr("失败", "Failed"),
        ToolStatus::Cancelled => tr("已取消", "Cancelled"),
        _ => tr("结果未知", "Outcome unknown"),
    };
    let mut details = row()
        .flex_wrap()
        .gap(px(9.))
        .p(px(8.))
        .mb(px(4.))
        .rounded(px(6.))
        .bg(rgb(c.panel))
        .child(description(status, cx));
    if let CallKind::Model {
        route,
        tokens,
        cost_nanos,
    } = &call.kind
    {
        let mut totals = Totals::default();
        totals.observe_model_call(*tokens, *cost_nanos);
        details = details
            .child(description(
                format!("{} / {}", route.agent.display_name(), model_label(route)),
                cx,
            ))
            .child(description(
                format!(
                    "{}: {}",
                    Metric::Tokens.label(),
                    Metric::Tokens.format(totals.token_total())
                ),
                cx,
            ))
            .child(description(
                format!(
                    "{}: {}",
                    Metric::Cost.label(),
                    Metric::Cost.format(totals.cost_nanos)
                ),
                cx,
            ));
    }
    details
}

fn occupied<'a>(calls: impl Iterator<Item = &'a Call>) -> Amount {
    let mut amount = Amount::default();
    let mut intervals: Vec<_> = calls
        .filter_map(|call| {
            amount.partial |= call.interval.is_none();
            call.interval
        })
        .collect();
    intervals.sort_unstable();
    let mut through = 0;
    for [start, end] in intervals {
        amount.observe(Some(end.saturating_sub(start.max(through))));
        through = through.max(end);
    }
    amount
}
