use super::*;
mod summary;
use summary::Summary;

pub(super) fn hidden(item: &Item) -> bool {
    matches!(item, Item::Thinking(t) if !t.timing.active() || t.text.trim().is_empty())
}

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

pub(crate) fn settings_preview(rem: Pixels, cx: &App) -> Div {
    use crate::port::ActivityTiming;
    use e_runtime::shared_session::{ToolFacts, ToolStatus};
    use std::time::Instant;

    let call = |label: &str, ms| Item::Tool {
        label: label.into(),
        timing: ActivityTiming::Finished(Duration::from_millis(ms)),
        snapshot: None,
        detail: ToolDetail {
            facts: ToolFacts {
                status: ToolStatus::Completed,
                ..Default::default()
            },
            ..Default::default()
        },
    };
    let steps: [(StepKind, &[Item]); 3] = [
        (
            StepKind::Read,
            &[
                call("read src/main.rs", 200),
                call("read src/theme.rs", 100),
            ],
        ),
        (StepKind::Edit, &[call("edit src/theme.rs", 400)]),
        (StepKind::Command, &[call("bash cargo check", 1200)]),
    ];
    let now = Instant::now();
    let mut preview = v_flex();
    for (i, (kind, items)) in steps.into_iter().enumerate() {
        let line = header_line(kind, Summary::new(kind, items, now), Default::default(), cx);
        preview = preview.child(connect_at_rem(
            line,
            false,
            i > 0,
            i + 1 < steps.len(),
            rem,
            cx,
        ));
    }
    preview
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
            .is_some_and(|at| range.contains(&at) && !hidden(&chat.transcript.items[at]));
    let summary = Summary::new(kind, &chat.transcript.items[range], frame.clock.now());
    let target = reveal::ActivityKey::step(token);
    let hover = frame.reveal.ink(target);
    let angle =
        window.with_element_namespace(("step-angle", key), |w| fade(token, open, 150., w, cx));
    let busy = summary.active > 0;
    let working = busy.then(|| {
        (
            &frame.clock,
            frame
                .reveal
                .activity_background(target, selected && !open, cx),
        )
    });
    let mut caption = summary.label.clone();
    if busy && kind != StepKind::Thought {
        caption.push_str(&format!(
            " · {} {}",
            summary.active,
            tr("条运行中", "running")
        ));
    }
    if !summary.hint.is_empty() {
        caption.push_str(" · ");
        caption.push_str(&summary.hint);
    }
    let mut line = header_line(
        kind,
        summary,
        HeaderVisual {
            working,
            open,
            selected,
            hover,
            angle,
        },
        cx,
    );
    if busy && !frame.clock.moving() {
        line = frame.clock.wake_after(line, Duration::from_millis(100));
    }
    frame
        .reveal
        .activity
        .item(target, fold_target(line, key, token, open, cx))
        .aria_label(caption.clone())
        .when(!open, |el| {
            el.tooltip(e_native_ui::components::tooltip(caption))
        })
}

#[derive(Default)]
struct HeaderVisual<'a> {
    working: Option<(&'a AnimationClock, Rgba)>,
    open: bool,
    selected: bool,
    hover: f32,
    angle: f32,
}

fn header_line(kind: StepKind, summary: Summary, visual: HeaderVisual<'_>, cx: &App) -> Div {
    let HeaderVisual {
        working,
        open,
        selected,
        hover,
        angle,
    } = visual;
    let colors = crate::theme::colors(cx);
    let busy = summary.active > 0;
    let ink = |base, bright| rgb(base).blend(rgb(bright).opacity(hover));
    let sweep = working.map(|(clock, _)| Sweep::new(busy, clock, cx));
    let text = |label: String| match &sweep {
        Some(sweep) => sweep.text(label),
        None => StyledText::new(label).into_any_element(),
    };
    let emphasis = if busy || selected || open {
        colors.text_secondary
    } else {
        colors.activity_detail
    };
    let hint_color = if busy || selected {
        colors.message_secondary
    } else {
        colors.activity
    };
    h_flex()
        .w_full()
        .min_w_0()
        .h(mono(cx, 24.))
        .px(px(ACTIVITY_PADDING))
        .text_size(type_size(13.))
        .line_height(mono(cx, ACTIVITY_HEIGHT))
        .text_color(ink(emphasis, colors.message))
        .child(kind.compact_marker(working, cx))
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
                        .child(text(summary.label)),
                )
                .when(!summary.hint.is_empty() && !(open && busy), |el| {
                    el.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(ink(hint_color, colors.message_secondary))
                            .when(kind != StepKind::Thought, |hint| {
                                hint.font(mono_font(cx)).text_size(detail_size(cx))
                            })
                            .child(text(summary.hint)),
                    )
                })
                .child(
                    div().flex_none().opacity(0.8 * hover.max(angle)).child(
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
                    .text_color(if busy || selected {
                        rgb(colors.message_secondary)
                    } else {
                        ink(colors.activity_detail, colors.message_secondary)
                    }),
            )
        })
}

// Each virtual row paints its own section of the connector.
pub(super) fn connect(stack: Div, detail: bool, previous: bool, next: bool, cx: &App) -> Div {
    let ty = crate::typography::current(cx);
    connect_at_rem(stack, detail, previous, next, ty.rem(ty.conversation), cx)
}

fn connect_at_rem(
    stack: Div,
    detail: bool,
    previous: bool,
    next: bool,
    rem: Pixels,
    cx: &App,
) -> Div {
    let left = px(ACTIVITY_PADDING) + mono(cx, 7.).to_pixels(rem);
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
