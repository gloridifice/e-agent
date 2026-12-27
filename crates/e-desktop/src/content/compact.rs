use super::*;
mod summary;
use summary::Summary;

pub(super) fn detail_size(cx: &App) -> Rems {
    mono(cx, 12.)
}

pub(super) fn time_size(cx: &App) -> Rems {
    mono(cx, 11.)
}

pub(crate) fn example(cx: &App) -> Div {
    let colors = crate::theme::colors(cx);
    let mut stack = v_flex().text_color(rgb(colors.activity_detail));
    for (kind, label, ms) in [
        (StepKind::Read, tr("读取 2 个文件", "Read 2 files"), 184),
        (StepKind::Command, tr("运行 1 条命令", "1 command"), 1200),
    ] {
        let first = kind == StepKind::Read;
        let line = h_flex()
            .h(mono(cx, 24.))
            .px(px(ACTIVITY_PADDING))
            .child(kind.compact_marker(None, cx))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(elapsed(Duration::from_millis(ms), cx).text_size(time_size(cx)));
        stack = stack.child(connect(line, false, !first, first, cx));
    }
    stack
}

pub(super) fn header(
    frame: &TranscriptFrame,
    chat: &crate::desktop::Chat,
    range: std::ops::Range<usize>,
    kind: StepKind,
    open: bool,
    window: &mut Window,
    cx: &mut Context<crate::desktop::Desktop>,
) -> impl IntoElement + use<> {
    let key = frame.reveal.key;
    let index = &chat.transcript.index;
    let token = index.token(range.start);
    let selected = chat.panels.active == crate::desktop::PanelTab::Preview
        && chat
            .preview
            .selected
            .and_then(|t| index.resolve(t))
            .is_some_and(|at| range.contains(&at));
    let summary = Summary::new(kind, &chat.transcript.items[range], frame.clock.now());
    let colors = crate::theme::colors(cx);
    let (over, change) =
        window.with_element_namespace(("step-hover", key), |w| hover_state(&token.into(), w));
    let angle =
        window.with_element_namespace(("step-angle", key), |w| fade(token, open, 150., w, cx));
    let busy = summary.active > 0;
    let sweep = Sweep::new(busy, &frame.clock, cx);
    let emphasis = if over {
        colors.message
    } else if busy || selected || open {
        colors.text_secondary
    } else {
        colors.activity_detail
    };
    let hint_color = if over || busy || selected {
        colors.message_secondary
    } else {
        colors.activity
    };
    let fill = (over || (selected && !open))
        .then(|| rgb(colors.activity).opacity(if over { 0.28 } else { 0.2 }));
    let working = busy.then(|| {
        let base = rgb(colors.panel);
        (&frame.clock, fill.map_or(base, |tint| base.blend(tint)))
    });
    let marker = kind.compact_marker(working, cx);
    let mut caption = summary.label.clone();
    if busy && kind != StepKind::Thought {
        caption.push_str(&format!(
            " · {} {}",
            summary.active,
            tr("条运行中", "running")
        ));
    }
    if summary.failed > 0 {
        caption.push_str(&format!(" · {} {}", summary.failed, tr("次失败", "failed")));
    }
    if !summary.hint.is_empty() {
        caption.push_str(" · ");
        caption.push_str(&summary.hint);
    }
    let mut line = h_flex()
        .w_full()
        .min_w_0()
        .h(mono(cx, 24.))
        .px(px(ACTIVITY_PADDING))
        .text_size(type_size(13.))
        .line_height(mono(cx, ACTIVITY_HEIGHT))
        .text_color(rgb(emphasis))
        .rounded(px(crate::theme::radius(cx).sm.into()))
        .when_some(fill, |el, tint| el.bg(tint))
        .child(marker)
        .child(
            h_flex()
                .min_w_0()
                .flex_1()
                .gap(px(7.))
                .child(
                    div()
                        .max_w(relative(0.68))
                        .flex_none()
                        .truncate()
                        .child(sweep.text(summary.label)),
                )
                .when(summary.failed > 0, |el| {
                    el.child(
                        div()
                            .flex_none()
                            .text_size(type_size(12.))
                            .text_color(rgb(colors.error))
                            .child(format!("{} {}", summary.failed, tr("次失败", "failed"))),
                    )
                })
                .when(!summary.hint.is_empty() && !(open && busy), |el| {
                    el.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(hint_color))
                            .when(kind != StepKind::Thought, |hint| {
                                hint.font(mono_font(cx)).text_size(detail_size(cx))
                            })
                            .child(sweep.text(summary.hint)),
                    )
                })
                .child(
                    div()
                        .flex_none()
                        .opacity(if over || open { 0.8 } else { 0. })
                        .child(
                            glyph(Glyph::ChevronRight, 13.)
                                .rotate(Radians(std::f32::consts::FRAC_PI_2 * angle)),
                        ),
                ),
        )
        .when(summary.active > 1 && !open, |el| {
            el.child(div().flex_none().text_size(type_size(12.)).child(format!(
                "{} {}",
                summary.active,
                tr("条运行中", "running")
            )))
        })
        .when_some(summary.duration, |el, d| {
            el.child(
                elapsed(d, cx)
                    .font(mono_font(cx))
                    .text_size(time_size(cx))
                    .when(busy || over || selected, |el| {
                        el.text_color(rgb(colors.message_secondary))
                    }),
            )
        });
    if busy && !frame.clock.moving() {
        line = frame.clock.wake_after(line, Duration::from_millis(100));
    }
    fold_target(line, key, token, open, cx)
        .aria_label(caption.clone())
        .when(!open, |el| {
            el.tooltip(e_native_ui::components::tooltip(caption))
        })
        .on_hover(change)
}

// Each virtual row paints its own section of the connector.
pub(super) fn connect(stack: Div, detail: bool, previous: bool, next: bool, cx: &App) -> Div {
    let ty = crate::typography::current(cx);
    let left = px(ACTIVITY_PADDING) + mono(cx, 7.).to_pixels(ty.rem(ty.conversation));
    let rule = || {
        div()
            .absolute()
            .left(left)
            .w(px(1.))
            .bg(rgb(crate::theme::colors(cx).border))
    };
    stack
        .relative()
        .when(!detail && previous, |el| {
            el.child(rule().top_0().h(mono(cx, 4.)))
        })
        .when(detail || next, |el| {
            el.child(
                rule()
                    .top(if detail { mono(cx, 0.) } else { mono(cx, 20.) })
                    .bottom_0(),
            )
        })
}
