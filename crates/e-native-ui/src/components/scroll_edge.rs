use super::surface::INSET_STROKE;
use crate::theme;
use yummy_gpui::kit::*;

/// Add as a sibling after the scrolling content and before floating controls.
pub struct ScrollEdge {
    background: u32,
    inset: Pixels,
    leading: Pixels,
}

impl ScrollEdge {
    pub fn new(background: u32) -> Self {
        Self {
            background,
            inset: px(0.),
            leading: px(0.),
        }
    }

    pub fn dock(cx: &App) -> Self {
        Self {
            background: theme::colors(cx).panel,
            inset: INSET_STROKE,
            leading: px(0.),
        }
    }

    /// Space inside the first child before its content. The scroll container's
    /// own padding and the child's margin are already in the measured bounds.
    pub fn leading_space(mut self, leading: Pixels) -> Self {
        self.leading = leading;
        self
    }

    pub fn tracked(self, scroll: &ScrollHandle) -> AnyElement {
        let scroll = scroll.clone();
        self.overlay(move || {
            let viewport = scroll.bounds();
            let offset = scroll.offset().y;
            if offset >= px(0.) || scroll.max_offset().y <= px(0.) {
                return None;
            }
            // Empty activity placeholders are scroll anchors, not visible rows.
            let first = (0..)
                .map_while(|i| scroll.bounds_for_item(i))
                .find(|b| b.size.height > px(0.))?;
            Some((viewport, first.top() + offset))
        })
    }

    pub fn virtual_list(self, list: &ListState) -> AnyElement {
        let list = list.clone();
        self.overlay(move || {
            let viewport = list.viewport_bounds();
            if list.max_offset_for_scrollbar().y <= px(0.) {
                return None;
            }
            // A bottom-aligned list can omit item zero from its layout even
            // when only part of the first row's headroom is above the viewport.
            let top = list.bounds_for_item(0).map_or_else(
                || viewport.top() + list.scroll_px_offset_for_scrollbar().y,
                |first| first.top(),
            );
            Some((viewport, top))
        })
    }

    fn overlay(
        self,
        viewport: impl Fn() -> Option<(Bounds<Pixels>, Pixels)> + 'static,
    ) -> AnyElement {
        // Read clamped geometry after prepaint, including programmatic scroll and resize.
        canvas(
            |_, _, _| (),
            move |_, _, w, cx| {
                let Some((mut bounds, first_top)) = viewport() else {
                    return;
                };
                if first_top + self.leading >= bounds.top() {
                    return;
                }
                bounds.origin.x += self.inset;
                bounds.size.width -= self.inset * 2.;
                if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
                    return;
                }
                w.with_content_mask(Some(ContentMask { bounds }), |w| {
                    self.paint(bounds, w, cx);
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    fn paint(&self, bounds: Bounds<Pixels>, w: &mut Window, cx: &App) {
        // GPUI caches one monochrome tile per scale, independent of theme and pane width.
        let tile = size(px(256.), px(28.));
        let color = rgb(self.background).into();
        let mut origin = bounds.origin;
        while origin.x < bounds.right() {
            let result = w.paint_svg(
                Bounds::new(origin, tile),
                "e-native-ui/scroll-edge.svg".into(),
                Some(include_bytes!("scroll_edge.svg")),
                Default::default(),
                color,
                cx,
            );
            if result.is_err() {
                break;
            }
            origin.x += tile.width;
        }
    }
}
