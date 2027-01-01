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
    navigation_rows(
        id,
        pages.map(|(icon, label)| NavigationRow {
            icon,
            label,
            nested: false,
            expanded: None,
        }),
        selected,
        NavigationLayout::Flat { compact },
        w,
        cx,
        select,
    )
}

pub enum NavigationLayout {
    Flat { compact: bool },
    Tree { compact: bool },
}

pub struct NavigationRow {
    pub icon: Glyph,
    pub label: &'static str,
    pub nested: bool,
    pub expanded: Option<bool>,
}

pub fn navigation_rows(
    id: &'static str,
    pages: impl IntoIterator<Item = NavigationRow>,
    selected: usize,
    layout: NavigationLayout,
    w: &mut Window,
    cx: &App,
    select: impl Fn(&usize, &mut Window, &mut App) + 'static,
) -> Div {
    let (tree, compact) = match layout {
        NavigationLayout::Flat { compact } => (false, compact),
        NavigationLayout::Tree { compact } => (true, compact),
    };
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
    for (
        i,
        NavigationRow {
            icon,
            label,
            nested,
            expanded,
        },
    ) in pages.into_iter().enumerate()
    {
        let (over, active) = w.with_element_namespace(id, |w| {
            (
                fade(("hover", i), highlights.hovered() == Some(i), 150., w, cx),
                fade(("active", i), i == selected, 150., w, cx),
            )
        });
        let icon_ink = mix(colors.text_secondary, colors.text, over)
            .blend(rgb(colors.accent).opacity(if expanded == Some(true) { 1. } else { active }));
        let ink = if tree {
            if nested {
                mix(colors.text_secondary, colors.text, active.max(over))
            } else {
                rgb(colors.text)
            }
        } else {
            icon_ink
        };
        let select = select.clone();
        list = list.child(
            highlights
                .item(i, row().id((id, i)))
                .cursor_pointer()
                .flex_shrink_0()
                .min_h(if tree && !compact {
                    super::settings::ROW_HEIGHT
                } else {
                    px(36.)
                })
                .px(px(if tree && !compact { 12. } else { 9. }))
                .gap(px(if tree { 12. } else { 9. }))
                .aria_label(label)
                .text_size(text(if tree { 14. } else { 13. }))
                .line_height(relative(1.22))
                .text_color(ink)
                .when(tree && active > 0., |r| {
                    r.child(
                        div()
                            .absolute()
                            .left_0()
                            .w(px(3.))
                            .h(px(16.))
                            .rounded_full()
                            .bg(rgb(colors.accent).opacity(active)),
                    )
                })
                .when(!nested || compact, |r| {
                    r.child(glyph(icon, 16.).text_color(icon_ink))
                })
                .when(nested && !compact, |r| r.pl(px(40.)))
                .when(compact, |r| {
                    r.justify_center().tooltip(super::tooltip(label))
                })
                .when(!compact, |r| {
                    r.child(div().min_w_0().flex_1().child(label))
                        .when_some(expanded, |r, open| {
                            r.child(
                                glyph(
                                    if open {
                                        Glyph::ChevronDown
                                    } else {
                                        Glyph::ChevronRight
                                    },
                                    12.,
                                )
                                .text_color(rgb(colors.text_muted)),
                            )
                        })
                })
                .on_click(move |_, w, cx| select(&i, w, cx)),
        );
    }
    super::column()
        .relative()
        .child(highlights.paint(
            super::motion::navigation_hover(cx),
            if tree {
                rgb(colors.text).opacity(0.09)
            } else {
                rgb(theme::control_selection(cx))
            },
            px(theme::radius(cx).sm.into()),
            Some(scroll),
            true,
        ))
        .child(list)
}
