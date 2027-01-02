use super::*;
use e_native_ui::components::surface::Surface;

impl Mobile {
    pub(super) fn popover(
        &self,
        position: Point<Pixels>,
        width: f32,
        content: Div,
        close: fn(&mut Self),
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let inset = w.insets().effective();
        let viewport = w.viewport_size();
        let above = position.y > (viewport.height + inset.top - inset.bottom) * 0.5;
        let margins = Edges {
            top: inset.top + px(8.),
            bottom: inset.bottom + px(8.),
            left: inset.left + px(8.),
            right: inset.right + px(8.),
        };
        let panel = content
            .id("popover-body")
            .occlude()
            .w(px(width).min(viewport.width - margins.left - margins.right))
            .max_h((viewport.height - margins.top - margins.bottom).max(px(44.)))
            .overflow_y_scroll()
            .p(px(8.))
            .gap(px(4.))
            .rounded(px(16.))
            .bg(rgb(theme::colors(cx).surface))
            .inset_stroke(cx)
            .shadow_lg();
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .id("popover-dismiss")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        cx.notify();
                    })),
            )
            .child(
                anchored()
                    .position(position)
                    .anchor(if above {
                        Anchor::BottomRight
                    } else {
                        Anchor::TopRight
                    })
                    .offset(point(px(18.), px(if above { -26. } else { 26. })))
                    .snap_to_window_with_margin(margins)
                    .child(panel),
            )
    }
}
