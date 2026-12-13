use super::*;
use crate::motion::Transition;
use std::{f32::consts::FRAC_PI_2, time::Duration};

// Keep frame notifications on the control, not on the transcript's owning view.
fn local_view<T: Render>(
    key: u64,
    index: usize,
    window: &mut Window,
    cx: &mut App,
    init: impl FnOnce() -> T,
) -> Entity<T> {
    window.with_element_namespace(("transcript-controls", key), |window| {
        window.with_global_id(index.into(), |id, window| {
            window.with_element_state(id, |view: Option<Entity<T>>, _| {
                let view = view.unwrap_or_else(|| cx.new(|_| init()));
                (view.clone(), view)
            })
        })
    })
}

struct CopyReply {
    body: SharedString,
    hovered: bool,
    highlight: Transition<f32>,
    reset: Option<Task<()>>,
    progress: Transition<f32>,
}

pub(super) fn copy(
    key: u64,
    index: usize,
    body: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let view = local_view(key, index, window, cx, || CopyReply {
        body: body.clone(),
        hovered: false,
        highlight: Transition::new(0.),
        reset: None,
        progress: Transition::new(0.),
    });
    view.update(cx, |state, _| {
        if state.reset.is_some() && state.body != body {
            state.reset = None;
        }
        state.body = body;
    });
    view
}

impl Render for CopyReply {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.progress.sample(
            if self.reset.is_some() { 1. } else { 0. },
            130.,
            !cx.reduce_motion(),
            window,
        );
        let highlight =
            self.highlight
                .sample(f32::from(self.hovered), 100., !cx.reduce_motion(), window);
        base::Button::new("copy")
            .self_start()
            .mt(px(4.))
            .size(px(24.))
            .cursor_pointer()
            .accessibility_label("复制回复")
            .tooltip(|window, cx| Tooltip::new("复制回复").build(window, cx))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.hovered = *hovered;
                cx.notify();
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                cx.write_to_clipboard(ClipboardItem::new_string(this.body.to_string()));
                this.reset = Some(cx.spawn(async |view, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(950))
                        .await;
                    let _ = view.update(cx, |this, cx| {
                        this.reset = None;
                        cx.notify();
                    });
                }));
                cx.notify();
            }))
            .when(t < 1., |button| {
                button.child(
                    Icon::new(IconName::Copy)
                        .with_size(px(14.))
                        .text_color(rgb(BARK).blend(rgb(0xb29ca4).opacity(highlight)))
                        .opacity(1. - t),
                )
            })
            .when(t > 0., |button| {
                button.child(
                    Icon::new(IconName::Check)
                        .absolute()
                        .with_size(px(11. + 5. * t))
                        .text_color(rgb(0xb1cf99))
                        .opacity(t),
                )
            })
    }
}

struct Underline {
    selected: bool,
    progress: Transition<f32>,
}

pub(super) fn underline(
    key: u64,
    index: usize,
    selected: bool,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let view = local_view(key, index, window, cx, || Underline {
        selected,
        progress: Transition::new(if selected { 1. } else { 0. }),
    });
    if view.read(cx).selected != selected {
        view.update(cx, |state, _| state.selected = selected);
    }
    view
}

impl Render for Underline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.progress.sample(
            if self.selected { 1. } else { 0. },
            160.,
            !cx.reduce_motion(),
            window,
        );
        div()
            .absolute()
            .bottom_0()
            .left_0()
            .w(relative(t))
            .h(px(1.))
            .opacity(t)
            .bg(rgb(ACCENT))
    }
}

struct Thinking {
    reveal: Reveal,
    index: usize,
    body: SharedString,
    preview: Preview,
    selected: bool,
    expanded: bool,
    progress: Transition<f32>,
}

pub(super) fn thinking(
    reveal: Reveal,
    index: usize,
    body: &str,
    selected: bool,
    preview: &Preview,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let view = local_view(reveal.key, index, window, cx, || Thinking {
        reveal,
        index,
        body: body.to_owned().into(),
        preview: preview.clone(),
        selected,
        expanded: false,
        progress: Transition::new(0.),
    });
    view.update(cx, |state, _| {
        state.selected = selected;
        state.reveal = reveal;
        if state.body.as_str() != body {
            if !body.starts_with(state.body.as_str()) {
                state.expanded = false;
                state.progress = Transition::new(0.);
            }
            state.body = body.to_owned().into();
        }
    });
    view
}

impl Render for Thinking {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.progress.sample(
            if self.expanded { 1. } else { 0. },
            180.,
            !cx.reduce_motion(),
            window,
        );
        v_flex()
            .w_full()
            .min_w_0()
            .mb(px(4.))
            .child(
                base::Button::new("disclosure")
                    .self_start()
                    .gap(px(5.))
                    .h(px(22.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(rgb(if self.selected { ACCENT } else { 0x948591 }))
                    .hover(|style| style.text_color(rgb(TEXT)))
                    .accessibility_label(if self.expanded {
                        "收起思考过程"
                    } else {
                        "展开思考过程"
                    })
                    .tooltip(|window, cx| {
                        Tooltip::new("单击展开或收起，双击预览").build(window, cx)
                    })
                    .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                        this.expanded = !this.expanded;
                        cx.notify();
                        let force = event.click_count() >= 2;
                        if force || !this.selected {
                            (this.preview)(this.index, force, window, cx);
                        }
                    }))
                    .child(self.reveal.label(
                        ("thinking", self.index),
                        "思考过程",
                        true,
                        window,
                        cx,
                    ))
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .with_size(px(12.))
                            .rotate(radians(FRAC_PI_2 * t)),
                    ),
            )
            .when(self.expanded || t > 0., |row| {
                let content = div()
                    .w_full()
                    .min_w_0()
                    .my(px(4.))
                    .pl(px(12.))
                    .border_l_1()
                    .border_color(rgb(BARK))
                    .text_size(px(13.))
                    .line_height(px(22.))
                    .text_color(rgb(MUTED))
                    .child(self.reveal.label(
                        ("thought", self.index),
                        self.body.clone(),
                        false,
                        window,
                        cx,
                    ));
                if cx.reduce_motion() {
                    row.child(content)
                } else {
                    row.child(base::MotionReveal::new(
                        "reveal",
                        t,
                        content.into_any_element(),
                    ))
                }
            })
    }
}
