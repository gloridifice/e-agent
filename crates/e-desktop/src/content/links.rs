use super::*;
use crate::motion::Transition;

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
    visible: bool,
    url: SharedString,
    position: Point<Pixels>,
    fade: Option<Transition<f32>>,
}
impl Global for Hover {}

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
                let state = cx.default_global::<Hover>();
                let hit = state.hit.take();
                let mut changed = hit.is_some() != state.visible;
                state.visible = hit.is_some();
                if let Some(url) = hit {
                    let pos = w.mouse_position() + point(px(10.), px(18.));
                    changed |= state.url != url || state.position != pos;
                    state.url = url;
                    state.position = pos;
                }
                if changed {
                    w.on_next_frame(|w, _| w.refresh());
                }
            },
        )
        .size_0(),
    );
    if alpha > 0. {
        layer = layer.child(
            anchored()
                .position(state.position)
                .snap_to_window_with_margin(px(8.))
                .child(
                    div()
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
                        .child(state.url.clone()),
                ),
        );
    }
    layer
}
