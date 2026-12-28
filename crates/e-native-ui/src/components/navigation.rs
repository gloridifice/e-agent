use super::{
    glyph,
    motion::{SlidingHighlights, fade, mix},
    row,
};
use crate::Glyph;
use crate::{theme, typography::text};
use yummy_gpui::kit::{prelude::FluentBuilder, *};

/// A vertical group with separate selection and pointer tracks. The host owns focus.
pub fn navigation<const N: usize>(
    id: &'static str,
    pages: [(Glyph, &'static str); N],
    selected: usize,
    compact: bool,
    w: &mut Window,
    cx: &App,
    select: impl Fn(&usize, &mut Window, &mut App) + 'static,
) -> Div {
    let colors = theme::colors(cx);
    let highlights = SlidingHighlights::new(id, Some(selected), w);
    let select = std::rc::Rc::new(select);
    let scroll = w.with_element_namespace(id, |w| {
        w.with_global_id("nav-scroll".into(), |key, w| {
            w.with_element_state(key, |old: Option<(usize, Pixels, ScrollHandle)>, w| {
                let height = w.viewport_size().height;
                let (previous, old_height, scroll) = old.unwrap_or_default();
                if previous != selected || old_height != height {
                    scroll.scroll_to_item(selected);
                }
                (scroll.clone(), (selected, height, scroll))
            })
        })
    });
    let mut list = super::column()
        .id(id)
        .gap(px(4.))
        .overflow_y_scroll()
        .track_scroll(&scroll);
    for (i, (icon, label)) in pages.into_iter().enumerate() {
        let (over, active) = w.with_element_namespace(id, |w| {
            (
                fade(("hover", i), highlights.hovered() == Some(i), 150., w, cx),
                fade(("active", i), i == selected, 150., w, cx),
            )
        });
        let ink =
            mix(colors.text_secondary, colors.text, over).blend(rgb(colors.accent).opacity(active));
        let select = select.clone();
        list = list.child(
            highlights
                .item(i, row().id((id, i)))
                .cursor_pointer()
                .flex_shrink_0()
                .min_h(px(36.))
                .px(px(9.))
                .gap(px(9.))
                .aria_label(label)
                .text_size(text(13.))
                .line_height(relative(1.22))
                .text_color(ink)
                .child(glyph(icon, 16.))
                .when(compact, |r| {
                    r.justify_center().tooltip(super::tooltip(label))
                })
                .when(!compact, |r| r.child(div().min_w_0().child(label)))
                .on_click(move |_, w, cx| select(&i, w, cx)),
        );
    }
    super::column()
        .relative()
        .child(highlights.paint(
            super::motion::navigation_hover(cx),
            rgb(theme::control_selection(cx)),
            px(theme::radius(cx).sm.into()),
            Some(scroll),
            true,
        ))
        .child(list)
}
