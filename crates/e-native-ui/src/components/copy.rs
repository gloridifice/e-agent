use super::{glyph, motion::Transition, tooltip};
use crate::Glyph;
use std::time::Duration;
use yummy_gpui::kit::{prelude::FluentBuilder, *};

/// Install the host's text-copy effect before showing copy controls.
pub struct CopyText(pub fn(&SharedString, &mut App));
impl Global for CopyText {}

impl CopyText {
    pub fn clipboard() -> Self {
        Self(|text, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.to_string())))
    }
}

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

type QuoteAction = dyn Fn(&mut Window, &mut App) -> bool;

enum Action {
    Copy(SharedString),
    Quote(Box<QuoteAction>),
    Toggle(BlockToggle),
}

struct ActionButton {
    label: fn() -> &'static str,
    block: bool,
    action: Action,
    hovered: bool,
    visible: bool,
    opacity: Transition<f32>,
    highlight: Transition<f32>,
    reset: Option<Task<()>>,
    progress: Transition<f32>,
}

pub fn copy(
    label: fn() -> &'static str,
    key: u64,
    index: usize,
    body: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let view = local_view(key, index, window, cx, || ActionButton::new(label, false));
    ActionButton::bind(view, body, cx)
}

pub fn quote(
    label: fn() -> &'static str,
    key: u64,
    index: usize,
    insert: impl Fn(&mut Window, &mut App) -> bool + 'static,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let view = window.with_element_namespace("quote", |window| {
        local_view(key, index, window, cx, || ActionButton::new(label, false))
    });
    view.update(cx, |button, _| {
        button.action = Action::Quote(Box::new(insert))
    });
    view
}

pub(crate) struct BlockToggle {
    pub icon: Glyph,
    pub label: fn() -> &'static str,
    pub click: Box<dyn Fn(&mut Window, &mut App)>,
}

pub fn block_copy(
    id: impl Into<ElementId>,
    icon: Glyph,
    label: fn() -> &'static str,
    body: SharedString,
    content: impl IntoElement,
) -> impl IntoElement {
    block_actions(id, icon, label, body, content, None)
}

pub(crate) fn block_actions(
    id: impl Into<ElementId>,
    icon: Glyph,
    label: fn() -> &'static str,
    body: SharedString,
    content: impl IntoElement,
    toggle: Option<BlockToggle>,
) -> impl IntoElement {
    div().id(id).w_full().min_w_0().child(BlockCopy {
        toggle,
        icon,
        label,
        body,
        content: content.into_any_element(),
    })
}

#[derive(Default)]
struct BlockTarget(Option<(Glyph, &'static str, SharedString)>);
impl Global for BlockTarget {}

/// The inner block contributes a copy command to the enclosing message on the same mouse-up.
pub fn take_block_target(cx: &mut App) -> Option<(Glyph, &'static str, SharedString)> {
    cx.default_global::<BlockTarget>().0.take()
}

#[derive(IntoElement)]
struct BlockCopy {
    toggle: Option<BlockToggle>,
    icon: Glyph,
    label: fn() -> &'static str,
    body: SharedString,
    content: AnyElement,
}

impl RenderOnce for BlockCopy {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let view =
            window.use_keyed_state("block-copy", cx, |_, _| ActionButton::new(self.label, true));
        let copy = ActionButton::bind(view, self.body.clone(), cx);
        let toggle = self.toggle.map(|action| {
            let view = window.use_keyed_state("block-toggle", cx, |_, _| {
                ActionButton::new(action.label, true)
            });
            view.update(cx, |button, _| {
                button.label = action.label;
                button.action = Action::Toggle(action);
            });
            view
        });
        div()
            .id("block")
            .on_mouse_up(MouseButton::Right, move |_, w, cx| {
                cx.default_global::<BlockTarget>().0 =
                    Some((self.icon, (self.label)(), self.body.clone()));
                w.defer(cx, |_, cx| {
                    take_block_target(cx);
                });
            })
            .relative()
            .w_full()
            .min_w_0()
            .child(self.content)
            .child(
                div()
                    .absolute()
                    .top(px(5.))
                    .right(px(5.))
                    .flex()
                    .gap(px(4.))
                    .children(toggle.clone())
                    .child(copy.clone()),
            )
            .on_hover(move |over, _, cx| {
                for control in toggle.iter().chain([&copy]) {
                    control.update(cx, |button, cx| {
                        button.visible = *over;
                        cx.notify();
                    });
                }
            })
    }
}

impl ActionButton {
    fn new(label: fn() -> &'static str, block: bool) -> Self {
        Self {
            label,
            block,
            action: Action::Copy(SharedString::default()),
            hovered: false,
            visible: !block,
            opacity: Transition::new(f32::from(!block)),
            highlight: Transition::new(0.),
            reset: None,
            progress: Transition::new(0.),
        }
    }
    fn bind(view: Entity<Self>, body: SharedString, cx: &mut App) -> Entity<Self> {
        if !matches!(&view.read(cx).action, Action::Copy(old) if old == &body) {
            view.update(cx, |state, _| {
                state.reset = None;
                state.action = Action::Copy(body);
            });
        }
        view
    }
}

impl Render for ActionButton {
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
        let opacity = self.opacity.sample(
            f32::from(self.visible || cfg!(target_os = "ios")),
            100.,
            !cx.reduce_motion(),
            window,
        );
        let (id, icon) = match self.action {
            Action::Copy(_) => ("copy", Glyph::Copy),
            Action::Quote(_) => ("quote", Glyph::Quote),
            Action::Toggle(ref toggle) => ("toggle", toggle.icon),
        };
        base::Button::new(id)
            .self_start()
            .opacity(opacity)
            .size(px(24.))
            .cursor_pointer()
            .accessibility_label(label)
            .tooltip(tooltip(label))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.hovered = *hovered;
                cx.notify();
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                match &this.action {
                    Action::Copy(body) => (cx.global::<CopyText>().0)(body, cx),
                    Action::Toggle(toggle) => return (toggle.click)(window, cx),
                    Action::Quote(insert) => {
                        if !insert(window, cx) {
                            return;
                        }
                    }
                }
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
                    glyph(icon, 14.)
                        .text_color(
                            rgb(color).blend(rgb(colors.message_secondary).opacity(highlight)),
                        )
                        .opacity(1. - t),
                )
            })
            .when(t > 0., |button| {
                button.child(
                    glyph(Glyph::Check, 11. + 5. * t)
                        .absolute()
                        .text_color(rgb(colors.success))
                        .opacity(t),
                )
            })
    }
}
