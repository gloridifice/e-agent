use super::*;
mod summary;
use summary::Summary;

pub(super) fn hidden(item: &Item) -> bool {
    matches!(item, Item::Thinking(t) if !t.timing.active() || t.text.trim().is_empty())
}

use activity::compact::{Header, HeaderVisual, connect_at_rem};
pub(super) use activity::compact::{connect, detail_size, time_size};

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

fn header_line(kind: StepKind, summary: Summary, visual: HeaderVisual<'_>, cx: &App) -> Div {
    activity::compact::header_line(
        Header {
            marker: kind.compact_marker(visual.working, cx),
            label: summary.label,
            hint: summary.hint,
            prose: kind == StepKind::Thought,
            running: (summary.active > 1)
                .then(|| format!("{} {}", summary.active, tr("条运行中", "running"))),
            elapsed: summary
                .duration
                .map(|d| e_runtime::format_duration_ms(d.as_millis() as u64)),
        },
        visual,
        cx,
    )
}
