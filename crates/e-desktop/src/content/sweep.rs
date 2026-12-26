use super::*;
use std::{cell::Cell, ops::Range};

// A verb and its operand may have different fonts and truncation. Measure their
// visible extents together before painting either part of the same sweep.
struct Band {
    span: Cell<Option<(Pixels, Pixels)>>,
    phase: f32,
    peak: Hsla,
    light: bool,
}

pub(super) struct Sweep(Option<Rc<Band>>);

impl Sweep {
    pub(super) fn new(active: bool, clock: &AnimationClock, cx: &App) -> Self {
        Self((active && clock.moving()).then(|| {
            Rc::new(Band {
                span: Cell::new(None),
                phase: clock.sweep_phase(),
                peak: rgb(crate::theme::colors(cx).message).into(),
                light: crate::theme::is_light(cx),
            })
        }))
    }

    pub(super) fn text(&self, text: impl Into<SharedString>) -> AnyElement {
        self.label(activity::ActivityLabel {
            text: text.into(),
            highlights: Vec::new(),
        })
    }

    pub(super) fn label(&self, label: activity::ActivityLabel) -> AnyElement {
        let Some(band) = &self.0 else {
            return label.styled().into_any_element();
        };
        Part {
            highlights: label.highlights.clone(),
            text: label.styled(),
            band: band.clone(),
        }
        .into_any_element()
    }
}

fn strength(phase: f32, width: Pixels, x: Pixels) -> f32 {
    let radius = (width * 0.23).clamp(px(26.), px(128.));
    let center = (width + radius * 2.) * phase - radius;
    let distance = ((x - center) / radius).abs().min(1.);
    0.5 + 0.5 * (std::f32::consts::PI * distance).cos()
}

impl Band {
    fn color(&self, mut base: Hsla, x: Pixels) -> Hsla {
        let Some((left, right)) = self.span.get() else {
            return base;
        };
        // Selected text already uses the theme's strongest message ink.
        // Leave some headroom for the crest without introducing pure white.
        base.l = if self.light {
            base.l.max((self.peak.l + 0.15).min(1.))
        } else {
            base.l.min((self.peak.l - 0.15).max(0.))
        };
        // Dim, unselected calls should not flash as brightly as the selected call.
        let amount = 0.82 * (0.28 / (self.peak.l - base.l).abs().max(0.28));
        base.blend(
            self.peak
                .opacity(amount * strength(self.phase, right - left, x - left)),
        )
    }
}

struct Part {
    text: StyledText,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    band: Rc<Band>,
}

impl Element for Part {
    type RequestLayoutState = ();
    type PrepaintState = Option<Arc<LineLayout>>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        self.text.request_layout(id, inspector, w, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.text.prepaint(id, inspector, bounds, state, w, cx);
        let lines = self.text.layout().line_layouts();
        let [line] = lines.as_slice() else {
            return None;
        };
        if !line.wrap_boundaries.is_empty() {
            return None;
        }
        let line = &line.unwrapped_layout;
        let left = bounds.left();
        let right = left + line.width.min(bounds.size.width);
        let span = self
            .band
            .span
            .get()
            .map_or((left, right), |(a, b)| (a.min(left), b.max(right)));
        self.band.span.set(Some(span));
        Some(line.clone())
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        line: &mut Self::PrepaintState,
        w: &mut Window,
        cx: &mut App,
    ) {
        let Some(line) = line else {
            return self
                .text
                .paint(id, inspector, bounds, state, &mut (), w, cx);
        };
        // Reuse GPUI's shaped glyphs. Animated color runs must not change
        // ligatures, ellipses or the width used by the virtual list.
        let style = w.text_style();
        let baseline = (self.text.layout().line_height() + line.ascent - line.descent) / 2.;
        let origin = bounds.origin + point(px(0.), baseline);
        w.paint_layer(|w| {
            let mut glyphs = line
                .runs
                .iter()
                .flat_map(|run| run.glyphs.iter().map(move |glyph| (run.font_id, glyph)))
                .peekable();
            while let Some((font, glyph)) = glyphs.next() {
                let pos = origin + glyph.position;
                if glyph.is_emoji {
                    let _ = w.paint_emoji(pos, font, glyph.id, line.font_size);
                    continue;
                }
                let base = self
                    .highlights
                    .iter()
                    .find(|(range, _)| range.contains(&glyph.index))
                    .map_or(style.color, |(_, highlight)| {
                        style.clone().highlight(*highlight).color
                    });
                let end = glyphs
                    .peek()
                    .map_or(line.width, |(_, next)| next.position.x);
                let center = origin.x + (glyph.position.x + end) / 2.;
                let color = self.band.color(base, center);
                let _ = w.paint_glyph(pos, font, glyph.id, line.font_size, color);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{px, strength};

    #[test]
    fn crest_crosses_the_label_once_and_clears_both_ends_before_looping() {
        for width in [px(36.), px(240.), px(1400.)] {
            let left = width * 0.25;
            let right = width * 0.75;
            assert_eq!(strength(0., width, px(0.)), 0.);
            assert_eq!(strength(1., width, width), 0.);
            assert!(strength(0.35, width, left) > strength(0.35, width, right));
            assert!(strength(0.5, width, width / 2.) > 0.99);
            assert!(strength(0.65, width, right) > strength(0.65, width, left));
        }
    }
}
