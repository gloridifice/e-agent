use super::*;
use crate::motion::Transition;
use std::time::Duration;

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

struct CopyButton {
    label: fn() -> &'static str,
    block: bool,
    body: SharedString,
    hovered: bool,
    visible: bool,
    opacity: Transition<f32>,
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
    let view = local_view(key, index, window, cx, || {
        CopyButton::new(|| crate::i18n::tr("复制回复", "Copy reply"), false)
    });
    CopyButton::bind(view, body, cx)
}

pub(super) fn block_copy(
    id: impl Into<ElementId>,
    label: fn() -> &'static str,
    body: SharedString,
    content: impl IntoElement,
) -> impl IntoElement {
    div().id(id).w_full().min_w_0().child(BlockCopy {
        label,
        body,
        content: content.into_any_element(),
    })
}

#[derive(IntoElement)]
struct BlockCopy {
    label: fn() -> &'static str,
    body: SharedString,
    content: AnyElement,
}

impl RenderOnce for BlockCopy {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let view =
            window.use_keyed_state("block-copy", cx, |_, _| CopyButton::new(self.label, true));
        let copy = CopyButton::bind(view, self.body, cx);
        div()
            .id("block")
            .relative()
            .w_full()
            .min_w_0()
            .child(self.content)
            .child(
                div()
                    .absolute()
                    .top(px(5.))
                    .right(px(5.))
                    .child(copy.clone()),
            )
            .on_hover(move |over, _, cx| {
                copy.update(cx, |button, cx| {
                    button.visible = *over;
                    cx.notify();
                });
            })
    }
}

impl CopyButton {
    fn new(label: fn() -> &'static str, block: bool) -> Self {
        Self {
            label,
            block,
            body: SharedString::default(),
            hovered: false,
            visible: !block,
            opacity: Transition::new(f32::from(!block)),
            highlight: Transition::new(0.),
            reset: None,
            progress: Transition::new(0.),
        }
    }
    fn bind(view: Entity<Self>, body: SharedString, cx: &mut App) -> Entity<Self> {
        if view.read(cx).body != body {
            view.update(cx, |state, _| {
                state.reset = None;
                state.body = body;
            });
        }
        view
    }
}

impl Render for CopyButton {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = crate::theme::colors(cx);
        let t = self.progress.sample(
            if self.reset.is_some() { 1. } else { 0. },
            130.,
            !cx.reduce_motion(),
            window,
        );
        let highlight =
            self.highlight
                .sample(f32::from(self.hovered), 100., !cx.reduce_motion(), window);
        let label = (self.label)();
        let color = if self.block {
            colors.activity
        } else {
            colors.activity_detail
        };
        let opacity =
            self.opacity
                .sample(f32::from(self.visible), 100., !cx.reduce_motion(), window);
        base::Button::new("copy")
            .self_start()
            .when(!self.block, |button| button.mt(px(4.)))
            .opacity(opacity)
            .size(px(24.))
            .cursor_pointer()
            .accessibility_label(label)
            .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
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
                        .text_color(
                            rgb(color).blend(rgb(colors.message_secondary).opacity(highlight)),
                        )
                        .opacity(1. - t),
                )
            })
            .when(t > 0., |button| {
                button.child(
                    Icon::new(IconName::Check)
                        .absolute()
                        .with_size(px(11. + 5. * t))
                        .text_color(rgb(colors.success))
                        .opacity(t),
                )
            })
    }
}

struct SelectionFill {
    selected: bool,
    progress: Transition<f32>,
}

pub(super) fn selection(
    key: u64,
    index: usize,
    selected: bool,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let view = local_view(key, index, window, cx, || SelectionFill {
        selected,
        progress: Transition::new(if selected { 1. } else { 0. }),
    });
    if view.read(cx).selected != selected {
        view.update(cx, |state, _| state.selected = selected);
    }
    view
}

impl Render for SelectionFill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = crate::theme::colors(cx);
        let radius = crate::theme::radius(cx);
        let t = self.progress.sample(
            if self.selected { 1. } else { 0. },
            160.,
            !cx.reduce_motion(),
            window,
        );
        div()
            .absolute()
            .inset_0()
            .rounded(px(radius.sm.into()))
            .opacity(t)
            .bg(rgb(colors.activity).opacity(0.32))
    }
}
