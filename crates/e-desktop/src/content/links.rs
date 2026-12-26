pub(crate) mod documents;
pub(super) mod icons;
pub(crate) mod images;
mod target;
#[cfg(test)]
mod tests;

use super::*;
use crate::motion::Transition;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use target::{Target, resolve};

#[derive(Default)]
struct Gesture {
    press: Option<Point<Pixels>>,
}
impl Global for Gesture {}

pub(super) fn context_available(cx: &mut App) -> bool {
    cx.default_global::<Gesture>().press.is_some()
}

fn track_gestures(window: &mut Window) {
    window.on_mouse_event(|event: &MouseDownEvent, phase, _, cx| {
        if !phase.capture() {
            return;
        }
        cx.default_global::<Gesture>().press = (event.click_count == 1
            && matches!(event.button, MouseButton::Left | MouseButton::Right))
        .then_some(event.position);
    });
    window.on_mouse_event(|event: &MouseMoveEvent, phase, _, cx| {
        if phase.capture() && event.pressed_button.is_some() {
            let gesture = cx.default_global::<Gesture>();
            if gesture
                .press
                .is_some_and(|p| (p - event.position).magnitude() > 5.)
            {
                gesture.press = None;
            }
        }
    });
}

pub(super) fn click(
    url: &SharedString,
    event: &ClickEvent,
    cwd: Option<&Path>,
    window: &mut Window,
    cx: &mut App,
) {
    let ClickEvent::Mouse(click) = event else {
        return;
    };
    let gesture = cx.default_global::<Gesture>();
    if !gesture
        .press
        .take()
        .is_some_and(|p| (p - click.up.position).magnitude() <= 5.)
    {
        return;
    }
    if click.up.button == MouseButton::Right {
        cx.stop_propagation();
        cx.write_to_clipboard(ClipboardItem::new_string(url.to_string()));
        let reset = window.spawn(cx, async |cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = cx.update(|window, cx| {
                cx.default_global::<Hover>().copy_reset = None;
                window.refresh();
            });
        });
        let hover = cx.default_global::<Hover>();
        hover.show(url.clone(), click.up.position);
        hover.copy_reset = Some(reset);
        window.refresh();
        return;
    }
    if click.up.button != MouseButton::Left {
        return;
    }
    cx.default_global::<Hover>().copy_reset = None;
    window.refresh();
    let url = url.clone();
    let cwd = cwd.map(Path::to_owned);
    cx.spawn(async move |cx| {
        let target = cx
            .background_executor()
            .spawn(async move { resolve(&url, cwd.as_deref()) })
            .await;
        cx.update(|cx| match target {
            Some(Target::Web(url)) => cx.open_url(url.as_str()),
            Some(Target::Folder(path)) => cx.open_with_system(&path),
            Some(Target::File(path)) => cx.reveal_path(&path),
            None => (),
        });
    })
    .detach();
}

// GPUI drops its tooltip immediately on exit. Use its link hit testing, but
// retain the last destination in the desktop overlay until fade-out ends.
struct Destination(SharedString);

impl Render for Destination {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        cx.default_global::<Hover>().hit = Some(self.0.clone());
        div().size_0()
    }
}

pub(super) fn tooltip(url: &SharedString, _: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|_| Destination(url.clone())).into()
}

#[derive(Default)]
struct Hover {
    hit: Option<SharedString>,
    link: Option<Arc<icons::Link>>,
    hit_link: Option<Arc<icons::Link>>,
    visible: bool,
    url: SharedString,
    position: Point<Pixels>,
    fade: Option<Transition<f32>>,
    copy_reset: Option<Task<()>>,
    copy_fade: Option<Transition<f32>>,
}
impl Global for Hover {}

impl Hover {
    fn show(&mut self, url: SharedString, cursor: Point<Pixels>) -> bool {
        let position = cursor + point(px(10.), px(18.));
        let entering = !self.visible || self.url != url;
        if entering {
            self.copy_reset = None;
            self.copy_fade = None;
        }
        let changed = entering || self.position != position;
        self.visible = true;
        self.url = url;
        self.position = position;
        changed
    }
}

pub(crate) fn overlay(window: &mut Window, cx: &mut App) -> impl IntoElement {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    let motion = !cx.reduce_motion();
    let state = cx.default_global::<Hover>();
    let alpha = state
        .fade
        .get_or_insert_with(|| Transition::new(0.))
        .sample(f32::from(state.visible), 120., motion, window);
    let mut layer = div().absolute().size_0().child(
        canvas(
            |_, _, _| (),
            |_, _, w, cx| {
                track_gestures(w);
                let state = cx.default_global::<Hover>();
                let switched = state.link.as_ref().map(Arc::as_ptr)
                    != state.hit_link.as_ref().map(Arc::as_ptr);
                state.link = state.hit_link.take();
                let changed = if let Some(url) = state.hit.take() {
                    state.show(url, w.mouse_position())
                } else {
                    state.copy_reset = None;
                    std::mem::take(&mut state.visible)
                };
                if changed || switched {
                    w.on_next_frame(|w, _| w.refresh());
                }
            },
        )
        .size_0(),
    );
    if alpha > 0. {
        let copied = state
            .copy_fade
            .get_or_insert_with(|| Transition::new(0.))
            .sample(f32::from(state.copy_reset.is_some()), 120., motion, window);
        layer = layer.child(
            anchored()
                .position(state.position)
                .snap_to_window_with_margin(px(8.))
                .child(
                    div()
                        .relative()
                        .min_w(super::type_size(80.))
                        .max_w((window.viewport_size().width - px(16.)).clamp(px(1.), px(580.)))
                        .rounded(px(radius.md.into()))
                        .bg(rgb(colors.surface))
                        .text_color(rgb(colors.message))
                        .text_size(super::type_size(12.))
                        .line_height(super::type_size(18.))
                        .px(px(10.))
                        .py(px(6.))
                        .shadow_md()
                        .opacity(alpha)
                        .child(div().opacity(1. - copied).child(state.url.clone()))
                        .when(copied > 0., |tip| {
                            tip.child(
                                h_flex()
                                    .absolute()
                                    .inset_0()
                                    .justify_center()
                                    .gap(px(4.))
                                    .text_color(rgb(colors.success))
                                    .opacity(copied)
                                    .child(
                                        Icon::new(Glyph::Check)
                                            .with_size(window.rem_size() * 0.875),
                                    )
                                    .child(tr("已复制", "Copied")),
                            )
                        }),
                ),
        );
    }
    layer
}
